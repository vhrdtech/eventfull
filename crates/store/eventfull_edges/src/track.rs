//! The result's events track: an instant per edge, its [Edge](crate::Edge) the item.

use eventfull_core::{EventsDef, ItemsOwned};
use ww_tape::{ClockNum, Ends, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

use crate::edge::edge_type;

/// The key of an edges track's identity, its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's.
pub const TRACK_KEY: u64 = 0xed6e_5000;

/// The definition of the edges of `input` as track `number` of the result's run on its clock `clock`, the result
/// `instance` of that input.
pub fn events_def(input: &TrackDefOwned, number: u32, clock: u32, instance: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: eventfull_store::describe::derived_dimensions(input, "edges", instance),
        items: ItemsOwned::ShrinkWrap(edge_type()),
        label: format!("{} edges", input.label),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
