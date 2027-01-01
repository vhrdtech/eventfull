//! The judges of a track with a keep rule (CORE-277): the marks that the project's pieces look at before one goes, without the
//! project's locks or entries.
//!
//! A judge is a reader the host names, which says what to keep. Its mark is a tick before which it names nothing any more. A
//! piece past the window goes once every judge's mark is at its end or later; until then it waits, up to
//! [KeepRule::wait_max](eventfull_core::KeepRule::wait_max).
//!
//! A judge that went without a word holds what it held: a fault must not let data go. One that begins again under its name
//! takes its place, with the mark it had. Only one that finished holds nothing.

use eventfull_core::{JUDGES_MAX, KEEP_NAME_BYTES_MAX};
use eventfull_time::Tick;

/// The judges of one track.
#[derive(Debug, Clone, Default)]
pub(crate) struct Judges {
    /// At most [JUDGES_MAX], each name once
    all: Vec<JudgeMark>,
    /// How many handles there were, to number the next
    handles: u64,
}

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
}

impl core::fmt::Display for NoJudge {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NameTaken => f.write_str("a judge of this name is at work"),
            Self::TooMany { max } => write!(f, "it has {max} judges already"),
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
            j.is_lost = false;
            j.handle = handle;
            j.mark
        } else {
            if self.all.len() >= JUDGES_MAX {
                return Err(NoJudge::TooMany { max: JUDGES_MAX });
            }
            self.all.push(JudgeMark { name: name.to_owned(), mark: None, is_lost: false, handle });
            None
        };
        self.handles = handle;
        Ok((handle, mark))
    }

    /// The judge of `handle` names nothing before `tick` any more; its mark never goes back. What it is now.
    pub(super) fn pass(&mut self, handle: u64, tick: Tick) -> Option<Tick> {
        let j = self.all.iter_mut().find(|j| j.handle == handle)?;
        j.mark = j.mark.max(Some(tick));
        j.mark
    }

    /// The judge of `handle` went without a word.
    pub(super) fn lose(&mut self, handle: u64) {
        if let Some(j) = self.all.iter_mut().find(|j| j.handle == handle) {
            j.is_lost = true;
        }
    }

    /// The judge of `handle` finished.
    pub(super) fn finish(&mut self, handle: u64) {
        self.all.retain(|j| j.handle != handle);
    }

    /// Whether every one of them is past all before `end`.
    pub(super) fn have_passed(&self, end: Tick) -> bool {
        self.all.iter().all(|j| j.mark.is_some_and(|m| m >= end))
    }

    /// The names of those that are not past all before `end`.
    pub(super) fn behind(&self, end: Tick) -> Vec<String> {
        let behind = self.all.iter().filter(|j| j.mark.is_none_or(|m| m < end));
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
        assert_eq!(j.pass(first, Tick(10)), Some(Tick(10)));
        assert_eq!(j.pass(first, Tick(4)), Some(Tick(10)), "a mark never goes back");
        assert!(j.have_passed(Tick(10)) && !j.have_passed(Tick(11)));
        assert_eq!(j.join("a"), Err(NoJudge::NameTaken));
        j.lose(first);
        assert_eq!(j.behind(Tick(11)), ["a"]);
        let (second, mark) = j.join("a").expect("its place");
        assert_eq!(mark, Some(Tick(10)));
        assert_eq!(j.pass(first, Tick(90)), None, "the lost handle speaks for nobody");
        j.finish(first);
        assert!(!j.have_passed(Tick(11)));
        j.finish(second);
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
}
