//! What was clicked, and the menu entries that are for it.

use eventfull_call_api::{CalledFault, ClickedOwned, SPANS_MAX};
use eventfull_module_api::{Element, FitsOwned, ItemTypeOwned, PlaceOwned};
use eventfull_time::{Clock, ClockDefOwned, ClockKey, ClockMap, TickSpan};

use crate::CallOff;

/// Whether an entry with `place` stands in the menu of `clicked`.
///
/// A place or a track of a newer kind fits nothing. A track that states no type of its items fits only an entry for every type.
pub fn fits(place: &PlaceOwned, clicked: &ClickedOwned) -> bool {
    match (place, clicked) {
        (PlaceOwned::Modules, ClickedOwned::Nothing) => true,
        (PlaceOwned::Lane { fits }, ClickedOwned::Lane { track })
        | (PlaceOwned::Selection { fits }, ClickedOwned::Selection { track, .. }) => {
            fits.is_empty() || fits.iter().any(|kind| is_of_kind(track, kind))
        }
        (PlaceOwned::Table { columns: needed }, ClickedOwned::Table { columns, .. }) => {
            needed.iter().all(|column| columns.contains(column))
        }
        (PlaceOwned::Device { api: needed, wire: spoken }, ClickedOwned::Device { api, wire }) => needed == api && spoken.same_line(wire),
        _ => false,
    }
}

fn is_of_kind(track: &FitsOwned, kind: &FitsOwned) -> bool {
    match (track, kind) {
        (FitsOwned::Events { types: has }, FitsOwned::Events { types: any_of }) => {
            any_of.is_empty() || has.first().is_some_and(|has| any_of.iter().any(|one| is_type(has, one)))
        }
        (FitsOwned::Series { elements: has }, FitsOwned::Series { elements: any_of }) => {
            let is_known = |element: &&Element| !matches!(element, Element::Newer(_));
            any_of.is_empty() || has.first().filter(is_known).is_some_and(|has| any_of.contains(has))
        }
        _ => false,
    }
}

/// Whether both are the same type, on one wire line.
fn is_type(has: &ItemTypeOwned, one: &ItemTypeOwned) -> bool {
    has.crate_id == one.crate_id && has.path == one.path && has.wire.same_line(&one.wire)
}

/// What is selected in a lane of `track`: `spans` on its clock `clock`, brought to the `reference` clock of the project by `map`.
/// A lane that is on the reference clock itself needs no map.
///
/// The spans are rounded outward, so nothing selected is left out.
///
/// # Errors
///
/// More than [SPANS_MAX] spans, no map between the two clocks, a part of a span that the map does not cover, or a reference clock
/// that counts no time.
pub fn selection(
    track: FitsOwned,
    spans: &[TickSpan],
    clock: ClockKey,
    reference: &Clock,
    map: Option<&ClockMap>,
) -> Result<ClickedOwned, CallOff> {
    if spans.len() > SPANS_MAX {
        return Err(CalledFault::Spans { has: spans.len() }.into());
    }
    let spans = if clock == reference.key() {
        spans.to_vec()
    } else {
        let map = map.filter(|map| map.from() == clock && map.to() == reference.key()).ok_or(CallOff::NoMap)?;
        let mapped = |span: &TickSpan| {
            let image = map.image(*span);
            // a smaller selection than the person sees would be a wrong one
            image.hull.filter(|_| image.unmapped.is_empty()).ok_or(CallOff::NoMap)
        };
        spans.iter().map(mapped).collect::<Result<_, _>>()?
    };
    let clock = ClockDefOwned::try_from(reference).map_err(CalledFault::Clock)?;
    Ok(ClickedOwned::Selection { track, clock, spans })
}
