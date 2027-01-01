//! A lane's status light (TL-243): the states of its track as the store and the host say them, most pressing first.
//!
//! The store says whether a track's run is recorded or computed while it is written ([StoreFacts::live] and
//! [StoreFacts::derived]), how far a derived run has come ([RunProgress]), which of its inputs changed since, and how ([StaleCause]),
//! and whether it is kept in RAM only. A host says what the store cannot: that its job failed and why, how far a job
//! that writes nothing yet has come ([LaneState::Computing] with [Progress::Steps]), or that a recording waits for a device
//! that is away ([LaneState::Waiting]). A host's state replaces the
//! store's of its kind ([LaneStatus::merge]); the light draws the first, its tooltip names each.

use core::num::NonZeroU64;

use eventfull_store::{RunProgress, Stale};

use crate::LateLeft;

/// How far a computation has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// A derived run's edge through the ticks it reads, as the store says it.
    Run(RunProgress),
    /// A host's count of its job's steps.
    Steps {
        /// The steps done.
        done: u64,
        /// The steps in all.
        of: NonZeroU64,
    },
}

impl Progress {
    /// The share done, from 0 to 1.
    pub fn fraction(&self) -> f64 {
        match self {
            Self::Run(p) => p.fraction(),
            Self::Steps { done, of } => (*done as f64 / of.get() as f64).min(1.0),
        }
    }

    /// The share done in whole percent, rounded down: 100 only once all is done.
    pub fn percent(&self) -> u8 {
        let f = self.fraction().clamp(0.0, 1.0);
        // a fraction in 0..=1 times 100, floored, fits
        (f * 100.0).floor() as u8
    }
}

/// A state of a track its lane's light shows (TL-243).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneState {
    /// The job that writes the track failed.
    Failed {
        /// Why, as the host says it.
        reason: String,
    },
    /// Late items of the track are not among those shown (TL-388).
    LateLeft(LateLeft),
    /// A derived run of the track is being written.
    Computing {
        /// How far it has come; none when not known.
        progress: Option<Progress>,
    },
    /// The device the track is recorded from is away; the recording goes on once it is back. A host's: the store knows
    /// no devices.
    Waiting {
        /// The device, as the host names it.
        device: String,
        /// Since when it is away, as the host says it: `14:03:12`.
        since: String,
    },
    /// A run of the track is being recorded.
    Live,
    /// What the track was computed from is no longer what it is now.
    Stale {
        /// Each input or setting that changed, and how.
        causes: Vec<StaleCause>,
    },
    /// The track's run is kept in RAM only and is lost on close unless saved (CORE-188).
    Unsaved,
    /// The track's derived run is finished and its inputs are current.
    Done,
}

/// The kind of a [LaneState], most pressing first: the order the light picks by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateKind {
    /// [LaneState::Failed].
    Failed,
    /// [LaneState::LateLeft].
    LateLeft,
    /// [LaneState::Computing].
    Computing,
    /// [LaneState::Waiting].
    Waiting,
    /// [LaneState::Live].
    Live,
    /// [LaneState::Stale].
    Stale,
    /// [LaneState::Unsaved].
    Unsaved,
    /// [LaneState::Done].
    Done,
}

impl StateKind {
    /// Every kind, most pressing first.
    pub const ALL: [Self; 8] = [
        Self::Failed,
        Self::LateLeft,
        Self::Computing,
        Self::Waiting,
        Self::Live,
        Self::Stale,
        Self::Unsaved,
        Self::Done,
    ];

    /// Its name, the first word of its tooltip line.
    pub fn word(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::LateLeft => "late items left out",
            Self::Computing => "computing",
            Self::Waiting => "waiting",
            Self::Live => "live",
            Self::Stale => "stale",
            Self::Unsaved => "unsaved",
            Self::Done => "done",
        }
    }
}

impl LaneState {
    /// Its kind.
    pub fn kind(&self) -> StateKind {
        match self {
            Self::Failed { .. } => StateKind::Failed,
            Self::LateLeft(_) => StateKind::LateLeft,
            Self::Computing { .. } => StateKind::Computing,
            Self::Waiting { .. } => StateKind::Waiting,
            Self::Live => StateKind::Live,
            Self::Stale { .. } => StateKind::Stale,
            Self::Unsaved => StateKind::Unsaved,
            Self::Done => StateKind::Done,
        }
    }

    /// The line that names it in the light's tooltip, its kind's word first.
    pub fn line(&self) -> String {
        let word = self.kind().word();
        match self {
            Self::Failed { reason } => format!("{word}: {reason}"),
            Self::LateLeft(left) => format!("{word}: {left}"),
            Self::Computing { progress: Some(p) } => format!("{word}: {} %", p.percent()),
            Self::Computing { progress: None } => format!("{word}: how far is not known"),
            Self::Waiting { device, since } => format!("{word}: for {device} since {since}"),
            Self::Live => format!("{word}: being recorded"),
            Self::Stale { causes } => format!("{word}: {}", stale_text(causes)),
            Self::Unsaved => format!("{word}: kept in RAM, lost on close"),
            Self::Done => format!("{word}: computed, its inputs current"),
        }
    }

