//! Repeating sequences in an events track's items, found and written as items of another track (CORE-7).
//!
//! A repeat is a stretch of items where one sequence of at most [RepeatOptions::depth] items comes at least twice in
//! a row, ending on a whole sequence: with depth 2, items `0 1 2 3 1 2 1 2 1 2 3 3 3 1 2` hold `(1 2)` three times
//! and `(3)` three times. Two items match when their payloads are equal, and their flags when
//! [RepeatOptions::compare_flags] asks. The search goes left to right: from the first item not yet in a repeat it
//! takes the sequence length whose repeats cover the most items, the shortest on a tie, and goes on after them. An
//! item where no sequence repeats is passed over.
//!
//! A repeat is written as one item spanning its items, half-open as every span of the store: from the first item's
//! start to the latest end of its items. A repeat of instants is a span from the first instant to the last, or an
//! instant when they share one tick.

use crate::error::StoreError;
use crate::events::EventsWriter;
use crate::read::EventItem;
use eventfull_time::Tick;

/// How [find_repeats] matches items and what it puts into each repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatOptions {
    /// The longest sequence looked for, in items; 0 finds nothing. The search costs up to depth squared per item.
    pub depth: usize,
    /// A repeat carries the OR of its items' flags; else 0.
    pub propagate_flags: bool,
    /// Items match only when their flags are equal too; else payloads alone decide.
    pub compare_flags: bool,
    /// A repeat carries an empty payload; else the payload of its first item.
    pub unit_payload: bool,
}

/// One repeat found, as the item [write_repeats] writes for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    /// The earliest start of its items.
    pub start: i64,
    /// The latest end of its items.
    pub end: i64,
    /// The OR of its items' flags, see [RepeatOptions::propagate_flags].
    pub flags: u32,
    /// Its first item's payload, see [RepeatOptions::unit_payload].
    pub payload: Vec<u8>,
}

/// The repeats in `items`, in order; `items` come in order of start, as a read of a track returns them.
pub fn find_repeats<'a>(items: impl IntoIterator<Item = &'a EventItem>, options: &RepeatOptions) -> Vec<Repeat> {
    let items: Vec<&EventItem> = items.into_iter().collect();
    let same = |a: &EventItem, b: &EventItem| a.payload == b.payload && (!options.compare_flags || a.flags == b.flags);
    let mut found = vec![];
    let mut rest = items.as_slice();
    while let Some((first, after)) = rest.split_first() {
        let Some((stretch, next)) = longest_repeat(rest, options.depth, same) else {
            rest = after;
            continue;
        };
        found.push(Repeat {
            start: stretch.iter().fold(first.start, |s, i| s.min(i.start)),
            end: stretch.iter().fold(first.end, |e, i| e.max(i.end)),
            flags: if options.propagate_flags {
                stretch.iter().fold(0, |f, i| f | i.flags)
            } else {
                0
            },
            payload: if options.unit_payload { vec![] } else { first.payload.clone() },
        });
        rest = next;
    }
    found
}

/// The longest stretch at the front of `items` that is two or more whole repeats of one sequence of at most `depth`
/// items, and what follows it; None when no sequence repeats there.
fn longest_repeat<'s, 'a>(
    items: &'s [&'a EventItem],
    depth: usize,
    same: impl Fn(&EventItem, &EventItem) -> bool,
) -> Option<(&'s [&'a EventItem], &'s [&'a EventItem])> {
    let mut best = 0;
    for len in 1..=depth.min(items.len() / 2) {
        // items from `len` on that match the item `len` before them
        let along = items.iter().zip(items.iter().skip(len)).take_while(|(a, b)| same(a, b)).count();
        let covered = (len + along) / len * len;
        if along >= len && covered > best {
            best = covered;
        }
    }
    if best == 0 { None } else { items.split_at_checked(best) }
}

