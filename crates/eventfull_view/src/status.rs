//! A lane's status light (TL-243): the states of its track as the store and the host say them, most pressing first.
//!
//! The store says whether a track's run is recorded or computed while it is written ([StoreFacts::live] and
//! [StoreFacts::derived]), how far a derived run has come ([RunProgress]), which of its inputs are no longer current
//! and whether it is kept in RAM only. A host says what the store cannot: that its job failed and why, or how far a job
//! that writes nothing yet has come ([LaneState::Computing] with [Progress::Steps]). A host's state replaces the
//! store's of its kind ([LaneStatus::merge]); the light draws the first, its tooltip names each.

use core::num::NonZeroU64;

use eventfull_store::RunProgress;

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
    /// A derived run of the track is being written.
    Computing {
        /// How far it has come; none when not known.
        progress: Option<Progress>,
    },
    /// A run of the track is being recorded.
    Live,
    /// The track's run read inputs that are no longer current.
    Stale {
        /// Each one's name.
        inputs: Vec<String>,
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
    /// [LaneState::Computing].
    Computing,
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
    pub const ALL: [Self; 6] = [Self::Failed, Self::Computing, Self::Live, Self::Stale, Self::Unsaved, Self::Done];

    /// Its name, the first word of its tooltip line.
    pub fn word(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Computing => "computing",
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
            Self::Computing { .. } => StateKind::Computing,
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
            Self::Computing { progress: Some(p) } => format!("{word}: {} %", p.percent()),
            Self::Computing { progress: None } => format!("{word}: how far is not known"),
            Self::Live => format!("{word}: being recorded"),
            Self::Stale { inputs } => format!("{word}: {}", stale_text(inputs)),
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

/// Which of a stale track's `inputs` changed, as a clause without its full stop.
pub(crate) fn stale_text(inputs: &[String]) -> String {
    let changed = if inputs.is_empty() {
        "an input".to_owned()
    } else {
        inputs.join(", ")
    };
    format!("{changed} changed since it was computed")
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
    /// The inputs of its run that are no longer current, named.
    pub stale: Vec<String>,
    /// Its run is kept in RAM only (CORE-188).
    pub unsaved: bool,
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
            out.push(LaneState::Stale { inputs: self.stale.clone() });
        }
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
    /// failure or computation stands for the store's done.
    pub fn merge(states: Vec<LaneState>, host: Option<&LaneState>) -> Self {
        let mut states = states;
        if let Some(h) = host {
            let k = h.kind();
            states.retain(|s| s.kind() != k && !(k <= StateKind::Computing && s.kind() == StateKind::Done));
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
