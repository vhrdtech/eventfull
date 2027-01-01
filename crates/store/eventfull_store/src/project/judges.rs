//! The judges of a track with a keep rule (CORE-277): the marks that the project's pieces look at before one goes, without the
//! project's locks or entries.
//!
//! A judge is a reader the host names, which says what to keep. Its mark is a tick before which it names nothing any more. A
//! piece past the window goes once every judge's mark is at its end or later; until then it waits, up to
//! [KeepRule::wait_max](eventfull_core::KeepRule::wait_max).
//!
//! A judge that went without a word holds what it held: a fault must not let data go. One that begins again under its name
//! takes its place, with the mark it had. Only one that finished holds nothing, and one that the host lets go.
//!
//! A mark counts once what the judge made up to there is in files, and may be written down once that is synced
//! ([super::judge_marks]).

use std::collections::BTreeMap;

use eventfull_core::{JUDGES_MAX, KEEP_NAME_BYTES_MAX, MarkOfJudgeOwned, RunId, TrackId};
use eventfull_time::Tick;

use super::judge_marks::{Made, mark_of};

/// The judges of one track.
#[derive(Debug, Clone, Default)]
pub(crate) struct Judges {
    /// At most [JUDGES_MAX], each name once
    all: Vec<JudgeMark>,
    /// How many handles there were, to number the next
    handles: u64,
    /// Marks that wait for what their judge made, oldest first of each judge
    pending: Vec<Pending>,
    /// What judges made that is in files and not synced yet
    unsynced: BTreeMap<(RunId, TrackId), Made>,
}

/// A mark that counts once `made` is in files.
#[derive(Debug, Clone)]
struct Pending {
    handle: u64,
    /// The last tick there is once the judge finished
    tick: Tick,
    made: Vec<Made>,
}

/// Marks of one judge that wait for its output; past it the newest two are taken together.
const PENDING_MAX: usize = 64;

/// The mark of a judge that finished: past every tick.
const FINISHED: Tick = Tick(i64::MAX);

/// How far a judge is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeMark {
    pub name: String,
    /// It names nothing before this tick of the track's clock any more; none until it first says so.
    pub mark: Option<Tick>,
    /// Its handle went without saying that it finished: it holds data until one of its name begins again and passes it.
    pub is_lost: bool,
    /// The handle that speaks for it
    handle: u64,
    /// Up to where what it made is in files: this far its mark counts
    settled: Option<Tick>,
    /// Up to where that is synced too: this far its mark is written down
    synced: Option<Tick>,
}

/// Why a track takes no judge ([Refused::NoJudge](crate::Refused::NoJudge)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoJudge {
    /// A judge of this name is at work: it finishes or its handle goes before another takes its place.
    NameTaken,
    /// The track has as many as it may.
    TooMany { max: usize },
    /// The name is empty or longer than it may be.
    BadName { bytes_max: usize },
    /// It writes as many tracks as one may.
    TooManyOutputs { max: usize },
}

impl core::fmt::Display for NoJudge {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NameTaken => f.write_str("a judge of this name is at work"),
            Self::TooMany { max } => write!(f, "it has {max} judges already"),
            Self::TooManyOutputs { max } => write!(f, "the judge writes {max} tracks already"),
            Self::BadName { bytes_max } => write!(f, "the judge's name is empty or longer than {bytes_max} bytes"),
        }
    }
}

impl Judges {
    /// A judge `name` begins, or takes the place of one that went without a word: the number of its handle, and the mark it has.
    pub(super) fn join(&mut self, name: &str) -> Result<(u64, Option<Tick>), NoJudge> {
        if name.is_empty() || name.len() > KEEP_NAME_BYTES_MAX {
            return Err(NoJudge::BadName { bytes_max: KEEP_NAME_BYTES_MAX });
        }
        let handle = self.handles + 1;
        let mark = if let Some(j) = self.all.iter_mut().find(|j| j.name == name) {
            if !j.is_lost {
                return Err(NoJudge::NameTaken);
            }
            // what the lost one made in a run that went with it may be lost too: it is made again
            let (lost, went) = (j.handle, |p: &Pending| p.tick == FINISHED || !p.made.iter().all(Made::is_written));
            if self.pending.iter().any(|p| p.handle == lost && went(p)) {
                self.pending.retain(|p| p.handle != lost);
                j.mark = j.settled;
            }
            self.pending.iter_mut().filter(|p| p.handle == lost).for_each(|p| p.handle = handle);
            j.is_lost = false;
            j.handle = handle;
            j.mark
        } else {
            if self.all.len() >= JUDGES_MAX {
                return Err(NoJudge::TooMany { max: JUDGES_MAX });
            }
            self.all.push(JudgeMark {
                name: name.to_owned(),
                mark: None,
                is_lost: false,
                handle,
                settled: None,
                synced: None,
            });
            None
        };
        self.handles = handle;
        Ok((handle, mark))
    }

