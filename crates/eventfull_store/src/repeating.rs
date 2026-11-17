//! Repeating sequences in an events track's items, found and written as items of another track (CORE-7).
//!
//! A repeat is a stretch of items where one sequence of at most [RepeatOptions::depth] items, of any length up to it,
//! comes at least twice in a row, ending on a whole sequence: with depth 2, items `0 1 2 3 1 2 1 2 1 2 3 3 3 1 2` hold
//! `(1 2)` three times and `(3)` three times. Two items match when their payloads are equal, and their flags when
//! [RepeatOptions::compare_flags] asks. The search goes left to right: from the first item not yet in a repeat it
//! takes the sequence length whose repeats cover the most items, the shortest on a tie, and goes on after them. An
//! item where no sequence repeats is passed over.
//!
//! A [RepeatFinder] takes items one at a time, so a finished track and a live one are searched by the same code; a
//! repeat comes out once the item that ends it is in, or at [RepeatFinder::finish]. It holds at most
//! [RepeatOptions::history_bytes_max] payload bytes: a long repeat is kept as its first sequence, its last `depth`
//! items and the start, end and flags of the rest. When the next item would take it past the limit, the finder
//! decides with what it holds, as if the track broke off before that item: the repeat with the most items so far is
//! taken, and the items after it are searched again with the new one. A repeat may then be cut in two, or a repeat
//! of long payloads missed. A single item longer than the limit is held alone.
//!
//! A repeat is written as one item spanning its items, half-open as every span of the store: from the first item's
//! start to the latest end of its items. A repeat of instants is a span from the first instant to the last, or an
//! instant when they share one tick. Its payload is a [RepeatedSequence](eventfull_core::RepeatedSequence): the sequence and how many times it came.
//! The items go to an [EventsWriter] the caller gives ([write_repeats]) or back to the caller ([find_repeats]); a
//! derived run of its own, unsaved, waits on the RAM store's unsaved runs (RS3).

use std::collections::VecDeque;

use eventfull_core::RepeatedSequenceOwned;
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

use crate::error::{Refused, StoreError};
use crate::events::EventsWriter;
use crate::read::EventItem;

/// The default of [RepeatOptions::history_bytes_max]: 1 MiB of payloads.
pub const REPEAT_HISTORY_BYTES_MAX_DEFAULT: usize = 1 << 20;

/// How a [RepeatFinder] matches items, what it puts into each repeat and how much it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatOptions {
    /// The longest sequence looked for, in items: every length from 1 to it is. 0 is refused. The search costs up
    /// to depth squared per item.
    pub depth: usize,
    /// A repeat carries the OR of its items' flags; else 0.
    pub propagate_flags: bool,
    /// Items match only when their flags are equal too; else payloads alone decide.
    pub compare_flags: bool,
    /// A repeat carries no sequence, and is written with an empty payload.
    pub unit_payload: bool,
    /// The most payload bytes the finder holds, see the [module docs](crate::repeating).
    pub history_bytes_max: usize,
}

impl RepeatOptions {
    /// Sequences of up to `depth` items, payloads alone compared, flags dropped, the sequence kept, the default limit.
    pub fn new(depth: usize) -> Self {
        RepeatOptions {
            depth,
            propagate_flags: false,
            compare_flags: false,
            unit_payload: false,
            history_bytes_max: REPEAT_HISTORY_BYTES_MAX_DEFAULT,
        }
    }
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
    /// The payloads of the repeated sequence, in order; empty with [RepeatOptions::unit_payload].
    pub sequence: Vec<Vec<u8>>,
    /// Times the sequence came in a row, at least 2.
    pub cycles: u64,
}

impl Repeat {
    /// The payload [write_repeats] gives the repeat's item: its [RepeatedSequence](eventfull_core::RepeatedSequence),
    /// or nothing with [RepeatOptions::unit_payload].
    ///
    /// # Errors
    ///
    /// [StoreError::Encode] when the sequence does not encode.
    pub fn payload(&self, options: &RepeatOptions) -> Result<Vec<u8>, StoreError> {
        if options.unit_payload {
            return Ok(vec![]);
        }
        let seq = RepeatedSequenceOwned { cycles: self.cycles, sequence: self.sequence.clone() };
        seq.to_ww_bytes_owned().map_err(StoreError::Encode)
    }
}

