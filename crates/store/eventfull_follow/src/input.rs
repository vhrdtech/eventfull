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
    /// The track's clock counts places, such as the rows of a table, and no time.
    Places,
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
            Self::Places => "the track's clock counts places, not time",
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

/// Whether a producer reads a series of bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bits {
    Refused,
    Read,
}

/// The series `def` describes, how its samples' parts are stored and the parts of a sample.
fn series_of(def: &TrackDefOwned, bits: Bits) -> Result<(&GridDefOwned, ElementDesc, u32), InputError> {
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
    if bits == Bits::Refused && element.scalar() == Scalar::Bool {
        return Err(InputError::SampleType);
    }
    if !(1..=2).contains(&parts) {
        return Err(InputError::Parts);
    }
    Ok((series, *element, parts))
}

impl SeriesInput {
    /// Channel `channel` of series track `track` that `reader` holds, refused unless its samples are real or complex
    /// numbers: integers or floats of any width, bits not.
    ///
    /// # Panics
    ///
    /// Never: a sample's parts on all channels fit a `usize`.
    pub fn of<P: PieceSources>(reader: &ChainReader<P>, track: TrackId, channel: u32) -> Result<Self, InputError> {
        Self::read(reader, (track, channel), Bits::Refused)
    }

    /// As [Self::of], a series of bits taken too: a bit is read as 0 or 1 ([Self::is_bits]).
    ///
    /// # Panics
    ///
    /// Never: a sample's parts on all channels fit a `usize`.
    pub fn of_numbers_or_bits<P: PieceSources>(reader: &ChainReader<P>, track: TrackId, channel: u32) -> Result<Self, InputError> {
        Self::read(reader, (track, channel), Bits::Read)
    }

    /// Whether the samples are bits.
    pub fn is_bits(&self) -> bool {
        self.element.scalar() == Scalar::Bool
    }

    fn read<P: PieceSources>(reader: &ChainReader<P>, (track, channel): (TrackId, u32), bits: Bits) -> Result<Self, InputError> {
        let described = reader.described();
        let def = described.track_by_id(track).ok_or(InputError::NoTrack)?.clone();
        let (series, element, parts) = series_of(&def, bits)?;
        if channel >= series.channels.0 {
            return Err(InputError::Channel);
        }
        let clock = described.clocks.get(&def.clock.get()).ok_or(InputError::Clock)?.clone();
        let rate = clock
            .ticks_per_second()
            .ok_or(InputError::Places)?
            .checked_div(series.period)
            .ok_or(InputError::Rate)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::{AxisCoordsOwned, ClockNum, Element, FixedAxisOwned, ItemsOwned, MediaStreamOwned, TrackKey, TrackNum, TrackRepeat};

    /// A series of one channel, its samples in chunks unless `media`, at the points of `axes`.
    fn series(media: Option<MediaStreamOwned>, axes: Vec<FixedAxisOwned>) -> TrackDefOwned {
        TrackDefOwned {
            number: TrackNum::new(1),
            key: TrackKey(1),
            clock: ClockNum::new(1),
            dimensions: Vec::new(),
            items: ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
            label: "adc".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Series(GridDefOwned {
                channels: UNib32(1),
                period: Ratio64::ONE,
                scale: Magnitude::ONE,
                summaries: None,
                media,
                axes,
            }),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    /// Bits are read only where the producer asks for them.
    #[test]
    fn bits_are_refused_unless_asked_for() {
        let mut def = series(None, Vec::new());
        def.items = ItemsOwned::Numbers { element: ElementDesc::of(Element::Bool), unit: None };
        assert_eq!(series_of(&def, Bits::Refused).err(), Some(InputError::SampleType));
        assert_eq!(series_of(&def, Bits::Read).err(), None);
    }

    /// A series in chunks is read; a grid and a series in a media file are refused, each with its reason.
    #[test]
    fn a_grid_and_a_media_files_samples_are_refused() {
        assert_eq!(series_of(&series(None, Vec::new()), Bits::Refused).err(), None);
        let axis = FixedAxisOwned {
            name: "x".into(),
            extent: UNib32(4),
            tile_extent: UNib32(4),
            unit: None,
            scale: Magnitude::ONE,
            coords: AxisCoordsOwned::Regular { origin: 0, step: 1 },
            downsample: false,
        };
        assert_eq!(series_of(&series(None, vec![axis]), Bits::Refused).err(), Some(InputError::Grid));
        let media = MediaStreamOwned { media: vec![0; 32], stream: UNib32(0) };
        assert_eq!(series_of(&series(Some(media), Vec::new()), Bits::Refused).err(), Some(InputError::Media));
    }
}
