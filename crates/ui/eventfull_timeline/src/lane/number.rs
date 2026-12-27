//! The lane of one number in the items of an events track (TRK-9): a graph, read from the items of the track that holds it.

use core::slice;
use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{FieldFacts, LaneTrack, Store};
use eventfull_time::{ClockMap, TickSpan};
use eventfull_view::decode::LayerDecoders;
use eventfull_view::events::{EventLayer, EventLayers};
use eventfull_view::series::{Between, Channels, DisplayUnit, ItemNumbers, RangeRule, SeriesLaneInput, ValueAxisState, layout_items_into};
use eventfull_view::{LaneMap, TimeAxis};

use super::layout::{Common, LaneAsk, LaneBody, LayerBins, around_damage, run_end};
use super::reads::{LaneError, Readers, StateReads};

/// Lays out the graph of the number `field`, `across_px` thick, into `body`, what was read of it kept in `bins`: on the
/// range `value` where it shares one, the run a person peeks at alone where they do. What a property or a state last told
/// holds until it tells the next, up to where the run is; a stream's numbers are joined by a line.
pub(super) fn lay_out_number(
    store: &Store,
    readers: &mut Readers,
    (c, axis, map): (&Common<'_>, &TimeAxis, Result<Option<&Arc<ClockMap>>, LaneError>),
    (field, across_px, ask): (&FieldFacts, f64, &LaneAsk),
    (value, body, bins): (Option<&ValueAxisState>, &mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>),
) -> Result<(), LaneError> {
    let facts = field.stored();
    let described = readers.described(store, facts.run)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let held = described.track_by_id(facts.id).is_some_and(|d| d.repeat.state().is_some());
    if !matches!(body, LaneBody::Series(_)) {
        *body = LaneBody::Series(Box::default());
    }
    let LaneBody::Series(lane) = body else {
        unreachable!("set to a series lane above")
    };
    // the cursor and the pointer's tick count the view's clock, which a lane on a clock of its own cannot read
    let main = core::ptr::eq(axis, c.main);
    let peeked = peeked(c, ask, field);
    let label = c.tracks.get(ask.track).map_or(facts.label.as_str(), |f| f.label.as_str());
    let look = c.frame.decoders.0.series_look(label);
    let own = ValueAxisState {
        auto: ask.auto,
        symmetric: ask.symmetric,
        with_zero: ask.with_zero,
        ..look.as_ref().map_or_else(|| c.value.clone(), |l| l.value.clone())
    };
    let input = SeriesLaneInput {
        budget: c.series,
        digits: ask.digits,
        digits_from: ask.digits_from,
        readout: ask.readout,
        width: ask.width,
        // a run alone holds its last number no further than its writer said
        end: peeked.map_or_else(|| run_end(readers, c, (facts, main)), |run| readers.written_to(facts, run)),
        axis,
        clock,
        map: map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock }),
        orientation: c.frame.orientation,
        across_px,
        channels: Channels::Overlay,
        unit: look.as_ref().map_or(DisplayUnit::default(), |l| DisplayUnit::new(&l.unit, l.kind)),
        names: &[],
        value: value.unwrap_or(&own),
        cursor: c.frame.cursor.filter(|_| main),
        hover: c.frame.pointed.filter(|(t, _)| main && *t == ask.track).map(|(_, tick)| tick),
        wrap: None,
    };
    let decoders = &c.frame.decoders.0;
    let draws = (if held { Between::Held } else { Between::Line }, ask.follow);
    if let Some(run) = peeked {
        let reads = readers.pinned_reads(store, facts, run)?;
        let layer = EventLayer::placed(reads, readers.peek_place(facts, run), i64::MIN, None)?;
        let (holes, unknown) = readers.gaps_of_run(store, facts, run);
        let decoder = readers.choose(store, (run, facts.id), decoders)?;
        let kept = bins.entry(ask.track).or_default();
        kept.sync(core::iter::once(run), (decoders, ask.digits, false));
        let numbers = numbers_of(field, EventLayers::Many(slice::from_ref(&layer)), LayerDecoders::One(&decoder), draws, &unknown);
        layout_items_into(&numbers, &input, &mut kept.number, lane)?;
        lane.mark_holes(&holes, &input);
        lane.hide_moving_dots(c.frame.moved_px);
        return Ok(());
    }
    around_damage(readers, facts.lane(), |readers| {
        let chosen = readers.decoders(store, facts, (decoders, ask.digits))?;
        let kept = bins.entry(ask.track).or_default();
        kept.sync(readers.layer_runs(facts), (decoders, ask.digits, false));
        let StateReads { layers: items, holes, unknown } = readers.state_reads(store, facts)?;
        let numbers = numbers_of(field, EventLayers::Many(items), LayerDecoders::Each(&chosen), draws, unknown);
        layout_items_into(&numbers, &input, &mut kept.number, lane)?;
        lane.mark_holes(holes, &input);
        lane.hide_moving_dots(c.frame.moved_px);
        Ok(())
    })
}

/// The number `field` of `items`, decoded by `decoders`, drawn between two items and ranged as `draws` says, and
/// `unknown` in its gaps.
fn numbers_of<'a, 'r>(
    field: &'a FieldFacts,
    items: EventLayers<'a, 'r>,
    decoders: LayerDecoders<'a>,
    draws: (Between, RangeRule),
    unknown: &'a [TickSpan],
) -> ItemNumbers<'a, 'r> {
    let (between, rule) = draws;
    ItemNumbers { items, decoders, path: &field.path, between, unknown, rule }
}

/// The run whose items alone the lane of `ask` shows: its own, or the one shown in place of the track's top layer.
fn peeked(c: &Common<'_>, ask: &LaneAsk, field: &FieldFacts) -> Option<RunId> {
    let instead = || c.frame.instead.iter().find(|(t, _)| *t == ask.track || *t == field.of).map(|(_, run)| *run);
    ask.track.run.or_else(instead)
}
