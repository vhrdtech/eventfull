//! [KeyMap]: the anchors of a frame index, known part by part of its keys track.
//!
//! A frame needs the two anchors about it: the one before it gives where its group starts and the number of its first
//! frame, the one after it where the group ends. So a frame's place is known once the parts of the keys about it are
//! read. A key's own number needs every key before it, and the count of keys all of them: those are known from the
//! front on.

use std::collections::BTreeSet;

use crate::key_tape::KeyPart;

use super::{Anchor, Need};

/// Reads of parts that go by the frames' mean rate between the anchors known, after which a search halves instead: the
/// parts read for one frame stay few whatever the rate does.
const STEPS_BY_MEAN_MAX: u32 = 4;

/// What a part of the keys gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Unread,
    Read,
    /// A chunk of it does not read: as in a whole read of the keys, no key after it is numbered.
    Damaged,
    /// It could not be read, or its keys disagree with those about them: [TapeFrames::fault](super::TapeFrames::fault)
    /// tells why.
    Failed,
}

#[derive(Debug)]
struct Part {
    at: KeyPart,
    state: State,
}

/// The keys of the backfill run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Late {
    /// The run has one, and its keys are not read.
    Unread,
    /// Its anchors, in order; empty for a run without one.
    Read(Vec<Anchor>),
    Failed,
}

/// The two anchors about a place, none where there is none.
pub(super) type About = (Option<Anchor>, Option<Anchor>);

/// What the numbers of the keys are known to.
struct Front {
    /// The run's anchors numbered: the first this many
    visible: usize,
    /// The tick from which on keys are not known; None where all are
    until: Option<i64>,
}

/// The anchors known of a track, and the parts of its keys that are not read.
#[derive(Debug)]
pub(super) struct KeyMap {
    parts: Vec<Part>,
    /// The parts not read
    unread: BTreeSet<usize>,
    /// The first part whose keys end the numbering: damaged or failed
    stop: Option<usize>,
    /// The run's anchors in order, each with its part
    anchors: Vec<(Anchor, usize)>,
    late: Late,
}

/// A key's number and its anchor: None for key 0 where frame 0 is no anchor's.
pub(super) type Numbered = (u64, Option<Anchor>);

impl KeyMap {
    /// Nothing read of the keys in `parts`, and of a backfill run's where there is one.
    pub(super) fn new(parts: &[KeyPart], has_late: bool) -> Self {
        Self {
            parts: parts.iter().map(|at| Part { at: *at, state: State::Unread }).collect(),
            unread: (0..parts.len()).collect(),
            stop: None,
            anchors: Vec::new(),
            late: if has_late { Late::Unread } else { Late::Read(Vec::new()) },
        }
    }

    pub(super) fn last(&self) -> Option<Anchor> {
        self.anchors.last().map(|(a, _)| *a)
    }

    pub(super) fn parts_len(&self) -> usize {
        self.parts.len()
    }

    /// Part `i` where it is not read.
    pub(super) fn unread(&self, i: usize) -> Option<KeyPart> {
        self.parts.get(i).filter(|p| p.state == State::Unread).map(|p| p.at)
    }

    /// The anchor of ordinal `ordinal` and the one before it.
    pub(super) fn group(&self, ordinal: u64) -> Option<(Option<Anchor>, Anchor)> {
        let n = self.anchors.partition_point(|(a, _)| a.ordinal < ordinal);
        let (upper, _) = self.anchors.get(n).filter(|(a, _)| a.ordinal == ordinal)?;
        Some((self.before(n).map(|(a, _)| a), *upper))
    }

    fn before(&self, n: usize) -> Option<(Anchor, usize)> {
        n.checked_sub(1).and_then(|i| self.anchors.get(i)).copied()
    }