/// Push the repeats [find_repeats] finds in `items` to `out`, in order; returns how many.
///
/// # Errors
///
/// What [EventsWriter::push] refuses: a repeat longer than an instant on an instants track, flags on a track without
/// them. The repeats before it are pushed.
pub fn write_repeats<'a>(
    items: impl IntoIterator<Item = &'a EventItem>,
    options: &RepeatOptions,
    out: &mut EventsWriter,
) -> Result<usize, StoreError> {
    let found = find_repeats(items, options);
    for r in &found {
        out.push(Tick(r.start), Tick(r.end), r.flags, &r.payload)?;
    }
    Ok(found.len())
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Instants at ticks 0, 1, 2, ... with one-byte payloads and no flags.
    fn items(payloads: &[u8]) -> Vec<EventItem> {
        flagged(payloads, &vec![0; payloads.len()])
    }

    fn flagged(payloads: &[u8], flags: &[u32]) -> Vec<EventItem> {
        (0..payloads.len())
            .map(|i| EventItem {
                ordinal: i as u64,
                start: i as i64,
                end: i as i64,
                flags: flags[i],
                payload: vec![payloads[i]],
                suspect: false,
            })
            .collect()
    }

    fn opts(depth: usize) -> RepeatOptions {
        RepeatOptions {
            depth,
            propagate_flags: false,
            compare_flags: false,
            unit_payload: true,
        }
    }

    fn spans(found: &[Repeat]) -> Vec<(i64, i64)> {
        found.iter().map(|r| (r.start, r.end)).collect()
    }

    fn find(payloads: &[u8], depth: usize) -> Vec<(i64, i64)> {
        spans(&find_repeats(&items(payloads), &opts(depth)))
    }

    // Ported from eventfull_legacy's repeating_sequences tests.

    #[test]
    fn repeat_nothing_in_distinct_or_empty() {
        assert_eq!(find(&[1, 2, 3, 4], 2), vec![]);
        assert_eq!(find(&[], 2), vec![]);
    }

    #[test]
    fn repeat_starts_from_match_ends_on_match() {
        assert_eq!(find(&[1, 1, 1, 1, 2, 1, 2, 1], 2), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn repeat_starts_from_match() {
        assert_eq!(find(&[1, 1, 1, 1, 2, 1, 2, 1, 3], 2), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn repeat_the_only_sequence() {
        assert_eq!(find(&[1, 1, 1, 1], 2), vec![(0, 3)]);
    }

    #[test]
    fn repeat_incomplete() {
        assert_eq!(find(&[7, 6, 5, 1, 2, 1, 7, 6], 2), vec![]);
    }

    #[test]
    fn repeat_bait() {
        assert_eq!(find(&[7, 6, 5, 1, 2, 1, 3, 1, 3, 7, 6], 2), vec![(5, 8)]);
    }

    #[test]
    fn repeat_doc_example() {
        assert_eq!(find(&[0, 1, 2, 3, 1, 2, 1, 2, 1, 2, 3, 3, 3, 1, 2], 2), vec![(4, 9), (10, 12)]);
    }

    // Defects of the legacy code.

    #[test]
    fn repeat_depth_0_finds_nothing() {
        assert_eq!(find(&[1, 1, 1], 0), vec![]);
    }

    #[test]
    fn repeat_depth_1_finds_a_pair() {
        assert_eq!(find(&[1, 1], 1), vec![(0, 1)]);
        assert_eq!(find(&[5, 1, 1], 1), vec![(1, 2)]);
        assert_eq!(find(&[1, 1, 2, 2], 1), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn repeat_pair_at_the_end() {
        assert_eq!(find(&[1, 2, 1, 2, 3, 3], 2), vec![(0, 3), (4, 5)]);
        assert_eq!(find(&[1, 1, 2, 2], 2), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn repeat_shorter_than_depth_at_the_end() {
        assert_eq!(find(&[9, 1, 2, 1, 2], 3), vec![(1, 4)]);
    }

    #[test]
    fn repeat_longest_stretch_wins() {
        assert_eq!(find(&[1, 1, 2, 1, 1, 2, 1, 1, 2], 3), vec![(0, 8)]);
    }

    #[test]
    fn repeat_ends_on_a_whole_sequence() {
        // the trailing 1 of (1, 2) (1, 2) 1 starts the next stretch
        assert_eq!(find(&[1, 2, 1, 2, 1, 1, 1], 2), vec![(0, 3), (4, 6)]);
    }

    #[test]
    fn repeat_payload_is_the_first_item() {
        let o = RepeatOptions { unit_payload: false, ..opts(2) };
        let found = find_repeats(&items(&[1, 2, 1, 2, 3]), &o);
        assert_eq!(found, vec![Repeat { start: 0, end: 3, flags: 0, payload: vec![1] }]);
        let found = find_repeats(&items(&[1, 2, 1, 2]), &o);
        assert_eq!(found, vec![Repeat { start: 0, end: 3, flags: 0, payload: vec![1] }]);
    }

    #[test]
    fn repeat_flags_compared_when_asked() {
        let it = flagged(&[1, 1, 1, 1], &[0, 0, 4, 4]);
        assert_eq!(spans(&find_repeats(&it, &opts(1))), vec![(0, 3)], "flags ignored");
        let o = RepeatOptions { compare_flags: true, ..opts(1) };
        assert_eq!(spans(&find_repeats(&it, &o)), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn repeat_flags_propagated_when_asked() {
        let it = flagged(&[1, 1, 1, 1, 2], &[1, 0, 2, 0, 8]);
        let o = RepeatOptions { propagate_flags: true, ..opts(1) };
        assert_eq!(find_repeats(&it, &o)[0].flags, 3);
        assert_eq!(find_repeats(&it, &opts(1))[0].flags, 0);
    }

    #[test]
    fn repeat_spans_end_at_the_latest_end() {
        let mut it = items(&[1, 1, 1]);
        it[0].end = 10;
        it[1].end = 4;
        it[2].end = 5;
        assert_eq!(spans(&find_repeats(&it, &opts(1))), vec![(0, 10)]);
    }

    /// The stretches by definition: from the first item not yet in a stretch, each period's count of whole repeats
    /// compared as slices; the most items wins, the shortest period on a tie.
    fn model(keys: &[(u8, u32)], depth: usize) -> Vec<(usize, usize)> {
        let mut out = vec![];
        let mut i = 0;
        while i < keys.len() {
            let mut best = (0, 0);
            for p in 1..=depth {
                let rest = &keys[i..];
                let Some(first) = rest.get(..p) else { break };
                let count = rest.chunks_exact(p).take_while(|c| *c == first).count();
                if count >= 2 && count * p > best.0 {
                    best = (count * p, p);
                }
            }
            if best.0 == 0 {
                i += 1;
            } else {
                out.push((i, i + best.0 - 1));
                i += best.0;
            }
        }
        out
    }

    proptest! {
        #[test]
        fn repeat_matches_the_model(
            keys in proptest::collection::vec((0u8..3, 0u32..2), 0..60),
            depth in 0usize..5,
            compare_flags: bool,
        ) {
            let payloads: Vec<u8> = keys.iter().map(|k| k.0).collect();
            let flags: Vec<u32> = keys.iter().map(|k| k.1).collect();
            let it = flagged(&payloads, &flags);
            let o = RepeatOptions { depth, propagate_flags: true, compare_flags, unit_payload: false };
            let found = find_repeats(&it, &o);
            let keyed: Vec<(u8, u32)> = keys.iter().map(|&(p, f)| (p, if compare_flags { f } else { 0 })).collect();
            let want: Vec<Repeat> = model(&keyed, depth)
                .into_iter()
                .map(|(a, b)| Repeat {
                    start: a as i64,
                    end: b as i64,
                    flags: flags[a..=b].iter().fold(0, |x, f| x | f),
                    payload: vec![payloads[a]],
                })
                .collect();
            prop_assert_eq!(found, want);
        }
    }

    #[test]
    fn repeat_finds_a_planted_sequence_in_bursty_traffic() {
        // a periodic three-frame exchange planted at known places in otherwise distinct frames, at datagen's ticks
        let w = eventfull_datagen::bursty(2000, 17);
        let planted = [(100usize, 5usize), (900, 2), (1500, 40)];
        let mut payloads: Vec<Vec<u8>> = (0..w.starts.len()).map(|i| (i as u32).to_le_bytes().to_vec()).collect();
        for &(at, times) in &planted {
            for k in 0..times * 3 {
                payloads[at + k] = vec![0xa0 + (k % 3) as u8];
            }
        }
        let it: Vec<EventItem> = w
            .starts
            .iter()
            .zip(payloads)
            .enumerate()
            .map(|(i, (s, payload))| EventItem {
                ordinal: i as u64,
                start: *s,
                end: *s,
                flags: 0,
                payload,
                suspect: false,
            })
            .collect();
        let o = RepeatOptions { unit_payload: false, ..opts(4) };
        let want: Vec<Repeat> = planted
            .iter()
            .map(|&(at, times)| Repeat {
                start: w.starts[at],
                end: w.starts[at + times * 3 - 1],
                flags: 0,
                payload: vec![0xa0],
            })
            .collect();
        assert_eq!(find_repeats(&it, &o), want);
    }
}
