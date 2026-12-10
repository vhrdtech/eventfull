//! The marks' records as a collector drains them. Each test runs in its own process under nextest: the on switch is
//! process-wide.

use eventfull_trace::{Collector, Kind, Record, THREAD_RECORDS_MAX};

static OUTER: Kind = Kind::new("test.outer", &["n"]);
static INNER: Kind = Kind::new("test.inner", &[]);
static LEAF: Kind = Kind::new("test.leaf", &["bytes"]);

/// Every record drained, with its thread's name.
fn drained(c: &mut Collector) -> Vec<(String, Record)> {
    let mut all = Vec::new();
    c.drain(|th, recs| all.extend(recs.iter().map(|r| (th.name.to_owned(), *r))));
    all
}

fn name(r: &Record) -> &'static str {
    eventfull_trace::kind(r.kind).expect("a registered kind").name
}

#[test]
fn off_records_nothing() {
    let mut c = Collector::default();
    {
        let mut s = eventfull_trace::span(&OUTER);
        s.arg(0, 7);
        assert!(!s.is_on(), "a span made while off does not record");
        eventfull_trace::start().end(&LEAF, [1, 0, 0, 0]);
        eventfull_trace::instant(&INNER, [0; 4]);
    }
    assert!(drained(&mut c).is_empty(), "nothing recorded while off");
}

#[test]
fn spans_nest_by_depth() {
    eventfull_trace::set_on(true);
    let mut c = Collector::default();
    {
        let mut outer = eventfull_trace::span(&OUTER);
        outer.arg(0, 3);
        {
            let _inner = eventfull_trace::span(&INNER);
            eventfull_trace::start().end(&LEAF, [42, 0, 0, 0]);
        }
    }
    let recs: Vec<Record> = drained(&mut c).into_iter().map(|(_, r)| r).collect();
    let got: Vec<(&str, u8)> = recs.iter().map(|r| (name(r), r.depth)).collect();
    // a span is recorded when it ends: the innermost first
    assert_eq!(got, [("test.leaf", 2), ("test.inner", 1), ("test.outer", 0)]);
    let [leaf, inner, outer] = recs.as_slice() else {
        panic!("three records: {recs:?}")
    };
    assert_eq!(leaf.args, [42, 0, 0, 0], "the leaf's number");
    assert_eq!(outer.args, [3, 0, 0, 0], "the outer span's number");
    for r in &recs {
        assert!(r.start_ns <= r.end_ns, "a span ends after it starts: {r:?}");
    }
    assert!(outer.start_ns <= inner.start_ns, "the outer span starts first");
    assert!(inner.end_ns <= outer.end_ns, "the outer span ends last");
    assert!(drained(&mut c).is_empty(), "a drain takes the records once");
}

#[test]
fn drains_other_threads_by_name() {
    eventfull_trace::set_on(true);
    let mut c = Collector::default();
    let t = std::thread::Builder::new()
        .name("marker".into())
        .spawn(|| eventfull_trace::instant(&INNER, [0; 4]))
        .expect("a thread starts");
    t.join().expect("the thread ends");
    let all = drained(&mut c);
    let [(thread, r)] = all.as_slice() else {
        panic!("the ended thread's record is kept until drained: {all:?}")
    };
    assert_eq!(thread, "marker");
    assert_eq!(r.start_ns, r.end_ns, "an instant");
}

#[test]
fn a_full_buffer_drops_and_counts() {
    eventfull_trace::set_on(true);
    let mut c = Collector::default();
    let extra = 5;
    for _ in 0..THREAD_RECORDS_MAX + extra {
        eventfull_trace::instant(&INNER, [0; 4]);
    }
    assert_eq!(drained(&mut c).len(), THREAD_RECORDS_MAX);
    assert_eq!(eventfull_trace::counts().dropped, extra as u64);
}

#[test]
fn tracing_spans_record_through_the_subscriber() {
    let sub = eventfull_trace::subscriber::TraceSubscriber::default();
    let _default = tracing::subscriber::set_default(sub);
    eventfull_trace::set_on(true);
    let mut c = Collector::default();
    {
        let _outer = tracing::info_span!("test.tracing", bytes = 9u64).entered();
        tracing::info!(n = 1u64, "inside");
    }
    let recs: Vec<Record> = drained(&mut c).into_iter().map(|(_, r)| r).collect();
    let got: Vec<(&str, u8, u64)> = recs.iter().map(|r| (name(r), r.depth, r.args[0])).collect();
    let [event, span] = got.as_slice() else {
        panic!("the event and the span: {got:?}")
    };
    assert_eq!(*span, ("test.tracing", 0, 9));
    assert_eq!(event.1, 1, "the event inside the span is one deeper");
}