    /// The anchors about anchor place `n`, once the parts between them are read; else the part to read next: the last
    /// that starts at or before the tick `aim` gives from them, or the first.
    fn about(&self, n: usize, aim: impl FnOnce(Option<Anchor>, Anchor, (usize, usize)) -> i64) -> Result<About, Need> {
        let lower = self.before(n);
        let Some(&(upper, until)) = self.anchors.get(n) else {
            return Ok((lower.map(|(a, _)| a), None));
        };
        let from = lower.map_or(0, |(_, part)| part + 1);
        let lower = lower.map(|(a, _)| a);
        if from < until && self.unread.range(from..until).next().is_some() {
            let tick = aim(lower, upper, (from, until));
            let past = self.parts.partition_point(|p| p.at.first_tick <= tick).clamp(from, until);
            let next = self.unread.range(from..past).next_back().or_else(|| self.unread.range(from..until).next());
            return Err(Need::Part(*next.expect("a part between them is not read")));
        }
        Ok((lower, Some(upper)))
    }

    /// The last anchor at or before tick `t` and the first after it.
    pub(super) fn about_tick(&self, t: i64) -> Result<About, Need> {
        self.about(self.anchors.partition_point(|(a, _)| a.at <= t), |_, _, _| t)
    }

    /// The last anchor at or before frame `ordinal` and the first after it. `step` counts the parts read for it so far.
    pub(super) fn about_ordinal(&self, ordinal: u64, step: u32) -> Result<About, Need> {
        self.about(self.anchors.partition_point(|(a, _)| a.ordinal <= ordinal), |lower, upper, (from, until)| {
            let first_tick = |i: usize| self.parts.get(i).map_or(upper.at, |p| p.at.first_tick);
            if step >= STEPS_BY_MEAN_MAX {
                return first_tick(from.midpoint(until));
            }
            let (o0, t0) = lower.map_or_else(|| (0, first_tick(from)), |l| (l.ordinal, l.at));
            let (frames, ticks) = (i128::from(upper.ordinal - o0), i128::from(upper.at) - i128::from(t0));
            let into = i128::from(ordinal - o0) * ticks / frames.max(1);
            i64::try_from(i128::from(t0) + into).unwrap_or(upper.at)
        })
    }

    /// Take the anchors read of part `i`, `damaged` where one of its chunks did not read; false where they disagree with
    /// one another or with those about them, and the part failed. Which of two parts that disagree is wrong is not
    /// known, so the other fails with it; the last anchor stays, which the tail's packets were placed from. A part read
    /// already stays as it is.
    pub(super) fn put(&mut self, i: usize, anchors: &[Anchor], damaged: bool) -> bool {
        if self.unread(i).is_none() {
            return true;
        }
        let n = self.anchors.partition_point(|(_, part)| *part < i);
        let (before, after) = (self.before(n), self.anchors.get(n).copied());
        if ascend(before.iter().map(|(a, _)| a).chain(anchors).chain(after.iter().map(|(a, _)| a))) {
            self.anchors.splice(n..n, anchors.iter().map(|a| (*a, i)));
            self.set(i, if damaged { State::Damaged } else { State::Read });
            return true;
        }
        self.fail(i);
        if ascend(anchors.iter()) {
            let last = self.anchors.last().map(|(_, part)| *part);
            let first_agrees = before.is_none_or(|(b, _)| ascend([&b].into_iter().chain(anchors.first())));
            let last_agrees = after.is_none_or(|(a, _)| ascend(anchors.last().into_iter().chain([&a])));
            let wrong = [before.filter(|_| !first_agrees), after.filter(|_| !last_agrees)];
            for (_, part) in wrong.into_iter().flatten().filter(|(_, part)| Some(*part) != last) {
                self.anchors.retain(|(_, p)| *p != part);
                self.fail(part);
            }
        }
        false
    }

    /// Part `i` can't be read.
    pub(super) fn fail(&mut self, i: usize) {
        self.set(i, State::Failed);
    }

    fn set(&mut self, i: usize, state: State) {
        let Some(part) = self.parts.get_mut(i) else { return };
        part.state = state;
        self.unread.remove(&i);
        if state != State::Read {
            self.stop = Some(self.stop.map_or(i, |s| s.min(i)));
        }
    }