/// An item as the finder holds it.
#[derive(Debug)]
struct Held {
    start: i64,
    end: i64,
    flags: u32,
    payload: Vec<u8>,
}

/// Start, end and flags of the items of a repeat no longer held.
#[derive(Debug, Clone, Copy)]
struct Folded {
    count: usize,
    start: i64,
    end: i64,
    flags: u32,
}

/// One sequence length's match from the front of the window.
#[derive(Debug, Clone, Copy)]
struct Period {
    /// Items from `len` on that match the item `len` before them, in a row.
    along: usize,
    alive: bool,
}

impl Period {
    /// Items its whole repeats cover; 0 below two.
    fn covered(self, len: usize) -> usize {
        if self.along >= len { (len + self.along) / len * len } else { 0 }
    }
}

/// Repeats in items fed in order of start, one at a time: see the [module docs](crate::repeating).
#[derive(Debug)]
pub struct RepeatFinder {
    options: RepeatOptions,
    /// The window from the first item not yet in a repeat: its first `depth` items, then those after `folded`.
    held: VecDeque<Held>,
    /// Items of the window between the first `depth` and the rest, no longer held: all in the repeat to come.
    folded: Folded,
    /// Items in the window, held and folded.
    len: usize,
    /// Payload bytes held.
    bytes: usize,
    /// The match of sequence length `i + 1`, for each length the window has reached.
    periods: Vec<Period>,
    /// Items to feed again after a decision, before the next pushed one.
    queue: VecDeque<Held>,
    found: VecDeque<Repeat>,
    /// Payload buffers of items no longer held, reused.
    spare: Vec<Vec<u8>>,
}

impl RepeatFinder {
    /// A finder with nothing fed.
    ///
    /// # Errors
    ///
    /// [Refused::RepeatDepthZero] for depth 0.
    pub fn new(options: RepeatOptions) -> Result<Self, StoreError> {
        if options.depth == 0 {
            return Err(StoreError::Refused(Refused::RepeatDepthZero));
        }
        Ok(RepeatFinder {
            options,
            held: VecDeque::new(),
            folded: Folded { count: 0, start: 0, end: 0, flags: 0 },
            len: 0,
            bytes: 0,
            periods: vec![],
            queue: VecDeque::new(),
            found: VecDeque::new(),
            spare: vec![],
        })
    }

    /// Feed the next item; the repeats it ends are taken with [Self::drain].
    pub fn push(&mut self, item: &EventItem) {
        let mut payload = self.spare.pop().unwrap_or_default();
        payload.clone_from(&item.payload);
        self.queue.push_back(Held { start: item.start, end: item.end, flags: item.flags, payload });
        self.run_queue();
    }