    /// Take up the judges `written` down before the project was opened, unless there are some: each counts as one that went
    /// without a word.
    pub(super) fn take_up(&mut self, written: &[MarkOfJudgeOwned]) {
        if !self.all.is_empty() {
            return;
        }
        for j in written {
            self.handles += 1;
            let (handle, mark) = (self.handles, j.mark);
            let name = j.name.clone();
            self.all.push(JudgeMark { name, mark, is_lost: true, handle, settled: mark, synced: mark });
        }
    }

    /// The judge of `handle` names nothing before `tick` any more; its mark never goes back, and counts once `made` is in files.
    /// What it is now.
    pub(super) fn pass(&mut self, handle: u64, tick: Tick, made: Vec<Made>) -> Option<Tick> {
        let j = self.all.iter_mut().find(|j| j.handle == handle)?;
        let before = j.mark;
        j.mark = j.mark.max(Some(tick));
        let mark = j.mark;
        if mark != before {
            self.wait(handle, tick, made);
        }
        mark
    }

    /// The mark `tick` of the judge of `handle` counts once `made` is in files.
    fn wait(&mut self, handle: u64, tick: Tick, made: Vec<Made>) {
        let mut of_it = self.pending.iter_mut().filter(|p| p.handle == handle).rev();
        match of_it.next() {
            None if made.is_empty() => self.settle(handle, tick),
            // a later mark with all that was made before it
            Some(last) if of_it.count() + 1 >= PENDING_MAX => {
                let now: BTreeMap<_, _> = made.iter().map(|m| (m.track(), m)).collect();
                last.made.retain(|m| now.get(&m.track()).is_none_or(|later| !m.is_in(later)));
                last.made.extend(made);
                last.tick = tick;
            }
            _ => self.pending.push(Pending { handle, tick, made }),
        }
    }

    /// Each mark that waits for what its judge made, oldest first.
    pub(super) fn waiting(&self) -> Vec<(u64, Tick, Vec<Made>)> {
        self.pending.iter().map(|p| (p.handle, p.tick, p.made.clone())).collect()
    }

    /// What the judge of `handle` made before its mark was `tick` is in files: the mark counts.
    pub(super) fn settle(&mut self, handle: u64, tick: Tick) {
        let Some(j) = self.all.iter_mut().find(|j| j.handle == handle) else {
            return;
        };
        j.settled = j.settled.max(Some(tick));
        for p in self.pending.extract_if(.., |p| p.handle == handle && p.tick <= tick) {
            for m in p.made {
                self.unsynced.insert(m.track(), m);
            }
        }
    }

    /// The judges whose marks as they count now are not synced, with those marks, and what is to be synced for them.
    pub(super) fn take_unsynced(&mut self) -> (Vec<(u64, Tick)>, Vec<Made>) {
        let marks = self
            .all
            .iter()
            .filter(|j| j.synced < j.settled)
            .filter_map(|j| Some((j.handle, j.settled?)))
            .collect();
        (marks, self.unsynced.values().cloned().collect())
    }

    /// What [Self::take_unsynced] gave is synced: the marks may be written down. A judge that finished goes.
    pub(super) fn synced(&mut self, marks: &[(u64, Tick)]) {
        for (handle, tick) in marks {
            if let Some(j) = self.all.iter_mut().find(|j| j.handle == *handle) {
                j.synced = j.synced.max(Some(*tick));
            }
        }
        self.all.retain(|j| j.synced != Some(FINISHED));
        if self.all.iter().all(|j| j.synced == j.settled) {
            self.unsynced.clear();
        }
    }

    /// Them as they may be written down.
    pub(super) fn to_write(&self) -> Vec<MarkOfJudgeOwned> {
        self.all.iter().map(|j| mark_of(&j.name, j.synced)).collect()
    }

    /// They with each mark only as far as it is synced: what lets a piece go whose bytes are files.
    pub(super) fn as_synced(&self) -> Self {
        let mut synced = self.clone();
        synced.all.iter_mut().for_each(|j| j.settled = j.synced);
        synced
    }

    /// The judge `name` holds nothing any more, whether it is one that went without a word; refused for one at work.
    pub(super) fn let_go(&mut self, name: &str) -> Result<bool, NoJudge> {
        let Some(j) = self.all.iter().find(|j| j.name == name) else {
            return Ok(false);
        };
        if !j.is_lost {
            return Err(NoJudge::NameTaken);
        }
        let handle = j.handle;
        self.remove(handle);
        Ok(true)
    }