    /// Items of `part` came after all the others and were read; their anchors are added as the tail takes them.
    pub(super) fn grew(&mut self, part: KeyPart, damaged: bool) {
        self.parts.push(Part { at: part, state: State::Read });
        if damaged {
            self.set(self.parts.len() - 1, State::Damaged);
        }
    }

    /// Add `anchor`, after the last one: the tail placed it.
    pub(super) fn push(&mut self, anchor: Anchor) {
        self.anchors.push((anchor, self.parts.len().saturating_sub(1)));
    }

    /// Whether the late keys were read, or there are none.
    pub(super) fn has_late(&self) -> bool {
        matches!(self.late, Late::Read(_))
    }

    /// The late keys' anchors, in order; false where they disagree with one another, and the late keys failed.
    pub(super) fn put_late(&mut self, anchors: Vec<Anchor>) -> bool {
        let agree = ascend(anchors.iter());
        self.late = if agree { Late::Read(anchors) } else { Late::Failed };
        agree
    }

    /// The late keys can't be read.
    pub(super) fn fail_late(&mut self) {
        self.late = Late::Failed;
    }

    /// What to read next to number the keys: None once they are, or never will be.
    pub(super) fn rest(&self) -> Option<Rest> {
        match self.late {
            Late::Unread => return Some(Rest::Late),
            Late::Failed => return None,
            Late::Read(_) => {}
        }
        let next = *self.unread.first()?;
        self.stop.is_none_or(|s| next < s).then_some(Rest::Part(next))
    }

    /// Whether the keys not numbered never will be: a read of them failed.
    pub(super) fn numbers_failed(&self) -> bool {
        let part_failed = || self.stop.and_then(|s| self.parts.get(s)).is_some_and(|p| p.state == State::Failed);
        self.late == Late::Failed || (self.rest().is_none() && part_failed())
    }

    fn front(&self) -> Front {
        let first_tick = |i: usize| self.parts.get(i).map(|p| p.at.first_tick);
        let unread = self.unread.first().copied().filter(|u| self.stop.is_none_or(|s| *u < s));
        let (parts, until) = match (unread, self.stop) {
            (Some(u), _) => (u, first_tick(u)),
            (None, Some(s)) if self.parts.get(s).is_some_and(|p| p.state == State::Failed) => (s, first_tick(s)),
            (None, Some(s)) => (s + 1, None),
            (None, None) => (self.parts.len(), None),
        };
        Front {
            visible: self.anchors.partition_point(|(_, part)| *part < parts),
            until,
        }
    }

    fn late(&self) -> Result<&[Anchor], Need> {
        match &self.late {
            Late::Read(late) => Ok(late),
            Late::Unread | Late::Failed => Err(Need::Keys),
        }
    }

    /// 1 where frame 0 is an anchor's of the first `visible` or of `late`, else 0: key 0 is frame 0 either way.
    fn zeroth(&self, visible: usize, late: &[Anchor]) -> u64 {
        let first = self.anchors.get(..visible).and_then(|v| v.first()).map(|(a, _)| a);
        u64::from(first.into_iter().chain(late.first()).any(|a| a.ordinal == 0))
    }

    /// The last key at or before tick `t`.
    pub(super) fn key_at(&self, t: i64) -> Result<Numbered, Need> {
        let late = self.late()?;
        let front = self.front();
        if front.until.is_some_and(|until| until <= t) {
            return Err(Need::Keys);
        }
        let n = self.anchors.partition_point(|(a, _)| a.at <= t).min(front.visible);
        let l = late.partition_point(|a| a.at <= t);
        let last_late = l.checked_sub(1).and_then(|i| late.get(i)).copied();
        let last = [self.before(n).map(|(a, _)| a), last_late].into_iter().flatten().max_by_key(|a| a.at);
        let past = (n + l) as u64;
        Ok(match last.filter(|a| a.ordinal > 0) {
            Some(a) => (past - self.zeroth(front.visible, late), Some(a)),
            None => (0, None),
        })
    }

