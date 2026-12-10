//! A `tracing` subscriber that records tracing's spans and events into the same thread buffers as [crate::span]:
//! what a mark costs when code marks through `tracing` instead.
//!
//! A callsite becomes a [Kind] the first time it is seen, its field names the kind's fields. A span is recorded from
//! its first enter to its exit on the same thread; integer fields go to the record's numbers in field order. Spans
//! entered on another thread than the one that made them, or entered again, record each enter.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing_core::field::{Field, Visit};
use tracing_core::span::{Attributes, Id, Record as Values};
use tracing_core::{Event, Interest, Metadata, Subscriber};

use crate::{ARGS_MAX, Kind, Record, depth_in, depth_now, depth_out, is_on, lock, now_ns, push};

/// Records `tracing`'s spans and events while [crate::is_on].
#[derive(Debug, Default)]
pub struct TraceSubscriber {
    next: AtomicU64,
    kinds: std::sync::Mutex<HashMap<usize, &'static Kind>>,
}

struct Pending {
    id: u64,
    kind: &'static Kind,
    args: [u64; ARGS_MAX],
    start_ns: i64,
    depth: u8,
}

thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static KINDS: RefCell<HashMap<usize, &'static Kind>> = RefCell::new(HashMap::new());
}

struct Args<'a>(&'a mut [u64; ARGS_MAX]);

impl Visit for Args<'_> {
    fn record_u64(&mut self, field: &Field, value: u64) {
        if let Some(a) = self.0.get_mut(field.index()) {
            *a = value;
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_u64(field, value.cast_unsigned());
    }
    fn record_debug(&mut self, _field: &Field, _value: &dyn std::fmt::Debug) {}
}

impl TraceSubscriber {
    /// The kind of `meta`'s callsite, made the first time it is seen.
    fn kind(&self, meta: &'static Metadata<'static>) -> &'static Kind {
        let key = std::ptr::from_ref(meta) as usize;
        KINDS.with(|k| {
            *k.borrow_mut().entry(key).or_insert_with(|| {
                *lock(&self.kinds).entry(key).or_insert_with(|| {
                    let fields: Vec<&'static str> = meta.fields().iter().map(|f| f.name()).collect();
                    Box::leak(Box::new(Kind::new(meta.name(), Box::leak(fields.into_boxed_slice()))))
                })
            })
        })
    }
}

impl Subscriber for TraceSubscriber {
    fn register_callsite(&self, _meta: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn enabled(&self, _meta: &Metadata<'_>) -> bool {
        is_on()
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let mut args = [0; ARGS_MAX];
        span.record(&mut Args(&mut args));
        let kind = self.kind(span.metadata());
        PENDING.with(|p| p.borrow_mut().push(Pending { id, kind, args, start_ns: 0, depth: 0 }));
        Id::from_u64(id)
    }

    fn record(&self, span: &Id, values: &Values<'_>) {
        let id = span.into_u64();
        PENDING.with(|p| {
            if let Some(s) = p.borrow_mut().iter_mut().rev().find(|s| s.id == id) {
                values.record(&mut Args(&mut s.args));
            }
        });
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut args = [0; ARGS_MAX];
        event.record(&mut Args(&mut args));
        let kind = self.kind(event.metadata());
        let t = now_ns();
        push(Record {
            start_ns: t,
            end_ns: t,
            args,
            kind: kind.id(),
            depth: depth_now(),
        });
    }

    fn enter(&self, span: &Id) {
        let id = span.into_u64();
        let depth = depth_in();
        let t = now_ns();
        PENDING.with(|p| {
            if let Some(s) = p.borrow_mut().iter_mut().rev().find(|s| s.id == id) {
                s.start_ns = t;
                s.depth = depth;
            }
        });
    }

    fn exit(&self, span: &Id) {
        let id = span.into_u64();
        let t = now_ns();
        depth_out();
        PENDING.with(|p| {
            if let Some(s) = p.borrow().iter().rev().find(|s| s.id == id) {
                push(Record {
                    start_ns: s.start_ns,
                    end_ns: t,
                    args: s.args,
                    kind: s.kind.id(),
                    depth: s.depth,
                });
            }
        });
    }

    fn try_close(&self, span: Id) -> bool {
        let id = span.into_u64();
        PENDING.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(i) = p.iter().rposition(|s| s.id == id) {
                p.remove(i);
            }
        });
        true
    }
}
