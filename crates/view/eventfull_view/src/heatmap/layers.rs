//! A heat-map lane over the layers of a grid track (TL-255): each layer's run laid out as a lane of its own, the lane
//! drawn from each over the ticks its layer owns, its levels' range spanning every layer's.
//!
//! A layer whose run counts another clock than the track's (TL-263) is laid out on its own clock, through its map to
//! the axis' clock: the route placing it on the track's, then the track's map to the axis'.

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::{Clock, ClockMap, Tick, TickSpan};

use super::{Columns, HeatmapError, HeatmapLane, HeatmapLaneInput, Source, layout_into};
use crate::LaneMap;
use crate::away::{Lacking, missed};
use crate::lane_map::Place;

/// One layer of a heat-map lane drawn over several: the chain holding its run's grid and the ticks it owns.
pub struct HeatmapLayer<'a, P: PieceSources> {
    /// The chain holding the layer's run's grid track.
    pub chain: &'a ChainReader<P>,
    /// The ticks of the track's clock the layer owns, those no layer above it holds, in order.
    pub owns: &'a [TickSpan],
    /// The clock the layer's run counts, where it is not the track's (TL-263); none on the track's clock.
    pub clock: Option<LayerClock<'a>>,
}

/// The clock of a layer whose run counts another than its track's, and its map to the axis' clock.
#[derive(Debug, Clone, Copy)]
pub struct LayerClock<'a> {
    /// The clock the layer's run counts.
    pub clock: &'a Clock,
    /// The map from it to the axis' clock: the layer's route then the track's map; none where it is the axis' clock.
    pub map: Option<&'a ClockMap>,
}

impl<'a> LayerClock<'a> {
    /// `input` for the layer: on its clock, through its map to the axis' clock.
    fn input(self, input: &HeatmapLaneInput<'a>) -> HeatmapLaneInput<'a> {
        let axis_clock = input.map.map_or(input.clock, |m| m.axis_clock);
        HeatmapLaneInput {
            axis: input.axis,
            clock: self.clock,
            map: self.map.map(|map| LaneMap { map, axis_clock }),
            orientation: input.orientation,
            direction: input.direction,
            across_px: input.across_px,
            pixels_per_point: input.pixels_per_point,
            budget: input.budget,
            floor: input.floor,
        }
    }
}

/// What a lane over layers was composed from: each layer's layout and the ticks it owned.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Composed {
    /// Each layer lane's [HeatmapLane::version], 0 for one that failed.
    versions: Vec<u64>,
    /// Each layer's ticks.
    owns: Vec<Vec<TickSpan>>,
}