    /// Key `index`, past key 0; None past the keys.
    pub(super) fn key(&self, index: u64) -> Result<Option<Anchor>, Need> {
        let late = self.late()?;
        let front = self.front();
        if front.until.is_some() && front.visible == 0 {
            return Err(Need::Keys);
        }
        let place = index - 1 + self.zeroth(front.visible, late);
        let place = usize::try_from(place).unwrap_or(usize::MAX);
        let mut found = None;
        let mut passed = 0;
        // the late keys before it, few if any, each beside the run's keys before that one
        for a in late {
            let rank = passed + self.anchors.partition_point(|(r, _)| r.at < a.at).min(front.visible);
            if rank >= place {
                found = (rank == place).then_some(*a);
                break;
            }
            passed += 1;
        }
        let found = found.or_else(|| {
            let n = place.checked_sub(passed)?;
            self.anchors.get(n).filter(|_| n < front.visible).map(|(a, _)| *a)
        });
        match (found, front.until) {
            (Some(a), Some(until)) if a.at >= until => Err(Need::Keys),
            (None, Some(_)) => Err(Need::Keys),
            (found, _) => Ok(found),
        }
    }

    /// Keys past key 0.
    pub(super) fn keys_after_first(&self) -> Result<u64, Need> {
        let late = self.late()?;
        let front = self.front();
        if front.until.is_some() {
            return Err(Need::Keys);
        }
        Ok((front.visible + late.len()) as u64 - self.zeroth(front.visible, late))
    }

    /// Whether the late keys and the run's agree in their order, once all are numbered.
    pub(super) fn late_agree(&self) -> bool {
        let (Ok(late), Front { visible, until: None }) = (self.late(), self.front()) else {
            return true;
        };
        if late.is_empty() {
            return true;
        }
        let run = self.anchors.iter().take(visible).map(|(a, _)| a);
        let mut all: Vec<Anchor> = run.chain(late).copied().collect();
        all.sort_unstable_by_key(|a| a.ordinal);
        ascend(all.iter())
    }
}

/// What numbers the keys further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rest {
    /// The late keys.
    Late,
    /// A part of the run's.
    Part(usize),
}

