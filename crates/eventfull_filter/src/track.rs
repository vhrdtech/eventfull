//! The result's events track: the input's items that pass, of the input's item type and kind.

use ww_tape::{ClockNum, TrackDefOwned, TrackKey, TrackNum, TrackRepeat};

/// The key of a filter track's identity, its dimensions
/// [derived_dimensions](eventfull_store::describe::derived_dimensions) of the input's.
pub const TRACK_KEY: u64 = 0xf117_e7ed;

/// The definition of the filter of `input`, its result `instance` labelled `label`, as track `number` of the result's
/// run on `clock`. Without a label it is the input's and "filtered".
///
/// Its items and kind are the input's: instants or spans, with flags or none, of the same type.
pub fn events_def(input: &TrackDefOwned, (number, clock): (u32, u32), (instance, label): (u32, Option<&str>)) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: eventfull_store::describe::derived_dimensions(input, "filter", instance),
        items: input.items.clone(),
        label: label.map_or_else(|| format!("{} filtered", input.label), str::to_owned),
        repeat: TrackRepeat::Stream,
        kind: input.kind.clone(),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
