//! Clip lanes in the widget (TL-163): an edit track's lane draws under each clip what its top source shows.
//!
//! A source the host handed frames for draws its pictures, tiled each frame as a picture lane is (TL-38); a series
//! source, or the series the host names for a sound source ([Timeline::set_waveform](super::Timeline::set_waveform)),
//! draws its envelope: the waveform. Each is drawn through the map of the source's range onto the clip's span. The
//! clip's frame, its name and its drags are the edit layer's ([super::edit]).

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{EntryRef, TrackId};

use eventfull_store::LaneTrack;
use eventfull_store::{Store, TrackFacts, TrackShape};
use eventfull_time::{Clock, ClockMap};
use eventfull_view::clips::{ClipOn, source_map};
use eventfull_view::decode::Decoders;
use eventfull_view::frames::{FrameSource, PictureLane, PictureLaneInput};
use eventfull_view::series::{Channels, CursorReadout, Digits, DigitsFrom, DisplayUnit, NumberWidth, SeriesLane, SeriesLaneInput};
use eventfull_view::{LaneMap, TimeAxis};

use super::pictures::Tiling;
use crate::lane::reads::{LaneError, Readers};

/// The clips of one lane a frame asks for: its track and its clips on the view's clock, in time order.
pub(crate) type ClipAsk = (LaneTrack, Vec<ClipOn>);

/// An edit track's lane, laid out: what each clip on it shows.
#[derive(Debug, Default)]
pub(crate) struct ClipLane {
    /// Each clip and what it shows, in time order.
    pub clips: Vec<(ClipOn, Shows)>,
}

/// What a clip shows under its frame.
#[derive(Debug)]
pub(crate) enum Shows {
    /// Nothing: its source has no frames, no series and no waveform named for it.
    Nothing,
    /// Its source's pictures, tiled each frame from its clock and its map onto the view's clock.
    Pictures {
        /// The source track, whose frames the host handed.
        source: TrackId,
        /// The source's clock.
        clock: Box<Clock>,
        /// Its range onto the clip's span.
        map: Arc<ClockMap>,
    },
    /// A series' envelope through the map of its range onto the clip's span.
    Wave(Box<SeriesLane>),
    /// Why it could not be laid out.
    Failed(Arc<LaneError>),
}

/// What laying out a clip lane reads.
pub(crate) struct ClipInput<'a> {
    /// The view's axis; a clip lane is drawn only on it, its clips on the view's clock.
    pub axis: &'a TimeAxis,
    /// The view's clock.
    pub view: &'a Clock,
    /// The catalogue's tracks, where the sources are.
    pub tracks: &'a eventfull_store::Tracks,
    /// The tracks the host handed frames for, sorted.
    pub framed: &'a [LaneTrack],
    /// The series drawn for a sound source, by source.
    pub waveforms: &'a BTreeMap<TrackId, TrackId>,
    /// The lane's thickness across, points.
    pub across_px: f64,
    /// The view's orientation.
    pub orientation: eventfull_view::Orientation,
    /// What a series lane may read per point.
    pub budget: eventfull_view::series::SeriesBudget,
    /// The host's looks: whether a waveform draws its mean line.
    pub decoders: &'a Decoders,
}

/// Lays out the clips `clips` of one lane into `lane`: what each one's top source shows.
pub(crate) fn lay_out(store: &Store, readers: &mut Readers, input: &ClipInput<'_>, clips: &[ClipOn], lane: &mut ClipLane) {
    lane.clips.clear();
    for on in clips {
        let shows = shows(store, readers, input, on).unwrap_or_else(|e| Shows::Failed(Arc::new(e)));
        lane.clips.push((on.clone(), shows));
    }
}

