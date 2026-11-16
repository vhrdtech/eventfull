//! The merge on read: which run owns each tick of a track, and the items of several sorted parts as one sorted list.
//!
//! A track's layers, oldest first, each reach a half-open span of ticks. The newest layer reaching a tick owns it
//! ([owners]): the result is a sorted list of disjoint spans, each with the run that owns it, found by one sweep
//! over the layer edges. An item shows when the run holding it owns its start tick, so each tick's items come from
//! one run, and an item of a run never splits.
//!
//! A part is one sorted run of items: a sealed chunk, an open chunk, the unsealed items of a stopped writer. Parts of
//! one run may overlap in time (a backfill run's chunks; one run that takes items in any order); parts of two runs
//! never share an owned tick. [merge] puts them in order of start, then run, then ordinal: parts that don't overlap
//! are concatenated whole, overlapping ones merged item by item.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use eventfull_time::TickSpan;

use crate::read::EventItem;

/// A stretch of ticks and the run that owns it: an index into the timeline track's runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owned {
    /// Half-open and never empty.
    pub span: TickSpan,
    pub run: usize,
}

/// The owner of every tick some layer reaches: `layers` oldest first, each its reach (None or an instant: nothing)
/// and its run. Sorted, disjoint, neighbours with one run joined. O(L log L) in the layers.
pub(crate) fn owners(layers: &[(Option<TickSpan>, usize)]) -> Vec<Owned> {
    let mut edges: Vec<(i64, usize)> = Vec::with_capacity(layers.len() * 2);
    for (i, (reach, _)) in layers.iter().enumerate() {
        if let Some(r) = reach
            && !r.is_instant()
        {
            edges.push((r.start().0, i));
            edges.push((r.end().0, i));
        }
    }
    edges.sort_unstable();
    let mut active = vec![false; layers.len()];
    let mut heap: BinaryHeap<usize> = BinaryHeap::new();
    let mut out: Vec<Owned> = Vec::new();
    let mut at = 0;
    while let Some(&(tick, _)) = edges.get(at) {
        // every edge at this tick: a layer starting here is pushed, one ending here leaves
        while let Some(&(t, layer)) = edges.get(at)
            && t == tick
        {
            let starts = layers.get(layer).and_then(|(r, _)| *r).is_some_and(|r| r.start().0 == t);
            if starts {
                *active.get_mut(layer).expect("edges name layers") = true;
                heap.push(layer);
            } else {
                *active.get_mut(layer).expect("edges name layers") = false;
            }
            at += 1;
        }
        while heap.peek().is_some_and(|l| active.get(*l) != Some(&true)) {
            heap.pop();
        }
        let (Some(&top), Some(&(next, _))) = (heap.peek(), edges.get(at)) else {
            continue;
        };
        let run = layers.get(top).map(|(_, r)| *r).expect("the heap holds layer indexes");
        let span = TickSpan::new(eventfull_time::Tick(tick), eventfull_time::Tick(next)).expect("edges are sorted");
        match out.last_mut() {
            Some(last) if last.run == run && last.span.end() == span.start() => last.span = last.span.hull(span),
            _ => out.push(Owned { span, run }),
        }
    }
    out
}

/// The index in `owned` of the span holding `tick`, if any.
pub(crate) fn owner_at(owned: &[Owned], tick: i64) -> Option<usize> {
    let i = owned.partition_point(|o| o.span.end().0 <= tick);
    owned.get(i).filter(|o| o.span.start().0 <= tick).map(|_| i)
}

/// Whether run `run` owns every tick from `first` to `last`, both included: a part whose starts lie there shows whole.
pub(crate) fn owns_all(owned: &[Owned], run: usize, first: i64, last: i64) -> bool {
    owner_at(owned, first)
        .and_then(|i| owned.get(i))
        .is_some_and(|o| o.run == run && last < o.span.end().0)
}

/// Keep the items of run `run`, sorted by start, whose start it owns: one walk over items and spans together.
pub(crate) fn keep_owned(items: &mut Vec<EventItem>, owned: &[Owned], run: usize) {
    let Some(first) = items.first() else { return };
    let mut i = owned.partition_point(|o| o.span.end().0 <= first.start);
    items.retain(|it| {
        while owned.get(i).is_some_and(|o| o.span.end().0 <= it.start) {
            i += 1;
        }
        owned.get(i).is_some_and(|o| o.run == run && o.span.start().0 <= it.start)
    });
}