    /// The repeats found so far and not yet taken, in order.
    pub fn drain(&mut self) -> std::collections::vec_deque::Drain<'_, Repeat> {
        self.found.drain(..)
    }

    /// End the input: every repeat not yet taken, the ones the last items hold included.
    pub fn finish(mut self) -> Vec<Repeat> {
        while self.len > 0 {
            self.decide();
            self.run_queue();
        }
        self.found.into()
    }

    /// Payload bytes held now, at most [RepeatOptions::history_bytes_max] unless one item alone is longer.
    pub fn held_bytes(&self) -> usize {
        self.bytes
    }

    /// Items held now.
    pub fn held_items(&self) -> usize {
        self.held.len()
    }

    fn run_queue(&mut self) {
        while let Some(item) = self.queue.pop_front() {
            if self.len > 0 && self.bytes + item.payload.len() > self.options.history_bytes_max {
                self.queue.push_front(item);
                self.decide();
            } else {
                self.step(item);
            }
        }
    }

    fn same(&self, a: &Held, b: &Held) -> bool {
        a.payload == b.payload && (!self.options.compare_flags || a.flags == b.flags)
    }

    /// The held item at window index `at`, one not folded.
    fn at(&self, at: usize) -> Option<&Held> {
        let pos = if at < self.options.depth { at } else { at - self.folded.count };
        self.held.get(pos)
    }

    fn step(&mut self, item: Held) {
        let k = self.len;
        for len in 1..=self.options.depth.min(k) {
            if self.periods.len() < len {
                self.periods.push(Period { along: 0, alive: true });
            }
            let matched = self.at(k - len).is_some_and(|back| self.same(back, &item));
            if let Some(p) = self.periods.get_mut(len - 1)
                && p.alive
            {
                if matched {
                    p.along += 1;
                } else {
                    p.alive = false;
                }
            }
        }
        self.bytes += item.payload.len();
        self.held.push_back(item);
        self.len += 1;
        self.fold();
        if self.periods.len() == self.options.depth && self.periods.iter().all(|p| !p.alive) {
            self.decide();
        }
    }

    /// The most items a repeat from the window's front covers, and its sequence length; (0, 0) for none.
    fn best(&self) -> (usize, usize) {
        let mut best = (0, 0);
        for (i, p) in self.periods.iter().enumerate() {
            let covered = p.covered(i + 1);
            if covered > best.0 {
                best = (covered, i + 1);
            }
        }
        best
    }

    /// Fold the held items that are surely in the coming repeat and that no later item is compared with.
    fn fold(&mut self) {
        let depth = self.options.depth;
        let sure = self.best().0;
        while depth + self.folded.count < sure && depth + self.folded.count + depth < self.len {
            let Some(item) = self.held.remove(depth) else { break };
            let f = &mut self.folded;
            if f.count == 0 {
                (f.start, f.end, f.flags) = (item.start, item.end, item.flags);
            } else {
                (f.start, f.end, f.flags) = (f.start.min(item.start), f.end.max(item.end), f.flags | item.flags);
            }
            f.count += 1;
            self.bytes -= item.payload.len();
            self.spare.push(item.payload);
        }
    }

    /// Take the repeat at the window's front, or pass over its first item, and queue the rest to be fed again.
    fn decide(&mut self) {
        let (covered, len) = self.best();
        let f = self.folded;
        // the folded items lie inside the repeat, which covers more items than it
        let mut taken: Vec<Held> = self.held.drain(..if covered == 0 { 1 } else { covered - f.count }).collect();
        if covered > 0 {
            let (mut start, mut end, mut flags) = (i64::MAX, i64::MIN, 0);
            for i in &taken {
                (start, end, flags) = (start.min(i.start), end.max(i.end), flags | i.flags);
            }
            if f.count > 0 {
                (start, end, flags) = (start.min(f.start), end.max(f.end), flags | f.flags);
            }
            let sequence = if self.options.unit_payload {
                vec![]
            } else {
                taken.iter_mut().take(len).map(|i| std::mem::take(&mut i.payload)).collect()
            };
            self.found.push_back(Repeat {
                start,
                end,
                flags: if self.options.propagate_flags { flags } else { 0 },
                sequence,
                cycles: (covered / len) as u64,
            });
        }
        self.spare.extend(taken.into_iter().map(|i| i.payload).filter(|p| p.capacity() > 0));
        for item in self.held.drain(..).rev() {
            self.queue.push_front(item);
        }
        self.folded = Folded { count: 0, start: 0, end: 0, flags: 0 };
        self.len = 0;
        self.bytes = 0;
        self.periods.clear();
    }
}

/// The repeats in `items`, which come in order of start as a read of a track returns them: one [RepeatFinder] fed
/// every item, then finished.
///
/// # Errors
///
/// [Refused::RepeatDepthZero] for depth 0.
pub fn find_repeats<'a>(items: impl IntoIterator<Item = &'a EventItem>, options: &RepeatOptions) -> Result<Vec<Repeat>, StoreError> {
    let mut finder = RepeatFinder::new(*options)?;
    for item in items {
        finder.push(item);
    }
    Ok(finder.finish())
}