/// Whether each of `anchors` comes after the one before it: its item, its tick and its ordinal.
fn ascend<'a>(anchors: impl Iterator<Item = &'a Anchor>) -> bool {
    let mut before: Option<&Anchor> = None;
    for a in anchors {
        if before.is_some_and(|b| a.item <= b.item || a.at <= b.at || a.ordinal <= b.ordinal) {
            return false;
        }
        before = Some(a);
    }
    true
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use super::*;

    /// `parts` parts of one anchor each, ten ticks apart, and the anchors.
    fn map(parts: usize) -> (KeyMap, Vec<Anchor>) {
        let at = |i: usize| i64::try_from(i).expect("small") * 10;
        let listed: Vec<KeyPart> = (0..parts)
            .map(|i| KeyPart {
                first_item: i as u64,
                end_item: i as u64 + 1,
                first_tick: at(i),
                last_tick: at(i),
            })
            .collect();
        // the first half a hundred times as dense as the second: a mean rate misses
        let mut ordinal = 0;
        let anchors = (0..parts)
            .map(|i| {
                let a = Anchor { item: i as u64, at: at(i), ordinal };
                ordinal += if i < parts / 2 { 100 } else { 1 };
                a
            })
            .collect();
        (KeyMap::new(&listed, false), anchors)
    }

    fn read(m: &mut KeyMap, all: &[Anchor], part: usize) {
        assert!(m.put(part, all.get(part..=part).expect("a part"), false), "part {part} agrees");
    }

    #[test]
    fn a_frame_is_found_in_few_parts_whatever_the_rate() {
        let (_, all) = map(4_096);
        for ordinal in [0, 1, 777, 100_000, 204_799, 204_801, 206_000] {
            let (mut m, _) = map(4_096);
            read(&mut m, &all, all.len() - 1);
            let mut steps = 0;
            let (lower, upper) = loop {
                match m.about_ordinal(ordinal, steps) {
                    Ok(about) => break about,
                    Err(Need::Part(i)) => read(&mut m, &all, i),
                    Err(need) => panic!("{need:?}"),
                }
                steps += 1;
            };
            assert!(steps <= 24, "{steps} parts read for frame {ordinal}");
            let n = all.partition_point(|a| a.ordinal <= ordinal);
            assert_eq!((lower, upper), (all.get(n - 1).copied(), all.get(n).copied()), "frame {ordinal}");
        }
    }

    #[test]
    fn a_key_is_numbered_once_every_key_before_it_is_read() {
        let (mut m, all) = map(8);
        read(&mut m, &all, 7);
        read(&mut m, &all, 1);
        assert_eq!((m.key(1), m.key_at(15), m.keys_after_first()), (Err(Need::Keys), Err(Need::Keys), Err(Need::Keys)));
        read(&mut m, &all, 0);
        assert_eq!(m.key(1), Ok(Some(all[1])));
        assert_eq!(m.key_at(15), Ok((1, Some(all[1]))));
        assert_eq!((m.key(2), m.key_at(20)), (Err(Need::Keys), Err(Need::Keys)));
        for i in 2..7 {
            read(&mut m, &all, i);
        }
        assert_eq!((m.keys_after_first(), m.key(7), m.key(8)), (Ok(7), Ok(Some(all[7])), Ok(None)));
        assert_eq!(m.rest(), None);
    }

    #[test]
    fn late_keys_are_numbered_among_the_others() {
        let (mut m, all) = map(8);
        let late: Vec<Anchor> = [2, 3, 6].iter().map(|i| all[*i]).collect();
        m.late = Late::Unread;
        for i in 0..8 {
            let own = if late.contains(&all[i]) { &[][..] } else { &all[i..=i] };
            assert!(m.put(i, own, false));
        }
        assert_eq!((m.key(1), m.rest()), (Err(Need::Keys), Some(Rest::Late)));
        assert!(m.put_late(late) && m.late_agree());
        for (i, a) in all.iter().enumerate().skip(1) {
            assert_eq!(m.key(i as u64), Ok(Some(*a)), "key {i}");
            assert_eq!(m.key_at(a.at + 5), Ok((i as u64, Some(*a))), "after key {i}");
        }
        assert_eq!((m.keys_after_first(), m.key(8)), (Ok(7), Ok(None)));
    }

    #[test]
    fn a_damaged_part_ends_the_numbers_and_a_failed_one_leaves_them_unknown() {
        for failed in [false, true] {
            let (mut m, all) = map(6);
            for i in [5, 4, 2, 1, 0] {
                read(&mut m, &all, i);
            }
            if failed {
                m.fail(3);
            } else {
                assert!(m.put(3, &[], true));
            }
            assert_eq!(m.key(2), Ok(Some(all[2])));
            let past = if failed { Err(Need::Keys) } else { Ok(None) };
            assert_eq!((m.key(3), m.numbers_failed()), (past, failed));
            assert_eq!(m.keys_after_first(), if failed { Err(Need::Keys) } else { Ok(2) });
            assert_eq!(m.about_tick(35), Ok((Some(all[2]), Some(all[4]))), "frames go on past it");
        }
    }

    #[test]
    fn keys_that_disagree_fail_their_part() {
        let (mut m, all) = map(4);
        read(&mut m, &all, 3);
        let wrong = Anchor { ordinal: all[3].ordinal, ..all[1] };
        assert!(!m.put(1, &[wrong], false));
        assert!(m.unread(1).is_none(), "not read again");
        assert_eq!(m.last(), Some(all[3]), "the last anchor stays");

        // the wrong one read first: the right one after it fails with it, and frames are found from those about both
        let (mut m, all) = map(6);
        for i in [5, 0, 3] {
            read(&mut m, &all, i);
        }
        assert!(m.put(1, &[Anchor { ordinal: all[2].ordinal, ..all[1] }], false), "nothing contradicts it yet");
        assert!(!m.put(2, &all[2..=2], false));
        assert_eq!(m.about_tick(all[1].at), Ok((Some(all[0]), Some(all[3]))));
    }
}
