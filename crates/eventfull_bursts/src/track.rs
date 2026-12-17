//! The result's events track: a span per burst, its [Burst](eventfull_core::Burst) the item.

use eventfull_core::{BURST_PATH, EventsDef, ItemsOwned};
use ww_tape::{ClockNum, DimensionOwned, Ends, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

/// The key of a bursts track's identity, its dimensions the input's label and the producer.
pub const TRACK_KEY: u64 = 0xb0a5_7c1e;

/// The definition of the bursts of `input` as track `number` of the result's run on its clock `clock`.
pub fn events_def(input: &TrackDefOwned, number: u32, clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey(TRACK_KEY),
        clock: ClockNum::new(clock),
        dimensions: vec![
            DimensionOwned { name: "input".into(), value: input.label.clone() },
            DimensionOwned { name: "producer".into(), value: "bursts".into() },
        ],
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(BURST_PATH)),
        label: format!("{} bursts", input.label),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
