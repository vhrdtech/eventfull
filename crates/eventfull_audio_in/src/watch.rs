//! What the system tells about an endpoint as it changes, and when the probe was taken: a backend calls a [Tell] for
//! each change while its [Watching] lives, and a server probes again once the changes settle and no stream is open.

use std::time::{Duration, Instant};

use exact_units::units::Item;
use exact_units::{Count, Nanos};
use shrink_wrap::prelude::*;

/// What the system told changed about an endpoint.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ChangeKind {
    /// It was plugged, unplugged, turned on or off.
    State,
    /// One of its properties changed: its format, name, effects or another value the system keeps.
    Property,
    /// Its device was added or removed, or its driver or USB identity changed.
    Device,
    /// A program started or stopped playing on the same device's output, which shares its clock.
    OutputSessions,
}

impl core::fmt::Display for ChangeKind {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::State => "its state changed",
            Self::Property => "one of its properties changed",
            Self::Device => "its device or driver changed",
            Self::OutputSessions => "a program started or stopped on the same device's output",
            Self::Unknown(_) => "something changed",
        })
    }
}

/// Why a probe was taken.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum ProbeCause {
    /// The first time the probe was read.
    First,
    /// A client asked to probe again.
    Asked,
    /// The system told a change; the last kind of the burst.
    Changed {
        /// What it told.
        kind: ChangeKind,
    },
}

/// When and why the kept probe was taken.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Probed {
    /// When, by the host's wall clock: since the Unix epoch.
    pub taken: Nanos<u64>,
    /// Why.
    pub cause: ProbeCause,
    /// How many probes were taken since the server started, this one included.
    pub count: Count<Item, u32>,
}

/// What a backend calls for each change of the endpoint it watches while its [Watching] lives, from any thread; it
/// never blocks.
pub type Tell = Box<dyn Fn(ChangeKind) + Send + Sync>;

/// A backend's watch of the system: the changes are told while it lives, and no more once it is dropped.
pub struct Watching {
    _held: Box<dyn Send>,
}

impl Watching {
    /// The watch `held` keeps: its drop ends the watch.
    pub fn new(held: impl Send + 'static) -> Self {
        Self { _held: Box::new(held) }
    }
}

impl core::fmt::Debug for Watching {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Watching")
    }
}

/// How long changes must be quiet before the endpoint is probed again: a plug-in tells several in a burst.
pub const SETTLE: Duration = Duration::from_millis(500);

/// A burst of changes waiting to settle: what it decides, given the time.
#[derive(Debug, Clone, Default)]
pub struct Settle {
    pending: Option<(ChangeKind, Instant)>,
}

/// What a [Settle] decides at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Nothing waits.
    Idle,
    /// Wait this long, then ask again.
    Wait(Duration),
    /// A stream is open: the change waits for it to close; ask again after [SETTLE].
    Open(ChangeKind),
    /// Probe now, for a change of this kind.
    Probe(ChangeKind),
}

impl Settle {
    /// Keeps change `kind` told at `now`: the burst ends [SETTLE] after its last change.
    pub fn told(&mut self, kind: ChangeKind, now: Instant) {
        self.pending = Some((kind, now));
    }

    /// Whether a change waits.
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// What to do at `now`, `open` while a stream of the endpoint is open. A [Due::Probe] forgets the burst.
    pub fn due(&mut self, now: Instant, open: bool) -> Due {
        let Some((kind, last)) = self.pending else {
            return Due::Idle;
        };
        let quiet = now.saturating_duration_since(last);
        if quiet < SETTLE {
            return Due::Wait(SETTLE.saturating_sub(quiet));
        }
        if open {
            return Due::Open(kind);
        }
        self.pending = None;
        Due::Probe(kind)
    }
}
