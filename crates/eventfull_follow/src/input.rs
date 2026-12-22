//! The facts of a track a producer reads: a series' definition, clock, rate and the shape of its samples; an events
//! track's definition and clock.

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, PieceSources};
use exact_units::Ratio64;
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, GridDefOwned, TrackDefOwned, TrackKindOwned};

/// Why a track is not an input a producer reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The reader holds no track of that id.
    NoTrack,
    /// The track is not a series.
    NotSeries,
    /// The track is not an events track.
    NotEvents,
    /// The track is a state track: its items have no stable order.
    State,
    /// The track is a grid with axes, not a series of samples.
    Grid,
    /// The track's samples are in a media file's stream, not in chunks.
    Media,
    /// The track's items are not numbers.
    NotNumbers,
    /// The samples are bits, not numbers.
    SampleType,
    /// A sample has neither one part (real) nor two (complex).
    Parts,
    /// The track has no such channel.
    Channel,
    /// The track's clock is not described.
    Clock,
    /// The sample rate or a time derived from it does not fit 64 bits.
    Rate,
}

impl InputError {
    /// What is wrong with the input, in words.
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoTrack => "the reader holds no such track",
            Self::NotSeries => "the input is not a series",
            Self::NotEvents => "the input is not an events track",
            Self::State => "the input is a state track",
            Self::Grid => "the input is a grid, not a series",
            Self::Media => "the input's samples are in a media file",
            Self::NotNumbers => "the input's items are not numbers",
            Self::SampleType => "the input's samples are bits, not numbers",
            Self::Parts => "the input's samples are neither real nor complex",
            Self::Channel => "the input has no such channel",
            Self::Clock => "the input's clock is not described",
            Self::Rate => "a sample rate past 64 bits",
        }
    }
}

impl core::fmt::Display for InputError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for InputError {}

/// A series track as a producer reads it: one channel of real or complex samples.
#[derive(Debug, Clone)]
pub struct SeriesInput {
    /// The track's id.
    pub track: TrackId,
    /// The track's definition.
    pub def: TrackDefOwned,
    /// The track's clock.
    pub clock: eventfull_time::Clock,
    /// Ticks from a sample to the next.
    pub period: Ratio64,
    /// Samples a second: the clock's ticks a second over the period.
    pub rate: Ratio64,
    /// How a sample's parts are stored.
    pub element: ElementDesc,
    /// Whether a sample is complex, two parts, or real, one.
    pub complex: bool,
    /// The channel read, from 0.
    pub channel: u32,
    /// Values a sample of the track holds: its channels' parts.
    pub(crate) lanes: usize,
    /// The first value of the channel read.
    pub(crate) lane: usize,
}

/// The series `def` describes, how its samples' parts are stored and the parts of a sample.
fn series_of(def: &TrackDefOwned) -> Result<(&GridDefOwned, ElementDesc, u32), InputError> {
    let TrackKindOwned::Series(series) = &def.kind else {
        return Err(InputError::NotSeries);
    };
    if !series.axes.is_empty() {
        return Err(InputError::Grid);
    }
    if series.media.is_some() {
        return Err(InputError::Media);
    }
    let ww_tape::ItemsOwned::Numbers { element, .. } = &def.items else {
        return Err(InputError::NotNumbers);
    };
    let parts = element.parts.0;
    if element.scalar() == Scalar::Bool {
        return Err(InputError::SampleType);
    }
    if !(1..=2).contains(&parts) {
        return Err(InputError::Parts);
    }
    Ok((series, *element, parts))
}

impl SeriesInput {
    /// Whether a producer reads tracks as `def` describes: a series of real or complex samples, integers or floats of
    /// any width, kept in chunks and not in a media file.
    ///
    /// # Errors
    ///
    /// Why it does not.
    pub fn check(def: &TrackDefOwned) -> Result<(), InputError> {
        series_of(def).map(|_| ())
    }

    /// Channel `channel` of series track `track` that `reader` holds, refused unless its samples are real or complex
    /// numbers: integers or floats of any width, bits not.
    ///
    /// # Panics
    ///
    /// Never: a sample's parts on all channels fit a `usize`.
    pub fn of<P: PieceSources>(reader: &ChainReader<P>, track: TrackId, channel: u32) -> Result<Self, InputError> {
        let described = reader.described();
        let def = described.track_by_id(track).ok_or(InputError::NoTrack)?.clone();
        let (series, element, parts) = series_of(&def)?;
        if channel >= series.channels.0 {
            return Err(InputError::Channel);
        }
        let clock = described.clocks.get(&def.clock.get()).ok_or(InputError::Clock)?.clone();
        let rate = clock.ticks_per_second().checked_div(series.period).ok_or(InputError::Rate)?;
        let lanes = usize::try_from(series.channels.0 * parts).expect("lanes of a sample fit memory");
        let lane = usize::try_from(channel * parts).expect("a channel under the lanes");
        Ok(Self {
            track,
            period: series.period,
            rate,
            element,
            complex: parts == 2,
            channel,
            lanes,
            lane,
            clock,
            def,
        })
    }
}

/// An events track as a producer reads it: its items in order, a state track refused.
#[derive(Debug, Clone)]
pub struct EventsInput {
    /// The track's id.
    pub track: TrackId,
    /// The track's definition.
    pub def: TrackDefOwned,
    /// The track's clock.
    pub clock: eventfull_time::Clock,
}

impl EventsInput {
    /// Events track `track` that `reader` holds, refused when it is a state track or its clock is not described.
    pub fn of<P: PieceSources>(reader: &ChainReader<P>, track: TrackId) -> Result<Self, InputError> {
        let described = reader.described();
        let def = described.track_by_id(track).ok_or(InputError::NoTrack)?;
        if !matches!(def.kind, TrackKindOwned::Events(_)) {
            return Err(InputError::NotEvents);
        }
        if def.repeat.state().is_some() {
            return Err(InputError::State);
        }
        let clock = described.clocks.get(&def.clock.get()).ok_or(InputError::Clock)?.clone();
        Ok(Self { track, def: def.clone(), clock })
    }
}
