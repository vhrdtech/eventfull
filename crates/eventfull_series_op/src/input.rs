//! The facts of a series track an operation reads: its definition, clock, element and the shape of its samples.

use eventfull_core::TrackId;
use eventfull_follow::InputError;
use eventfull_store::{ChainReader, PieceSources};
use exact_units::Ratio64;
use ww_tape::{ElementDesc, ItemsOwned, TrackDefOwned, TrackKindOwned};

/// A series track as an operation reads it: samples of one or more channels of any element, in chunks.
#[derive(Debug, Clone)]
pub struct Source {
    /// The track's id.
    pub track: TrackId,
    /// The track's definition.
    pub def: TrackDefOwned,
    /// The track's clock.
    pub clock: eventfull_time::Clock,
    /// Ticks from a sample to the next.
    pub period: Ratio64,
    /// The element of each channel.
    pub element: ElementDesc,
    /// Channels a sample holds.
    pub channels: u32,
}

impl Source {
    /// Series track `track` that `reader` holds, refused when it is a grid, its samples are in a media file or its
    /// clock is not described.
    pub fn of<P: PieceSources>(reader: &ChainReader<P>, track: TrackId) -> Result<Self, InputError> {
        let described = reader.described();
        let def = described.track_by_id(track).ok_or(InputError::NoTrack)?;
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(InputError::NotSeries);
        };
        if !series.axes.is_empty() {
            return Err(InputError::Grid);
        }
        if series.media.is_some() {
            return Err(InputError::Media);
        }
        let ItemsOwned::Numbers { element, .. } = &def.items else {
            return Err(InputError::NotNumbers);
        };
        let clock = described.clocks.get(&def.clock.get()).ok_or(InputError::Clock)?.clone();
        Ok(Self {
            track,
            period: series.period,
            element: *element,
            channels: series.channels.0,
            clock,
            def: def.clone(),
        })
    }

    /// Values a sample holds, every channel's parts, and the parts of one element.
    ///
    /// # Panics
    ///
    /// Never: a sample's parts on all channels fit a `usize`.
    pub(crate) fn lanes(&self) -> (usize, usize) {
        let parts = usize::try_from(self.element.parts.0).expect("an element's parts fit memory");
        let channels = usize::try_from(self.channels).expect("a series' channels fit memory");
        (channels.saturating_mul(parts), parts)
    }
}