    /// The judge of `handle` went without a word.
    pub(super) fn lose(&mut self, handle: u64) {
        if let Some(j) = self.all.iter_mut().find(|j| j.handle == handle) {
            j.is_lost = true;
        }
    }

    /// The judge of `handle` finished: it holds nothing once `made` is in files, and its name is free.
    pub(super) fn finish(&mut self, handle: u64, made: Vec<Made>) {
        if made.is_empty() && self.pending.iter().all(|p| p.handle != handle) {
            self.remove(handle);
        } else {
            self.lose(handle);
            self.wait(handle, FINISHED, made);
        }
    }

    /// The judge of `handle` made `made` and makes other tracks from now on: no later mark counts before that is in files.
    pub(super) fn make_anew(&mut self, handle: u64, made: Vec<Made>) {
        let mark = self.all.iter().find(|j| j.handle == handle).map(|j| j.mark);
        if let Some(mark) = mark
            && !made.is_empty()
        {
            self.wait(handle, mark.unwrap_or(Tick(i64::MIN)), made);
        }
    }

    /// Whether a mark waits for what run `run` was handed.
    pub(super) fn wait_for(&self, run: RunId) -> bool {
        self.pending.iter().flat_map(|p| &p.made).any(|m| m.is_of_run(run))
    }

    fn remove(&mut self, handle: u64) {
        self.all.retain(|j| j.handle != handle);
        self.pending.retain(|p| p.handle != handle);
    }

    /// Whether every one of them is past all before `end`.
    pub(super) fn have_passed(&self, end: Tick) -> bool {
        self.all.iter().all(|j| j.settled.is_some_and(|m| m >= end))
    }

    /// The names of those that are not past all before `end`.
    pub(super) fn behind(&self, end: Tick) -> Vec<String> {
        let behind = self.all.iter().filter(|j| j.settled.is_none_or(|m| m < end));
        behind.map(|j| j.name.clone()).collect()
    }

    /// Each of them, the furthest behind first.
    pub(super) fn marks(&self) -> Vec<JudgeMark> {
        let mut all = self.all.clone();
        all.sort_by_key(|j| j.mark);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_judge_holds_until_its_successor_passes() {
        let mut j = Judges::default();
        let (first, mark) = j.join("a").expect("a place");
        assert_eq!(mark, None);
        assert!(!j.have_passed(Tick(-5)), "it said nothing yet");
        assert_eq!(j.pass(first, Tick(10), Vec::new()), Some(Tick(10)));
        assert_eq!(j.pass(first, Tick(4), Vec::new()), Some(Tick(10)), "a mark never goes back");
        assert!(j.have_passed(Tick(10)) && !j.have_passed(Tick(11)));
        assert_eq!(j.join("a"), Err(NoJudge::NameTaken));
        j.lose(first);
        assert_eq!(j.behind(Tick(11)), ["a"]);
        let (second, mark) = j.join("a").expect("its place");
        assert_eq!(mark, Some(Tick(10)));
        assert_eq!(j.pass(first, Tick(90), Vec::new()), None, "the lost handle speaks for nobody");
        j.finish(first, Vec::new());
        assert!(!j.have_passed(Tick(11)));
        j.finish(second, Vec::new());
        assert!(j.have_passed(Tick(i64::MAX)) && j.marks().is_empty());
    }

    #[test]
    fn names_and_places_are_bounded() {
        let mut j = Judges::default();
        assert!(matches!(j.join(""), Err(NoJudge::BadName { .. })));
        assert!(matches!(j.join(&"n".repeat(KEEP_NAME_BYTES_MAX + 1)), Err(NoJudge::BadName { .. })));
        for n in 0..JUDGES_MAX {
            j.join(&format!("judge {n}")).expect("a place");
        }
        assert_eq!(j.join("one more"), Err(NoJudge::TooMany { max: JUDGES_MAX }));
    }

    /// Judges written down hold as lost ones do, until one of the name begins or the host lets them go.
    #[test]
    fn judges_written_down_hold_until_they_begin_or_are_let_go() {
        let mut j = Judges::default();
        j.take_up(&[mark_of("a", Some(Tick(10))), mark_of("b", None)]);
        assert_eq!(j.behind(Tick(11)), ["a", "b"]);
        assert_eq!(j.behind(Tick(10)), ["b"]);
        let (_, mark) = j.join("a").expect("its place");
        assert_eq!(mark, Some(Tick(10)));
        assert_eq!(j.let_go("a"), Err(NoJudge::NameTaken));
        assert_eq!(j.let_go("b"), Ok(true));
        assert_eq!(j.let_go("b"), Ok(false));
        assert_eq!(j.to_write(), [mark_of("a", Some(Tick(10)))]);
        j.take_up(&[mark_of("c", None)]);
        assert_eq!(j.to_write().len(), 1, "those at work stay");
    }
}
