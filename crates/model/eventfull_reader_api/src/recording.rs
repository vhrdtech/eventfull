//! The recordings of a file: tracks of samples and items, and which of them the host wants.

use eventfull_feed_api::Bundle;
#[cfg(feature = "std")]
use eventfull_feed_api::BundleOwned;
use eventfull_table_api::Condition;
#[cfg(feature = "std")]
use eventfull_table_api::ConditionOwned;
#[cfg(feature = "std")]
use eventfull_time::ClockDefOwned;
use eventfull_time::{ClockDef, Tick};
use exact_units::{Days, Nanos};
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, TrackDef, TrackNum, TypedItem};
#[cfg(feature = "std")]
use ww_tape::{TrackDefOwned, TypedItemOwned};

/// Tracks of a file that share a start and clocks. They become one run.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Recording<'i> {
    /// Its name, where the file has one, else empty.
    pub name: &'i str,
    /// What a person may want to know of it: device, artist, centre frequency.
    pub conditions: RefVec<'i, Condition<'i>>,
    /// When it started, where the file says so.
    pub start: Option<Start<'i>>,
    /// What the file says of itself, for programs. At most [ABOUT_BYTES_MAX](crate::ABOUT_BYTES_MAX), of a type in
    /// [bundles](Self::bundles).
    pub about: Option<TypedItem<'i>>,
    /// The clocks of its tracks.
    pub clocks: RefVec<'i, FoundClock<'i>>,
    /// The definitions of the types of [about](Self::about) and of its events tracks. At most
    /// [BUNDLES_MAX](eventfull_feed_api::BUNDLES_MAX), together [BUNDLES_BYTES_MAX](eventfull_feed_api::BUNDLES_BYTES_MAX).
    pub bundles: RefVec<'i, Bundle<'i>>,
    /// Its tracks, 1 to [TRACKS_MAX](eventfull_feed_api::TRACKS_MAX).
    pub tracks: RefVec<'i, FoundTrack<'i>>,
}

/// A clock of a recording.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct FoundClock<'i> {
    /// The number the definitions of the tracks name it by.
    pub number: ClockNum,
    /// The clock.
    pub clock: ClockDef<'i>,
}

/// A track of a recording.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct FoundTrack<'i> {
    /// The track, as the feed will define it.
    pub def: TrackDef<'i>,
    /// How much it holds, where known.
    pub amount: Option<Amount>,
}

/// How much a track holds: samples per channel, items, or changes of a bank of digital signals, each to another level than before. Those that a [Gap](eventfull_feed_api::Gap) names count too.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Amount {
    /// The file says so. More is never right, and fewer only with a [Short].
    Stated(u64),
    /// An estimate, such as that of a sound file without a table of its frames. It limits nothing.
    About(u64),
}

/// When a recording started, as the file says it. The app decides what it makes of it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum Start<'i> {
    /// A moment.
    Utc {
        /// Nanoseconds since 1970-01-01T00:00:00 UTC.
        at: Tick,
        /// How exactly the file says it: 1 s for a time in whole seconds.
        known_to: Nanos<u64>,
    },
    /// A date and a time of day at a place that the file does not name. A module never guesses the zone.
    Local {
        /// The date and the time of day.
        date_time: DateTime,
        /// The zone as the file writes it, where it does.
        zone: Option<&'i str>,
    },
}

/// A date and a time of day without a zone.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct DateTime {
    /// Since 1970-01-01.
    pub day: Days<i32>,
    /// Since midnight, below 24 h. A reader rounds down.
    pub time: Nanos<u64>,
}

/// What the host wants of a file: places in what was found, at least one part or recording.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct Wanted<'i> {
    /// The tables and grids, rising. They come first.
    pub parts: RefVec<'i, u16>,
    /// The recordings, rising. They come in this order.
    pub recordings: RefVec<'i, WantedRecording<'i>>,
}

/// What the host wants of a recording.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct WantedRecording<'i> {
    /// Its place in [`Found::recordings`](crate::Found).
    pub recording: u16,
    /// The numbers of its tracks, rising, at least one.
    pub tracks: RefVec<'i, TrackNum>,
}

/// A track that has fewer samples or items than [`Amount::Stated`], and why.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Short {
    /// The recording's place in [`Found::recordings`](crate::Found).
    pub recording: u16,
    /// The track.
    pub track: TrackNum,
    /// The place in [`Rest::left_out`](crate::Rest) of the sentence that says why.
    pub left_out: u16,
}