/// The items of `parts`, each (run, items sorted by start then ordinal), as one list sorted by start, run, ordinal.
/// A part is copied whole up to the first item of any other part due before its next one, so parts that don't
/// overlap cost one heap step each.
pub(crate) fn merge(mut parts: Vec<(usize, Vec<EventItem>)>) -> Vec<(usize, EventItem)> {
    type Key = (i64, usize, u64);
    parts.retain(|(_, items)| !items.is_empty());
    parts.sort_by_key(|(run, items)| items.first().map(|i| (i.start, *run, i.ordinal)));
    let total = parts.iter().map(|(_, items)| items.len()).sum();
    let mut out = Vec::with_capacity(total);
    let mut iters: Vec<(usize, std::vec::IntoIter<EventItem>)> = parts.into_iter().map(|(r, items)| (r, items.into_iter())).collect();
    let first = |iters: &[(usize, std::vec::IntoIter<EventItem>)], p: usize| -> Option<Key> {
        iters.get(p).and_then(|(run, it)| it.as_slice().first().map(|i| (i.start, *run, i.ordinal)))
    };
    let mut heap: BinaryHeap<Reverse<(Key, usize)>> = BinaryHeap::new();
    let mut next_part = 0;
    loop {
        // parts join in order of their first item, once it is due
        while let Some(k) = first(&iters, next_part)
            && heap.peek().is_none_or(|Reverse((top, _))| k <= *top)
        {
            heap.push(Reverse((k, next_part)));
            next_part += 1;
        }
        let Some(Reverse((_, p))) = heap.pop() else { break };
        let limit = match (heap.peek().map(|Reverse((k, _))| *k), first(&iters, next_part)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let (run, it) = iters.get_mut(p).expect("part indexes are in range");
        let run = *run;
        while let Some(i) = it.as_slice().first()
            && limit.is_none_or(|l| (i.start, run, i.ordinal) <= l)
        {
            out.push((run, it.next().expect("peeked")));
        }
        if let Some(k) = first(&iters, p) {
            heap.push(Reverse((k, p)));
        }
    }
    out
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;
    use eventfull_time::Tick;
    use proptest::prelude::*;

    fn span(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a.min(b)), Tick(a.max(b))).expect("ordered")
    }

    /// The newest layer reaching `t`, by the definition.
    fn naive_owner(layers: &[(Option<TickSpan>, usize)], t: i64) -> Option<usize> {
        layers
            .iter()
            .rev()
            .find(|(r, _)| r.is_some_and(|r| r.start().0 <= t && t < r.end().0))
            .map(|(_, run)| *run)
    }

    fn item(start: i64, ordinal: u64) -> EventItem {
        EventItem {
            ordinal,
            start,
            end: start,
            flags: 0,
            payload: vec![],
            suspect: false,
        }
    }

    fn layers() -> impl Strategy<Value = Vec<(Option<TickSpan>, usize)>> {
        prop::collection::vec((prop::option::weighted(0.9, (-50i64..50, -50i64..50)), 0usize..4), 0..8)
            .prop_map(|v| v.into_iter().map(|(r, run)| (r.map(|(a, b)| span(a, b)), run)).collect())
    }

    proptest! {
        #[test]
        fn owners_match_the_newest_layer_at_every_tick(layers in layers()) {
            let owned = owners(&layers);
            for w in owned.windows(2) {
                prop_assert!(w[0].span.end() <= w[1].span.start(), "sorted and disjoint");
                prop_assert!(w[0].run != w[1].run || w[0].span.end() != w[1].span.start(), "neighbours joined");
            }
            for t in -55..55 {
                let got = owner_at(&owned, t).map(|i| owned[i].run);
                prop_assert_eq!(got, naive_owner(&layers, t), "tick {}", t);
            }
        }

        #[test]
        fn a_merge_keeps_owned_items_in_order(
            layers in layers(),
            parts in prop::collection::vec((0usize..4, prop::collection::vec(-55i64..55, 0..20)), 0..8),
        ) {
            let owned = owners(&layers);
            let mut naive = Vec::new();
            let mut sorted_parts = Vec::new();
            let mut ordinal = 0;
            for (run, starts) in parts {
                let mut items: Vec<EventItem> = starts.iter().map(|s| { ordinal += 1; item(*s, ordinal) }).collect();
                items.sort_by_key(|i| (i.start, i.ordinal));
                let whole = items.first().zip(items.last()).is_some_and(|(f, l)| owns_all(&owned, run, f.start, l.start));
                let before = items.clone();
                keep_owned(&mut items, &owned, run);
                if whole {
                    prop_assert_eq!(&items, &before, "a part owned whole keeps every item");
                }
                naive.extend(before.into_iter().filter(|i| naive_owner(&layers, i.start) == Some(run)).map(|i| (run, i)));
                sorted_parts.push((run, items));
            }
            naive.sort_by_key(|(run, i)| (i.start, *run, i.ordinal));
            prop_assert_eq!(merge(sorted_parts), naive);
        }
    }

    #[test]
    fn parts_that_do_not_overlap_are_copied_whole() {
        let a = (0, vec![item(0, 0), item(1, 1), item(2, 2)]);
        let b = (0, vec![item(5, 3), item(6, 4)]);
        let c = (0, vec![item(1, 5), item(7, 6)]);
        let starts: Vec<i64> = merge(vec![b, a, c]).into_iter().map(|(_, i)| i.start).collect();
        assert_eq!(starts, [0, 1, 1, 2, 5, 6, 7]);
    }
}