    /// Its progress, for a computation that says one.
    pub fn progress(&self) -> Option<&Progress> {
        match self {
            Self::Computing { progress } => progress.as_ref(),
            _ => None,
        }
    }
}

/// An input or a setting of a computed track that changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCause {
    /// Its name.
    pub name: String,
    /// How it changed.
    pub why: StaleWhy,
}

/// How an input or a setting of a computed track changed since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleWhy {
    /// Newer data lies over some of what was read of the input.
    Replaced,
    /// The input is no longer shown.
    Removed,
    /// The input was written on after the computation ended.
    Grew,
    /// The input counts its time on another clock now.
    OtherClock,
    /// Whether the input changed is not known: the computation was stopped, or the input was opened again later.
    Unknown,
    /// A setting, not an input, has another value now. A host's: the store knows no settings.
    Setting,
}

impl From<&Stale> for StaleWhy {
    fn from(why: &Stale) -> Self {
        match why {
            Stale::Replaced(_) => Self::Replaced,
            Stale::NoPointer => Self::Removed,
            Stale::OtherClock { .. } => Self::OtherClock,
            Stale::Grew => Self::Grew,
            Stale::RangeUnknown => Self::Unknown,
        }
    }
}

impl core::fmt::Display for StaleCause {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let name = self.name.as_str();
        match self.why {
            StaleWhy::Replaced => write!(f, "{name} was replaced in part since it was computed"),
            StaleWhy::Removed => write!(f, "{name} is no longer shown"),
            StaleWhy::Grew => write!(f, "{name} went on after it was computed"),
            StaleWhy::OtherClock => write!(f, "{name} is on another clock now"),
            StaleWhy::Unknown => write!(f, "{name} may hold more than was read"),
            StaleWhy::Setting => write!(f, "the setting {name} changed since it was computed"),
        }
    }
}

/// What changed, by `causes`, as a clause without its full stop.
pub(crate) fn stale_text(causes: &[StaleCause]) -> String {
    if causes.is_empty() {
        return "an input changed since it was computed".to_owned();
    }
    causes.iter().map(StaleCause::to_string).collect::<Vec<_>>().join("; ")
}

/// What the store says of a track for its light.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreFacts {
    /// Its run is being written.
    pub live: bool,
    /// Its run read tracks of other runs: it is computed from them.
    pub derived: bool,
    /// How far its run has come through what it reads, while it is written. One whose writer said no edge yet shows as
    /// not known.
    pub progress: Option<RunProgress>,
    /// The inputs of its run that are no longer current, and how each changed.
    pub stale: Vec<StaleCause>,
    /// Its run is kept in RAM only (CORE-188).
    pub unsaved: bool,
    /// Its late items that are not shown, and why.
    pub late: Option<LateLeft>,
}

impl StoreFacts {
    /// The states they make, most pressing first: computing or live while written, done once a derived run is
    /// finished with current inputs, stale, unsaved.
    pub fn states(&self) -> Vec<LaneState> {
        let mut out = Vec::new();
        match (self.live, self.derived) {
            // no edge said by the writer: how far it has come is not known, which is not 0 %
            (true, true) => {
                let known = self.progress.filter(|p| p.edge.is_some());
                out.push(LaneState::Computing { progress: known.map(Progress::Run) });
            }
            (true, false) => out.push(LaneState::Live),
            (false, true) if self.stale.is_empty() => out.push(LaneState::Done),
            (false, _) => {}
        }
        if !self.stale.is_empty() {
            out.push(LaneState::Stale { causes: self.stale.clone() });
        }
        out.extend(self.late.map(LaneState::LateLeft));
        if self.unsaved {
            out.push(LaneState::Unsaved);
        }
        out.sort_by_key(LaneState::kind);
        out
    }
}

/// What a lane's light says: each state of its track, most pressing first; none: no light.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneStatus {
    /// Its states, most pressing first, one of each kind.
    pub states: Vec<LaneState>,
}

impl LaneStatus {
    /// The store's `states` and the host's `host`: a host's state replaces the store's of its kind, and a host's
    /// failure or computation stands for the store's done, a wait for its live.
    pub fn merge(states: Vec<LaneState>, host: Option<&LaneState>) -> Self {
        let mut states = states;
        if let Some(h) = host {
            let k = h.kind();
            let stands_for = |s: StateKind| match k {
                StateKind::Failed | StateKind::Computing => s == StateKind::Done,
                StateKind::Waiting => s == StateKind::Live,
                _ => false,
            };
            states.retain(|s| s.kind() != k && !stands_for(s.kind()));
            states.push(h.clone());
        }
        states.sort_by_key(LaneState::kind);
        Self { states }
    }

    /// The state the light draws: the most pressing.
    pub fn top(&self) -> Option<&LaneState> {
        self.states.first()
    }

    /// The light's tooltip: a line for each state, most pressing first.
    pub fn tip(&self) -> String {
        self.states.iter().map(LaneState::line).collect::<Vec<_>>().join("\n")
    }

    /// Whether it has no state: the lane draws no light.
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}
