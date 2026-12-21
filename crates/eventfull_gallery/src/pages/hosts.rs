//! The two hosts page (CORE-28): one job traced on two PCs, each run counting its own clock, drawn on one axis
//! through each clock's map to the reference.

use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Ticks};

use super::sampled::{SampledPage, Shown};
use crate::{PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Two hosts' clocks",
        group: "Assembly",
        element: "Clock maps",
        order: 964,
        story: Story {
            problem: "A job runs on two PCs, each tracer counting its own clock: one is off by an offset, the other \
                      drifts. Each run on an axis of its own hides which step waited on which.",
            setup: "A store of CAN frames and a motor's phase on the reference clock, standing for UTC, and two runs \
                    of one job's steps: pc-a's clock offset from the reference, pc-b's 50 ppm slow, each run carrying \
                    its map to the reference.",
            try_it: "Zoom into the gap between pc-a's first step and pc-b's: both lie in the reference's group, each \
                     where its map puts it.",
            solution: "The widget finds each run's route to the view's clock in the store's clock graph and lays its \
                       event lanes out through it, piece by piece of the map; an item in a gap of the map is not drawn.",
        },
        make: || Box::new(SampledPage::new(SampleStore::with_hosts(SEED), SHOWN)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// What the page shows of it.
const SHOWN: Shown = Shown {
    title: "two hosts",
    hint: "pc-a and pc-b on their own clocks, each mapped to the reference",
    clock_name: "reference · 1 ns",
    window: FloatSecs::of(1.4),
    run: Ticks(1_400_000_000),
};
