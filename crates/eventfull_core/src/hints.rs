//! Producer hints: what a producer may say about how one of its tracks is placed and shown as a lane.
//!
//! A small generic vocabulary, never pixels, colours, painters or group names: a producer groups its tracks by
//! its label path. A person's Layout wins over every hint. The hints travel with the run as a typed describe item
//! ([HintedTrack]), one per track that has hints; they are not part of ww_tape's `TrackDef`, which describes the
//! identity, and not part of the [RunRecord](crate::RunRecord), so the [RunId](crate::RunId) doesn't depend on them.

use shrink_wrap::prelude::*;

use crate::ids::{RunId, TrackId};

/// How a producer would have one track placed and shown; the default says nothing.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct TrackHints {
    pub place: PlaceHint,
    pub shown: ShownHint,
    pub size: SizeClass,
}

impl Default for TrackHints {
    fn default() -> Self {
        Self {
            place: PlaceHint::Auto,
            shown: ShownHint::Shown,
            size: SizeClass::Auto,
        }
    }
}

impl TrackHints {
    /// Whether the hints say nothing beyond the defaults.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Where the track's lane goes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum PlaceHint {
    /// By the relation tree: under its `parent` or `source` when that is shown, else by its label path.
    Auto,
    /// By its label path, whatever its relations say: a statistic that belongs with other statistics.
    ByPath,
    /// Under the lane of this track instead of its relation's target: a derived track with several inputs.
    Beside(TrackId),
    /// As a layer of this track's lane, with no lane of its own: a limits track drawn over its signal.
    Over(TrackId),
}

/// Whether the track's lane starts shown.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ShownHint {
    Shown,
    /// Starts in the hidden list: debug tracks, raw bytes beside their decode, state tracks read as context.
    Hidden,
}

/// The lane's size class (TRK-5); the widget owns the pixels.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum SizeClass {
    Auto,
    Micro,
    Small,
    Medium,
    Large,
}

/// The hints a producer gives track `track` of run `run`: a typed describe item, written once with the track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HintedTrack {
    /// The run the track is of: one file holds many runs.
    pub run: RunId,
    pub track: TrackId,
    pub hints: TrackHints,
}
