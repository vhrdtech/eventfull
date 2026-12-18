//! A heat-map lane over the layers of a grid track (TL-255): each layer's run laid out as a lane of its own, the lane
//! drawn from each over the ticks its layer owns, its levels' range spanning every layer's.

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::{Tick, TickSpan};

use super::{HeatmapError, HeatmapLane, HeatmapLaneInput, LevelRange, Source, layout_into};
use crate::lane_map::Place;

/// One layer of a heat-map lane drawn over several: the chain holding its run's grid and the ticks it owns.
pub struct HeatmapLayer<'a, P: PieceSources> {
    /// The chain holding the layer's run's grid track.
    pub chain: &'a ChainReader<P>,
    /// The ticks of the track's clock the layer owns, those no layer above it holds, in order.
    pub owns: &'a [TickSpan],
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
        return layout_into(one.chain, track, input, lane);
    }
    lane.kept = None;
    let mut parts = std::mem::take(&mut lane.parts);
    parts.resize_with(layers.len(), HeatmapLane::default);
    let mut first_error = None;
    let mut versions = Vec::with_capacity(layers.len());
    for (layer, part) in layers.iter().zip(parts.iter_mut()) {
        match layout_into(layer.chain, track, input, part) {
            Ok(()) => versions.push(part.version),
            Err(e) => {
                versions.push(0);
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
    lane.clear(first.columns, first.rows);
    let place = Place::new(input.axis, input.clock, input.map)?;
    let owner = owners(&place, input, &composed, lane.columns);
    let columns = lane.columns;
    for (c, owner) in owner.iter().enumerate() {
        let Some(part) = owner.and_then(|i| parts.get(i)) else { continue };
        for r in 0..lane.rows {
            if let Some(at) = lane.levels.get_mut(r * columns + c) {
                *at = part.level(c, r);
            }
        }
    }
    let failed = composed.versions.iter().filter(|v| **v == 0).count();
    lane.range = laid
        .iter()
        .filter_map(|i| parts.get(*i))
        .map(|p| p.range)
        .reduce(LevelRange::hull)
        .unwrap_or(first.range);
    lane.name.clone_from(&first.name);
    lane.unit.clone_from(&first.unit);
    lane.ticks.clone_from(&first.ticks);
    lane.coords.clone_from(&first.coords);
    let top = laid.last().and_then(|i| parts.get(*i)).map_or(Source::None, |p| p.source);
    lane.source = top;
    lane.blocks = parts.iter().map(|p| p.blocks).sum();
    lane.unread = parts.iter().map(|p| p.unread).sum::<usize>() + failed;
    lane.pending = parts.iter().any(|p| p.pending);
    // a pending part lays out again on the next layout: so does the lane
    lane.composed = (!lane.pending).then_some(composed);
    Ok(true)
}

/// The layer each of `columns` columns of the lane shows: the one owning its ticks; a column two layers share, the
/// later's.
fn owners(place: &Place<'_>, input: &HeatmapLaneInput<'_>, composed: &Composed, columns: usize) -> Vec<Option<usize>> {
    let mut owner = vec![None; columns];
    let along = |t: Tick| place.along(input.axis, t);
    for (i, owns) in composed.owns.iter().enumerate() {
        for span in owns {
            let (a, b) = (along(span.start()), along(span.end()));
            #[expect(clippy::cast_precision_loss, reason = "columns of a raster, a few thousand")]
            let width = columns as f64;
            if a.is_nan() || b.is_nan() || b <= 0.0 || a >= width {
                continue;
            }
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to the raster")]
            let (from, to) = (a.max(0.0).floor() as usize, (b.ceil().min(width) as usize).max(a.max(0.0).floor() as usize + 1));
            for at in owner.get_mut(from..to.min(columns)).unwrap_or_default() {
                *at = Some(i);
            }
        }
    }
    owner
}