/// What clip `on` shows: its top source's pictures or waveform.
fn shows(store: &Store, readers: &mut Readers, input: &ClipInput<'_>, on: &ClipOn) -> Result<Shows, LaneError> {
    let Some(source) = on.sources.first() else {
        return Ok(Shows::Nothing);
    };
    // a clock of a run that no longer says what it counts
    if source.run.is_some() {
        return Ok(Shows::Nothing);
    }
    let map = source_map(source, on.span, input.view.key()).map_err(LaneError::Clip)?;
    if input.framed.binary_search(&LaneTrack::of(source.track)).is_ok() {
        let facts = input.tracks.stored_parts(source.track).next().ok_or(LaneError::NotReadable)?;
        let clock = clock_of(store, readers, facts)?;
        return Ok(Shows::Pictures { source: source.track, clock: Box::new(clock), map: Arc::new(map) });
    }
    let drawn = input.waveforms.get(&source.track).copied().unwrap_or(source.track);
    let Some(facts) = input.tracks.stored_parts(drawn).next().filter(|f| matches!(f.kind, TrackShape::Series { .. })) else {
        return Ok(Shows::Nothing);
    };
    let clock = clock_of(store, readers, facts)?;
    // a waveform's own clock may be another than its source's: the map counts the source's ticks
    if clock.key() != source.clock {
        return Ok(Shows::Nothing);
    }
    let mut wave = SeriesLane::default();
    let lane = SeriesLaneInput {
        budget: input.budget,
        digits: Digits::DEFAULT,
        digits_from: DigitsFrom::Span,
        readout: CursorReadout::Held,
        width: NumberWidth::Natural,
        end: None,
        axis: input.axis,
        clock: &clock,
        map: Some(LaneMap { map: &map, axis_clock: input.view }),
        orientation: input.orientation,
        across_px: input.across_px,
        channels: Channels::Overlay,
        unit: DisplayUnit::default(),
        names: &[],
        value: &eventfull_view::series::ValueAxisState::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    readers.series(store, facts, &lane, &mut wave)?;
    wave.mean = input.decoders.series_look(&facts.label).map_or_else(Default::default, |l| l.mean);
    Ok(Shows::Wave(Box::new(wave)))
}

/// The clock `facts`' track counts, as its run describes it.
fn clock_of(store: &Store, readers: &mut Readers, facts: &TrackFacts) -> Result<Clock, LaneError> {
    let described = readers.described(store, facts.run)?;
    described.clocks.values().find(|k| k.key() == facts.clock).cloned().ok_or(LaneError::NoClock)
}

/// The picture lanes of clips, tiled each frame, by clip and anchor.
#[derive(Default)]
pub(crate) struct ClipPictures {
    lanes: BTreeMap<(EntryRef, usize), (PictureLane, Option<LaneError>)>,
}

impl core::fmt::Debug for ClipPictures {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ClipPictures").field("lanes", &self.lanes.len()).finish()
    }
}

impl ClipPictures {
    /// Tiles clip `on`'s pictures from `source`, `thick` points across, along `axis`; the lane as tiled, or why not.
    pub(crate) fn tile(
        &mut self,
        on: &ClipOn,
        (source, clock, map): (&dyn FrameSource, &Clock, &ClockMap),
        (axis, thick): (&TimeAxis, f32),
        at: &Tiling<'_>,
    ) -> Result<(), &LaneError> {
        let (lane, failed) = self.lanes.entry((on.item, on.anchor)).or_default();
        let input = PictureLaneInput {
            clock,
            map: Some(LaneMap { map, axis_clock: at.view }),
            axis,
            orientation: at.orientation,
            thickness: thick,
            pixels_per_point: at.pixels_per_point,
            cursor: at.cursor,
        };
        *failed = lane.layout(source, &input).err().map(LaneError::Frames);
        failed.as_ref().map_or(Ok(()), Err)
    }

    /// Clip `on`'s pictures as last tiled, or why they could not be; None before their first tiling.
    pub(crate) fn lane(&self, on: &ClipOn) -> Option<Result<&PictureLane, &LaneError>> {
        let (lane, failed) = self.lanes.get(&(on.item, on.anchor))?;
        Some(failed.as_ref().map_or(Ok(lane), Err))
    }

    /// Lets go of the lanes of clips no longer drawn: those `keep` does not hold.
    pub(crate) fn retain(&mut self, keep: impl Fn(EntryRef, usize) -> bool) {
        self.lanes.retain(|(item, anchor), _| keep(*item, *anchor));
    }
}
