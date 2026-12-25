//! Producer hints: what a producer may say about how one of its tracks is placed and shown as a lane.
//!
//! A small generic vocabulary, never pixels, colours, painters or group names: a producer groups its tracks by
//! its label path, and names a colour by its role ([ColourHint]: a family and a channel key, at most an entry of the
//! view's palette), never by its value. A person's Layout wins over every hint. The hints travel with the run as a
//! typed describe item ([HintedTrack]), one per track that has hints; they are not part of ww_tape's `TrackDef`, which
//! describes the identity, and not part of the [RunRecord](crate::RunRecord), so the [RunId](crate::RunId) doesn't
//! depend on them.

use eventfull_time::TickSpan;
use shrink_wrap::prelude::*;
use ww_tape::Dimension;
#[cfg(feature = "std")]
use ww_tape::DimensionOwned;

use crate::ids::{RunId, TrackId};

/// Most bytes of a [TrackNote]'s text.
pub const TRACK_NOTE_MAX: usize = 256;
/// Most rows of a [TrackOrigin].
pub const TRACK_ORIGIN_ROWS_MAX: usize = 16;
/// Most bytes of a [TrackOrigin] row's name.
pub const TRACK_ORIGIN_NAME_MAX: usize = 64;
/// Most bytes of a [TrackOrigin] row's value.
pub const TRACK_ORIGIN_VALUE_MAX: usize = 256;

/// How a producer would have one track placed and shown; the default says nothing.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct TrackHints {
    pub place: PlaceHint,
    pub shown: ShownHint,
    pub size: SizeClass,
    /// The colour family of its lane and its channel key in it (TL-161); none lets the view pick by the track's name.
    #[default = None]
    #[since = "w3.1"]
    pub colour: Option<ColourHint>,
}

impl Default for TrackHints {
    fn default() -> Self {
        Self {
            place: PlaceHint::Auto,
            shown: ShownHint::Shown,
            size: SizeClass::Auto,
            colour: None,
        }
    }
}

impl TrackHints {
    /// Whether the hints say nothing beyond the defaults.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The hints with the lane's colour hint `colour`.
    #[must_use]
    pub const fn with_colour(mut self, colour: ColourHint) -> Self {
        self.colour = Some(colour);
        self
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

/// What a track's values are about (TL-161). The view gives each lane its own hue of one palette: a family orders the
/// pick, its own hues first, and [Self::Faults] alone takes the palette's reserved warm and red hues.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ColourFamily {
    /// Positions, speeds, accelerations, wheel and motor motion.
    Motion,
    /// Readings of sensors: distances, light, temperature, currents.
    Sensors,
    /// Set points and commands sent: motor duty, target speeds.
    Commands,
    /// Modes and states of a machine.
    States,
    /// Faults, limits and alarms: the palette's reserved warm and red hues, apart from the theme's error colour.
    Faults,
    /// Anything else: counters, timings, statistics.
    Neutral,
}

impl ColourFamily {
    /// Every family, in the order of its discriminant.
    pub const ALL: [Self; 6] = [
        Self::Motion,
        Self::Sensors,
        Self::Commands,
        Self::States,
        Self::Faults,
        Self::Neutral,
    ];

    /// Its place in [Self::ALL]; a family of a newer version, unknown here, is [Self::Neutral]'s.
    pub const fn index(self) -> usize {
        match self {
            Self::Motion => 0,
            Self::Sensors => 1,
            Self::Commands => 2,
            Self::States => 3,
            Self::Faults => 4,
            Self::Neutral | Self::Unknown(_) => 5,
        }
    }

    /// Its name for people: "motion", "sensors"; "unknown" for a family of a newer version.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Motion => "motion",
            Self::Sensors => "sensors",
            Self::Commands => "commands",
            Self::States => "states",
            Self::Faults => "faults",
            Self::Neutral => "neutral",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// A producer's colour hint for a track's lane (TL-161): its family and a channel key in it. The view maps the key to
/// a hue of its palette, the same for the same key in every run and session, whatever the lanes' order.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct ColourHint {
    pub family: ColourFamily,
    /// The channel's key: [ColourHint::key_of] its name (FNV-1a, 32 bits), so `front_left` is one key everywhere.
    pub key: u32,
    /// The palette entry the producer asks for, counted modulo the view's palette; none lets the view pick it from
    /// [Self::key], moving a lane whose hue another lane of its group took first.
    #[default = None]
    #[since = "w3.1"]
    pub hue: Option<u8>,
}

impl ColourHint {
    /// The hint of family `family` for the channel named `channel`, as `("sensors", "front_left")`.
    pub const fn named(family: ColourFamily, channel: &str) -> Self {
        Self { family, key: Self::key_of(channel), hue: None }
    }

    /// The hint with entry `hue` of the view's palette, in place of the one its key gives.
    #[must_use]
    pub const fn with_hue(mut self, hue: u8) -> Self {
        self.hue = Some(hue);
        self
    }

    /// The key of the channel named `channel`: its bytes hashed with FNV-1a, 32 bits.
    pub const fn key_of(channel: &str) -> u32 {
        const OFFSET: u32 = 0x811c_9dc5;
        const PRIME: u32 = 0x0100_0193;
        let mut bytes = channel.as_bytes();
        let mut hash = OFFSET;
        while let [byte, rest @ ..] = bytes {
            hash = (hash ^ *byte as u32).wrapping_mul(PRIME);
            bytes = rest;
        }
        hash
    }
}

/// The hints a producer gives track `track` of run `run`: a typed describe item, written once with the track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HintedTrack {
    /// The run the track is of: one file holds many runs.
    pub run: RunId,
    pub track: TrackId,
    pub hints: TrackHints,
}

/// What a producer says of track `track` of run `run` where the track holds nothing to show over `span` of its clock:
/// a spectrogram of a sound shorter than one frame. A typed describe item; the note of the highest [revision](Self::revision) counts.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackNote<'i> {
    /// The run the track is of: one file holds many runs.
    pub run: RunId,
    pub track: TrackId,
    /// The ticks of the track's clock the note is about.
    pub span: TickSpan,
    /// At most [TRACK_NOTE_MAX] bytes: "shorter than one frame: 1000 of 4096 samples".
    pub text: &'i str,
    /// 0 for the run's first note on the track, one more for each later one. A tape keeps typed items in no order, so
    /// the number says which is the newest.
    #[default = 0]
    #[since = "w4.14"]
    pub revision: u32,
}

/// Where the items of track `track` of run `run` come from, as its producer saw it when it wrote them: the device a
/// stream was recorded from, its serial number and firmware. Name and value pairs beside the track's
/// [dimensions](ww_tape::TrackDef::dimensions), not part of its identity: the same track recorded from another device
/// stays one track, each run with its own origin. A typed describe item; the origin of the highest
/// [revision](Self::revision) counts.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackOrigin<'i> {
    /// The run the track is of: one file holds many runs.
    pub run: RunId,
    pub track: TrackId,
    /// At most [TRACK_ORIGIN_ROWS_MAX], in the producer's order, names unique and not empty: `serial` `0042`. A name
    /// holds at most [TRACK_ORIGIN_NAME_MAX] bytes, a value at most [TRACK_ORIGIN_VALUE_MAX].
    pub rows: RefVec<'i, Dimension<'i>>,
    /// 0 for the run's first origin of the track, one more for each later one, as [TrackNote::revision].
    #[default = 0]
    #[since = "w4.14"]
    pub revision: u32,
}
