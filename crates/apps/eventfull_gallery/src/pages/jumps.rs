//! The jumps page (TL-297): a lane of every kind over one store, for the steps along a lane from item to item.

use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Ticks};

use super::sampled::{SampledPage, Shown};
use crate::{PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Jumps on every lane kind",
        group: "Assembly",
        element: "Jumps",
        order: 963,
        story: Story {
            problem: "A person walks a track item by item: each frame, each change of a state, where a span begins and \
                      ends, where a sound comes back after a gap. Lanes of different kinds, and lanes counting another \
                      clock, have to step alike.",
            setup: "One lane of each kind: events (can0), a state (machine.mode), spans (job.steps, one within another), \
                    series (motor.phase, and tank.level with a gap from 0.6 s to 1.2 s), a heat map (mic0's \
                    spectrogram), a camera's frames and sound on a clock mapped to this one (cam0), and dev0 on a clock \
                    of its own.",
            try_it: "Point at a lane and press ] and [, or the chevrons near its ends: the cursor goes to the next and \
                     the previous item. Click somewhere first to start from there. Zoom in on motor.phase until its \
                     samples show as dots, and step again.",
            solution: "A step counts from the cursor, or from the view's middle while the cursor is out of view, and the \
                       view moves only when the item lies outside it. Events and states stop at each start, spans at \
                       starts and ends, series and heat maps at each sample or column once they are 6 points apart, at \
                       round times on a sample before that, and always at the edges of a gap.",
        },
        make: || Box::new(SampledPage::new(SampleStore::with_every_kind(SEED), SHOWN)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// What the page shows of it.
const SHOWN: Shown = Shown {
    title: "every lane kind",
    hint: "point at a lane: ] steps to its next item, [ to the previous one",
    clock_name: "host · 1 ns",
    window: FloatSecs::of(1.0),
    run: Ticks(2_000_000_000),
};