/// Lays out the heat-map lane of grid track `track` over its `layers` into `lane`.
///
/// Each layer's grid shows over the ticks it owns, as `input` says, and nothing where none does. One layer lays out
/// as [layout_into] does. A layer whose grid does not read counts in [HeatmapLane::unread] and shows nothing; an
/// error only when none reads.
pub fn layout_layers_into<P: PieceSources>(
    layers: &[HeatmapLayer<'_, P>],
    track: TrackId,
    input: &HeatmapLaneInput<'_>,
    lane: &mut HeatmapLane,
) -> Result<(), HeatmapError> {
    if let [one] = layers {
        lane.parts.clear();
        lane.composed = None;
        return match one.clock {
            Some(c) => layout_into(one.chain, track, &c.input(input), lane),
            None => layout_into(one.chain, track, input, lane),
        };
    }
    lane.kept = None;
    let mut parts = std::mem::take(&mut lane.parts);
    parts.resize_with(layers.len(), HeatmapLane::default);
    let mut first_error = None;
    let mut versions = Vec::with_capacity(layers.len());
    for (layer, part) in layers.iter().zip(parts.iter_mut()) {
        let laid = match layer.clock {
            Some(c) => layout_into(layer.chain, track, &c.input(input), part),
            None => layout_into(layer.chain, track, input, part),
        };
        match laid {
            Ok(()) => versions.push(part.version),
            Err(e) => {
                versions.push(0);
                // a layer on another PC lacks its whole stretch: it is not a layer that does not read
                let why = if let HeatmapError::Store(e) = &e { missed(e) } else { None };
                part.away = why.map(|why| Lacking { why, stretches: vec![(0.0, input.axis.len_px())] });
                first_error.get_or_insert(e);
            }
        }
    }
    let composed = Composed { versions, owns: layers.iter().map(|l| l.owns.to_vec()).collect() };
    let result = compose(&parts, composed, input, lane);
    lane.parts = parts;
    match (result, first_error) {
        (Ok(true), _) | (Ok(false), None) => Ok(()),
        (Ok(false), Some(e)) | (Err(e), _) => Err(e),
    }
}

/// Draws `lane` from the layer lanes `parts` as `composed` says, unless it was drawn from them so already; false
/// where no layer laid out.
fn compose(parts: &[HeatmapLane], composed: Composed, input: &HeatmapLaneInput<'_>, lane: &mut HeatmapLane) -> Result<bool, HeatmapError> {
    let laid: Vec<usize> = (0..parts.len()).filter(|i| composed.versions.get(*i).is_some_and(|v| *v != 0)).collect();
    let Some(first) = laid.first().and_then(|i| parts.get(*i)) else {
        lane.composed = None;
        return Ok(false);
    };
    if lane.composed.as_ref() == Some(&composed) {
        return Ok(true);
    }
    let raster = Columns {
        count: first.columns,
        start_px: first.start_px,
        column_px: first.column_px,
    };
    lane.clear(raster, first.rows);
    let place = Place::new(input.axis, input.clock, input.map)?;
    let owner = owners(&place, input, &composed, raster);
    let columns = lane.columns;
    for (c, owner) in owner.iter().enumerate() {
        let Some(part) = owner.and_then(|i| parts.get(i)) else { continue };
        for r in 0..lane.rows {
            if let Some(at) = lane.levels.get_mut(r * columns + c) {
                *at = part.level(c, r);
            }
        }
    }
    let failed = composed.versions.iter().zip(parts).filter(|(v, p)| **v == 0 && p.away.is_none()).count();
    lane.range = laid
        .iter()
        .filter_map(|i| parts.get(*i))
        .map(|p| p.range)
        .reduce(|a, b| a.hull(b, input.floor.levels.span()))
        .unwrap_or(first.range);
    lane.direction = first.direction;
    lane.name.clone_from(&first.name);
    lane.unit.clone_from(&first.unit);
    lane.ticks.clone_from(&first.ticks);
    lane.coords.clone_from(&first.coords);
    let top = laid.last().and_then(|i| parts.get(*i)).map_or(Source::None, |p| p.source);
    lane.source = top;
    lane.blocks = parts.iter().map(|p| p.blocks).sum();
    lane.unread = parts.iter().map(|p| p.unread).sum::<usize>() + failed;
    lane.pending = parts.iter().any(|p| p.pending);
    lane.away = lacking(parts, &owner, raster);
    // a pending part, or one whose data is on another PC, lays out again on the next layout: so does the lane
    lane.composed = (!lane.pending && lane.away.is_none()).then_some(composed);
    Ok(true)
}

/// What the lane lacks of its layers' data: of each layer's stretches, those of the columns it owns.
fn lacking(parts: &[HeatmapLane], owner: &[Option<usize>], raster: Columns) -> Option<Lacking> {
    let why = parts.iter().filter_map(|p| p.away.as_ref()).map(|a| a.why).max()?;
    let mut stretches: Vec<(f64, f64)> = Vec::new();
    for (x, i) in owner.iter().enumerate() {
        let from = raster.start_px + x as f64 * raster.column_px;
        let (mid, to) = (from + raster.column_px / 2.0, from + raster.column_px);
        let away = i.and_then(|i| parts.get(i)?.away.as_ref());
        if !away.is_some_and(|a| a.stretches.iter().any(|s| s.0 <= mid && mid <= s.1)) {
            continue;
        }
        match stretches.last_mut() {
            Some(last) if from <= last.1 + raster.column_px / 2.0 => last.1 = to,
            _ => stretches.push((from, to)),
        }
    }
    Some(Lacking { why, stretches })
}

/// The layer each column of `raster` shows: the one owning its ticks; a column two layers share, the
/// later's.
fn owners(place: &Place<'_>, input: &HeatmapLaneInput<'_>, composed: &Composed, raster: Columns) -> Vec<Option<usize>> {
    let mut owner = vec![None; raster.count];
    let along = |t: Tick| place.along(input.axis, t);
    for (i, owns) in composed.owns.iter().enumerate() {
        for span in owns {
            let (a, b) = (along(span.start()), along(span.end()));
            for at in owner.get_mut(raster.meeting(a, b)).unwrap_or_default() {
                *at = Some(i);
            }
        }
    }
    owner
}
