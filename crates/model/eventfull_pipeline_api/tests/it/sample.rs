//! A pipeline that joins pulses into bursts, as its messages say it.

use eventfull_core::TrackHints;
use eventfull_feed_api::BundleOwned;
use eventfull_look::LookOwned;
use eventfull_pipeline_api::{
    GivesOwned, InputPortOwned, OfferedOwned, OutputPortOwned, PipelineInfoOwned, PipelinesOwned, PlanOwned, PlannedOwned, RequestOwned,
    TakesOwned,
};
use ww_tape::{
    ClockDefOwned, ClockKey, ClockNum, ClockOrigin, ClockRate, ClockResolution, Ends, EventsDef, FullVersionOwned, ItemsOwned, Magnitude,
    TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned,
};
use ww_version::VersionOwned;

/// The hash of the bundle that defines the types.
const HASH: [u8; 8] = [7; 8];

pub fn ty(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: HASH.to_vec(),
        krate: FullVersionOwned {
            crate_id: "pulses".to_owned(),
            version: VersionOwned::new(1, 0, 0),
        },
        path: path.to_owned(),
        wire: None,
    }
}

pub fn info() -> PipelineInfoOwned {
    PipelineInfoOwned {
        id: "bursts".to_owned(),
        label: "Bursts".to_owned(),
        about: "Joins pulses with short pauses.".to_owned(),
        menu: "Test".to_owned(),
        settings: vec![],
        inputs: vec![InputPortOwned {
            name: "pulses".to_owned(),
            label: "Pulses".to_owned(),
            takes: vec![TakesOwned::Events(ty("Pulse"))],
            tracks_min: 1,
            tracks_max: 1,
        }],
        outputs: vec![OutputPortOwned {
            name: "bursts".to_owned(),
            label: "Bursts".to_owned(),
            gives: GivesOwned::Events(ty("Burst")),
            optional: false,
            on: true,
            hints: TrackHints::default(),
            look: Some(LookOwned::line("{pulses} pulses")),
        }],
        ports_by_settings: false,
    }
}

pub fn pipelines() -> PipelinesOwned {
    PipelinesOwned {
        pipelines: vec![info()],
        bundles: vec![BundleOwned { hash: HASH.to_vec(), bytes: vec![1, 2, 3] }],
    }
}

fn track(number: u32, path: &str) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: TrackKey::new(u64::from(number)),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items: ItemsOwned::ShrinkWrap(ty(path)),
        label: path.to_owned(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

pub fn request() -> RequestOwned {
    let clock = ClockDefOwned {
        number: ClockNum::new(1),
        key: ClockKey::new(1),
        rate: ClockRate::new(Magnitude::ONE),
        resolution: ClockResolution::new(Magnitude::ONE),
        origin: ClockOrigin::Free,
        label: "host".to_owned(),
        owner: [0; 32],
    };
    RequestOwned {
        pipeline: "bursts".to_owned(),
        settings: vec![],
        tracks: vec![OfferedOwned { input: 0, def: track(3, "Pulse"), clock, live: false }],
        on: vec![true],
        wait_max: None,
    }
}

pub fn plan() -> PlanOwned {
    PlanOwned {
        tracks: vec![PlannedOwned { output: 0, def: track(1, "Burst") }],
        more: false,
        notes: vec![],
    }
}
