//! A selection turned from items into a range and back on the layout, which reads the items' times (IX-2).
//! The spans of the items a comment is anchored to are read here too (MRK-5).

use std::sync::Arc;

use eventfull_core::{ItemRef, TrackId};

use eventfull_store::{LayerPlace, Missed, Store, StoreError, TrackFacts, TrackShape, Tracks};
use eventfull_time::{ClockKey, TickSpan};
use eventfull_view::events::EventLayers;
use eventfull_view::jump::StepClock;
use eventfull_view::{MomentSpan, Selection, SelectionError};

use crate::lane::reads::{LaneError, Readers};
use crate::lane::routes::Routes;

/// The form a selection is to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConvertTo {
    /// Its items become a range over their tracks.
    Range,
    /// Its range becomes the items starting in it.
    Items,
}

/// A selection to turn into another form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConvertAsk {
    /// The selection as it was asked.
    pub from: Selection,
    /// What it is to become.
    pub to: ConvertTo,
}

/// A conversion the layout did.
#[derive(Debug, Clone)]
pub(crate) struct Converted {
    /// What was asked.
    pub ask: ConvertAsk,
    /// The selection it became, or why it did not.
    pub result: Result<Selection, SelectionError>,
}

/// Whether `e` lacks bytes of another PC, or a run that is not open does, by `opened`.
fn lacks(e: &Arc<dyn core::error::Error + Send + Sync>, opened: Option<Missed>) -> bool {
    e.downcast_ref::<LaneError>().is_some_and(|e| e.away(opened).is_some())
}

/// A track's read failure as a selection's.
fn read(track: TrackId) -> impl FnOnce(LaneError) -> SelectionError {
    move |e| SelectionError::Read(track, Arc::new(e))
}

/// The span of `item` as `layers` show it; none where they do not.
fn span_of(layers: EventLayers<'_, '_>, item: &ItemRef) -> Result<Option<TickSpan>, StoreError> {
    match layers.ordinal_of(item.run, item.ordinal)? {
        Some(o) => eventfull_view::span_of(layers, o),
        None => Ok(None),
    }
}

/// The clock of `facts`' track as the reference clock `main` sees it: the same, or through a map; none without one.
fn clock_of((tracks, routes): (&Tracks, &mut Routes), facts: &TrackFacts, main: ClockKey) -> Option<StepClock<'static>> {
    if facts.clock == main {
        return Some(StepClock::Same);
    }
    let map = routes.get(tracks.clock_graph(), facts.run, facts.clock, main).ok()??;
    Some(StepClock::Mapped(LayerPlace::new(Arc::clone(map))))
}

/// Does what `ask` asks over `tracks` on the reference clock `main`, unless `done` already answers it.
pub(crate) fn convert(
    store: &Store,
    (readers, tracks, routes): (&mut Readers, &Tracks, &mut Routes),
    (ask, main): (Option<&ConvertAsk>, ClockKey),
    done: &mut Option<Converted>,
) {
    let Some(ask) = ask else {
        *done = None;
        return;
    };
    if done.as_ref().is_some_and(|d| d.ask == *ask) {
        return;
    }
    let result = match ask.to {
        ConvertTo::Range => ask.from.items_as_range_moments(|item| {
            let facts = tracks.stored_parts(item.track).next().ok_or(SelectionError::Unknown(*item))?;
            let other = SelectionError::OtherClock(item.track);
            let Some(clock) = clock_of((tracks, routes), facts, main) else {
                return Err(other);
            };
            if !matches!(facts.kind, TrackShape::Events { .. }) {
                return Err(SelectionError::Unknown(*item));
            }
            let layers = EventLayers::Many(readers.reads(store, facts).map_err(read(item.track))?);
            let span = span_of(layers, item)
                .map_err(|e| read(item.track)(LaneError::Store(e)))?
                .ok_or(SelectionError::Unknown(*item))?;
            // an end the track's map does not reach has no place on the view's clock
            let ends = clock.moment_on_view(span.start().0).zip(clock.moment_on_view(span.end().0));
            ends.and_then(|(a, b)| MomentSpan::new(a, b)).ok_or(other)
        }),
        ConvertTo::Items => {
            // a range over every track passes over tracks on other clocks; one naming such a track is refused
            let every = ask.from.tracks().is_none();
            let ids = tracks.stored_tracks().map(|f| f.id);
            ask.from.range_as_items_moments(ids, |track, span, room| {
                let Some(facts) = tracks.stored_parts(track).next().filter(|f| matches!(f.kind, TrackShape::Events { .. })) else {
                    return Ok(Vec::new());
                };
                let Some(clock) = clock_of((tracks, routes), facts, main) else {
                    return if every {
                        Ok(Vec::new())
                    } else {
                        Err(SelectionError::OtherClock(track))
                    };
                };
                let Some(span) = clock.lane_span(span) else { return Ok(Vec::new()) };
                let layers = readers.reads(store, facts).map_err(read(track))?;
                let layers = EventLayers::Many(layers);
                let failed = |e| read(track)(LaneError::Store(e));
                let ordinals = eventfull_view::items_in(layers, span, room)
                    .map_err(failed)?
                    .ok_or(SelectionError::TooManyItems { max: eventfull_view::SELECTION_ITEMS_MAX })?;
                let items = layers.items(&ordinals).map_err(failed)?;
                Ok(items.into_iter().map(|(run, ordinal)| ItemRef { run, track, ordinal }).collect())
            })
        }
    };
    // items on another PC are asked for: the selection stays as it is until they come
    if matches!(&result, Err(SelectionError::Read(_, e)) if lacks(e, readers.away())) {
        *done = None;
        return;
    }
    *done = Some(Converted { ask: ask.clone(), result });
}

/// Reads the span of each of `items` on its track's clock into `done`, unless `done` already answers them: what a
/// comment's anchors on items are placed by (MRK-5). An item of a track that is no events track, or that does not
/// read, has none.
pub(crate) fn item_spans(
    store: &Store,
    (readers, tracks): (&mut Readers, &Tracks),
    items: &[ItemRef],
    done: &mut Vec<(ItemRef, Option<TickSpan>)>,
) {
    if done.len() == items.len() && done.iter().zip(items).all(|((d, _), i)| d == i) {
        return;
    }
    done.clear();
    for item in items {
        let span = tracks
            .stored(item.track)
            .filter(|f| matches!(f.kind, TrackShape::Events { .. }))
            .and_then(|facts| readers.reads(store, facts).ok())
            .and_then(|layers| span_of(EventLayers::Many(layers), item).ok().flatten());
        done.push((*item, span));
    }
}
