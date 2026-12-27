//! A call that rewrites a project from its state, refused because the state can't be trusted.

use std::path::PathBuf;

use crate::check::{Differs, Lacks, LostItems, LostWhy, Undecided};

/// Calls a refusal's text names; the rest are counted.
const NAMED_MAX: usize = 5;

/// What a call that rewrites a project from its state does when nothing shows the state to lack calls, but not all can
/// be known ([Verdict::Undecidable](crate::check::Verdict::Undecidable)): the first pieces are gone, say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnsureState {
    /// It goes on, and its result says why the state is not known to be whole
    #[default]
    GoOn,
    /// It is refused ([StateRefused])
    Refuse,
}

/// What a [compact](crate::Store::compact) does when a run it would remove logged items that no read shows
/// ([Check::lost_items](crate::check::Check::lost_items)): their records are the only copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LostItemsRule {
    /// It is refused ([StateRefused])
    #[default]
    Refuse,
    /// It removes them with the run
    Drop,
}

/// Why a call that rewrites a project from its state is refused (CORE-210).
///
/// The state lacks calls the project still holds, or, where the caller asked for it ([UnsureState::Refuse]), can't be
/// told whole. Nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StateRefused {
    /// The call refused, as `a compact`
    pub what: &'static str,
    pub path: PathBuf,
    /// The calls the state lacks, by the track they are on
    pub lacks: Vec<Lacks>,
    /// The objects of the state that are not what the calls make them
    pub differs: Vec<Differs>,
    /// Why not all can be known
    pub undecided: Vec<Undecided>,
    /// The logged items no read shows of the runs to remove, unless [LostItemsRule::Drop] lets them go
    pub lost_items: Vec<LostItems>,
}

impl StateRefused {
    /// How many calls the state lacks.
    pub fn calls_lacking(&self) -> u64 {
        self.lacks.iter().map(Lacks::calls).sum()
    }
}

impl core::fmt::Display for StateRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self { what, path, .. } = self;
        write!(f, "{what} of {} was refused, and nothing was changed: ", path.display())?;
        let calls = self.calls_lacking();
        if calls == 0 && self.differs.is_empty() && !self.lost_items.is_empty() {
            return lost(f, &self.lost_items);
        }
        if calls == 0 && self.differs.is_empty() {
            f.write_str("it can't be told whether its state holds every call ever made")?;
            for (i, why) in self.undecided.iter().enumerate() {
                write!(f, "{} {why}", if i == 0 { ":" } else { ";" })?;
            }
            return Ok(());
        }
        if calls == 0 {
            let n = self.differs.len();
            return write!(f, "its state is not what the calls in it make, in {n} object{}", plural(n as u64));
        }
        write!(
            f,
            "its state lacks {calls} call{} the project still holds, and data could be lost for good",
            plural(calls)
        )?;
        let known = self.lacks.iter().all(Lacks::known);
        f.write_str(if known { ". Lacking: " } else { ". Lacking are some of: " })?;
        let among = self.lacks.iter().flat_map(|l| &l.among);
        for (i, c) in among.clone().take(NAMED_MAX).enumerate() {
            write!(f, "{}{} (call {}", if i == 0 { "" } else { ", " }, c.call, c.entry + 1)?;
            if let Some(run) = &c.run {
                write!(f, ", run {}", crate::layout::run_name(run))?;
            }
            f.write_str(")")?;
        }
        match among.count().saturating_sub(NAMED_MAX) {
            0 => Ok(()),
            more => write!(f, " and {more} more"),
        }
    }
}

impl std::error::Error for StateRefused {}

/// The lost items of runs to remove, and how they are let go.
fn lost(f: &mut core::fmt::Formatter<'_>, lost: &[LostItems]) -> core::fmt::Result {
    f.write_str("deleted runs hold logged items that no read shows, and their only copy would go: ")?;
    for (i, l) in lost.iter().take(NAMED_MAX).enumerate() {
        write!(f, "{}{l}", if i == 0 { "" } else { "; " })?;
    }
    match lost.len().saturating_sub(NAMED_MAX) {
        0 => {}
        more => write!(f, "; and {more} more, which a check lists")?,
    }
    f.write_str(". StoreOptions::lost_items set to LostItemsRule::Drop lets them go with the run")
}

impl core::fmt::Display for LostItems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (run, track) = (crate::layout::run_name(&self.run), self.track.0);
        write!(f, "run {run}, track {track:016x}: {} item{}", self.items, plural(self.items))?;
        write!(f, ", ticks {} to {}", self.first.0, self.last.0)?;
        match &self.why {
            LostWhy::TooMany => f.write_str(", more than a reader keeps of a log"),
            LostWhy::NumbersReused { numbers, twice } => {
                let last = numbers.end.saturating_sub(1).max(numbers.start);
                write!(f, ", other items have their numbers, {} to {last}", numbers.start)?;
                match twice {
                    0 => Ok(()),
                    n => write!(f, ", {n} of them held twice"),
                }
            }
        }
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl core::fmt::Display for Undecided {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::FirstPiecesGone => f.write_str("the first pieces are gone (trimmed or pruned), and their calls with them"),
            Self::SlotsLost { slots } => write!(
                f,
                "{slots} object{} of the state can't be read, and the calls that made them are gone",
                plural(*slots)
            ),
            Self::Damage { places, first } => {
                write!(
                    f,
                    "calls may have been in {places} damaged place{} that can't be read, the first: {first}",
                    plural(*places)
                )
            }
            Self::Unread { entries } => write!(f, "{entries} call{} written by a newer eventfull", plural(*entries)),
            Self::EntriesGone { entries } => write!(f, "{entries} call{} counted by a later one, and not in the file", plural(*entries)),
            Self::OtherProjects { projects } => {
                f.write_str("it takes from other projects that were not found or are damaged: ")?;
                for (i, p) in projects.iter().enumerate() {
                    f.write_str(if i == 0 { "" } else { ", " })?;
                    p.0.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
                }
                Ok(())
            }
            Self::Conflicts { objects } => write!(
                f,
                "{objects} object{} on calls whose meaning can't be told",
                if *objects == 1 { " hangs" } else { "s hang" }
            ),
            Self::Refused { why } => write!(f, "this eventfull does not open it: {why}"),
        }
    }
}
