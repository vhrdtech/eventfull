//! The result's events track: the input's items that pass, of the input's item type and kind.

use ww_tape::{ClockNum, TrackDefOwned, TrackKey, TrackNum, TrackRepeat};

/// The key of a filter track's identity, its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's.
pub const TRACK_KEY: u64 = 0xf117_e7ed;

/// The definition of the filter of `input`, its result `instance`, as track `number` of the result's run on `clock`.
///
/// Its items and kind are the input's: instants or spans, with flags or none, of the same type.
pub fn events_def(input: &TrackDefOwned, number: u32, clock: u32, instance: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: eventfull_store::describe::derived_dimensions(input, "filter", instance),
        items: input.items.clone(),
        label: format!("{} filtered", input.label),
        repeat: TrackRepeat::Stream,
        kind: input.kind.clone(),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