/// Push the repeats in `items` to `out` as they are found, in order, each with [Repeat::payload]; returns how many.
///
/// # Errors
///
/// [Refused::RepeatDepthZero] for depth 0; what [EventsWriter::push] refuses: a repeat longer than an instant on an
/// instants track, flags on a track without them. The repeats before it are pushed.
pub fn write_repeats<'a>(
    items: impl IntoIterator<Item = &'a EventItem>,
    options: &RepeatOptions,
    out: &mut EventsWriter,
) -> Result<usize, StoreError> {
    let mut finder = RepeatFinder::new(*options)?;
    let mut written = 0;
    let mut put = |r: Repeat| -> Result<(), StoreError> {
        out.push(Tick(r.start), Tick(r.end), r.flags, &r.payload(options)?)?;
        written += 1;
        Ok(())
    };
    for item in items {
        finder.push(item);
        for r in finder.drain() {
            put(r)?;
        }
    }
    for r in finder.finish() {
        put(r)?;
    }
    Ok(written)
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
        RepeatOptions { unit_payload: true, ..RepeatOptions::new(depth) }
    }

    fn found(items: &[EventItem], options: &RepeatOptions) -> Vec<Repeat> {
        find_repeats(items, options).expect("depth above 0")
    }

    fn spans(found: &[Repeat]) -> Vec<(i64, i64)> {
        found.iter().map(|r| (r.start, r.end)).collect()
    }

    fn find(payloads: &[u8], depth: usize) -> Vec<(i64, i64)> {
        spans(&found(&items(payloads), &opts(depth)))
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

    /// R7: the example of the docs.
    #[test]
    fn repeat_doc_example() {
        assert_eq!(find(&[0, 1, 2, 3, 1, 2, 1, 2, 1, 2, 3, 3, 3, 1, 2], 2), vec![(4, 9), (10, 12)]);
    }

    // Defects of the legacy code, R1 to R10 of the design.

    /// R1: no repeat without two whole cycles.
    #[test]
    fn repeat_no_false_repeat_without_a_full_cycle() {
        assert_eq!(find(&[1, 2, 2, 1, 3], 2), vec![(1, 2)]);
        assert_eq!(find(&[1, 2, 3, 1, 2], 3), vec![]);
    }

    /// R10: depth 0 refused with a typed error.
    #[test]
    fn repeat_depth_0_refused() {
        let refused = find_repeats(&items(&[1, 1, 1]), &opts(0));
        assert!(matches!(refused, Err(StoreError::Refused(Refused::RepeatDepthZero))), "{refused:?}");
        assert!(RepeatFinder::new(opts(0)).is_err());
    }

    /// R2, R10: depth 1 finds two equal items, at the end too.
    #[test]
    fn repeat_depth_1_finds_a_pair() {
        assert_eq!(find(&[1, 1], 1), vec![(0, 1)]);
        assert_eq!(find(&[5, 1, 1], 1), vec![(1, 2)]);
        assert_eq!(find(&[1, 1, 2, 2], 1), vec![(0, 1), (2, 3)]);
        assert_eq!(find(&[1, 2, 1, 2], 1), vec![], "depth 1 looks for one item only");
    }

    /// R2: a pair at the end after an earlier repeat.
    #[test]
    fn repeat_pair_at_the_end() {
        assert_eq!(find(&[1, 2, 1, 2, 3, 3], 2), vec![(0, 3), (4, 5)]);
        assert_eq!(find(&[1, 1, 2, 2], 2), vec![(0, 1), (2, 3)]);
    }

    /// R3: every length up to depth is looked for.
    #[test]
    fn repeat_shorter_than_depth_at_the_end() {
        assert_eq!(find(&[9, 1, 2, 1, 2], 3), vec![(1, 4)]);
        assert_eq!(find(&[9, 4, 4, 4], 5), vec![(1, 3)]);
    }

    #[test]
    fn repeat_longest_stretch_wins() {
        assert_eq!(find(&[1, 1, 2, 1, 1, 2, 1, 1, 2], 3), vec![(0, 8)]);
    }

    /// R4: a broken match keeps its items for the next search.
    #[test]
    fn repeat_ends_on_a_whole_sequence() {
        // the trailing 1 of (1, 2) (1, 2) 1 starts the next stretch
        assert_eq!(find(&[1, 2, 1, 2, 1, 1, 1], 2), vec![(0, 3), (4, 6)]);
    }

    /// R5: a repeat carries its whole sequence and its count of cycles.
    #[test]
    fn repeat_carries_the_sequence_and_cycles() {
        let o = RepeatOptions::new(3);
        let want = Repeat {
            start: 1,
            end: 6,
            flags: 0,
            sequence: vec![vec![1], vec![2]],
            cycles: 3,
        };
        assert_eq!(found(&items(&[0, 1, 2, 1, 2, 1, 2, 3]), &o), vec![want]);
        assert_eq!(found(&items(&[1, 2, 1, 2]), &opts(2))[0].sequence, Vec::<Vec<u8>>::new(), "unit payload");
    }

    /// R5: the written payload decodes back to the sequence and count; a unit payload is empty.
    #[test]
    fn repeat_payload_decodes_to_the_sequence() {
        let o = RepeatOptions::new(2);
        let r = &found(&items(&[7, 8, 7, 8, 7, 8]), &o)[0];
        let back = RepeatedSequenceOwned::from_ww_bytes_owned(&r.payload(&o).expect("encodes")).expect("decodes");
        assert_eq!(back, RepeatedSequenceOwned { cycles: 3, sequence: vec![vec![7], vec![8]] });
        assert_eq!(r.payload(&opts(2)).expect("unit"), Vec::<u8>::new());
    }

    /// CORE-15, R10: flags out of the key by default, in it when asked.
    #[test]
    fn repeat_flags_in_or_out_of_the_key() {
        let it = flagged(&[1, 1, 1, 1], &[0, 0, 4, 4]);
        assert_eq!(spans(&found(&it, &opts(1))), vec![(0, 3)], "flags out of the key");
        let o = RepeatOptions { compare_flags: true, ..opts(1) };
        assert_eq!(spans(&found(&it, &o)), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn repeat_flags_propagated_when_asked() {
        let it = flagged(&[1, 1, 1, 1, 2], &[1, 0, 2, 0, 8]);
        let o = RepeatOptions { propagate_flags: true, ..opts(1) };
        assert_eq!(found(&it, &o)[0].flags, 3);
        assert_eq!(found(&it, &opts(1))[0].flags, 0);
    }

    /// R6: the end is the latest end of the items.
    #[test]
    fn repeat_spans_end_at_the_latest_end() {
        let mut it = items(&[1, 1, 1]);
        it[0].end = 10;
        it[1].end = 4;
        it[2].end = 5;
        assert_eq!(spans(&found(&it, &opts(1))), vec![(0, 10)]);
    }

    /// R10: spans that overlap each other and the next repeat's items.
    #[test]
    fn repeat_overlapping_spans() {
        let mut it = items(&[1, 2, 1, 2, 3, 3]);
        for (i, e) in [50, 3, 4, 20, 30, 6].iter().enumerate() {
            it[i].end = *e;
        }
        it[1].start = 0;
        assert_eq!(spans(&found(&it, &opts(2))), vec![(0, 50), (4, 30)]);
    }

    /// The stretches by definition: from the first item not yet in a stretch, each period's count of whole repeats
    /// compared as slices; the most items wins, the shortest period on a tie. As (first, last, period).
    fn model(keys: &[(u8, u32)], depth: usize) -> Vec<(usize, usize, usize)> {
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
                out.push((i, i + best.0 - 1, best.1));
                i += best.0;
            }
        }
        out
    }

    proptest! {
        /// R3, R8: the finder equals the model; fed in any split, it equals one pass.
        #[test]
        fn repeat_any_split_equals_one_pass_and_the_model(
            keys in proptest::collection::vec((0u8..3, 0u32..2), 0..60),
            depth in 1usize..5,
            compare_flags: bool,
            cuts in proptest::collection::vec(0usize..60, 0..8),
        ) {
            let payloads: Vec<u8> = keys.iter().map(|k| k.0).collect();
            let flags: Vec<u32> = keys.iter().map(|k| k.1).collect();
            let it = flagged(&payloads, &flags);
            let o = RepeatOptions { propagate_flags: true, compare_flags, ..RepeatOptions::new(depth) };
            let one = found(&it, &o);

            let mut finder = RepeatFinder::new(o).expect("depth above 0");
            let mut split = vec![];
            for (i, item) in it.iter().enumerate() {
                finder.push(item);
                if cuts.contains(&i) {
                    split.extend(finder.drain());
                }
            }
            split.extend(finder.finish());
            prop_assert_eq!(&split, &one);

            let keyed: Vec<(u8, u32)> = keys.iter().map(|&(p, f)| (p, if compare_flags { f } else { 0 })).collect();
            let want: Vec<Repeat> = model(&keyed, depth)
                .into_iter()
                .map(|(a, b, p)| Repeat {
                    start: a as i64,
                    end: b as i64,
                    flags: flags[a..=b].iter().fold(0, |x, f| x | f),
                    sequence: payloads[a..a + p].iter().map(|x| vec![*x]).collect(),
                    cycles: ((b + 1 - a) / p) as u64,
                })
                .collect();
            prop_assert_eq!(one, want);
        }

        /// R9: under any limit the finder holds no more, and every repeat it gives is one.
        #[test]
        fn repeat_within_a_small_limit_gives_true_repeats(
            keys in proptest::collection::vec((0u8..3, 1usize..6), 0..80),
            depth in 1usize..5,
            history_bytes_max in 0usize..40,
        ) {
            let it: Vec<EventItem> = keys
                .iter()
                .enumerate()
                .map(|(i, &(p, n))| EventItem {
                    ordinal: i as u64, start: i as i64, end: i as i64, flags: 0, payload: vec![p; n], suspect: false,
                })
                .collect();
            let o = RepeatOptions { history_bytes_max, ..RepeatOptions::new(depth) };
            let mut finder = RepeatFinder::new(o).expect("depth above 0");
            let mut out = vec![];
            for item in &it {
                finder.push(item);
                prop_assert!(finder.held_bytes() <= history_bytes_max || finder.held_items() == 1, "{} bytes", finder.held_bytes());
                out.extend(finder.drain());
            }
            out.extend(finder.finish());
            let mut after = 0;
            for r in &out {
                prop_assert!(r.start >= after, "in order, apart");
                let (a, b) = (r.start as usize, r.end as usize);
                let n = r.sequence.len();
                prop_assert!(r.cycles >= 2 && (1..=depth).contains(&n));
                prop_assert_eq!(b + 1 - a, n * r.cycles as usize);
                for (k, item) in it[a..=b].iter().enumerate() {
                    prop_assert_eq!(&item.payload, &r.sequence[k % n]);
                }
                after = r.end + 1;
            }
        }
    }

    /// R9: a repeat of 10 M items stays within a few items held and goes through in a time budget.
    #[test]
    fn repeat_ten_million_items_held_bounded() {
        let started = std::time::Instant::now();
        let o = RepeatOptions { propagate_flags: true, ..RepeatOptions::new(4) };
        let mut finder = RepeatFinder::new(o).expect("depth above 0");
        let mut item = EventItem {
            ordinal: 0,
            start: 0,
            end: 0,
            flags: 0,
            payload: vec![0; 8],
            suspect: false,
        };
        let (mut bytes_max, mut items_max) = (0, 0);
        let n: i64 = 9_999_999;
        for i in 0..n {
            (item.start, item.end, item.flags) = (i, i + 2, u32::from(i == 5_000_000));
            item.payload[0] = (i % 3) as u8;
            finder.push(&item);
            bytes_max = bytes_max.max(finder.held_bytes());
            items_max = items_max.max(finder.held_items());
        }
        let out = finder.finish();
        let sequence = (0..3).map(|b| vec![b, 0, 0, 0, 0, 0, 0, 0]).collect();
        assert_eq!(out, vec![Repeat { start: 0, end: n + 1, flags: 1, sequence, cycles: 3_333_333 }]);
        assert!(items_max <= 3 * 4 + 2, "{items_max} items held");
        assert!(bytes_max <= 8 * items_max, "{bytes_max} bytes held");
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_secs(120), "took {took:?}");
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
        let want: Vec<Repeat> = planted
            .iter()
            .map(|&(at, times)| Repeat {
                start: w.starts[at],
                end: w.starts[at + times * 3 - 1],
                flags: 0,
                sequence: vec![vec![0xa0], vec![0xa1], vec![0xa2]],
                cycles: times as u64,
            })
            .collect();
        assert_eq!(found(&it, &RepeatOptions::new(4)), want);
    }
}
