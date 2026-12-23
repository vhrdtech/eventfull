//! The inspector page (TL-328): a track's window with its six sections, opened on tracks of each kind.

use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Ticks};

use super::sampled::{SampledPage, Shown};
use crate::{PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Inspector",
        group: "Assembly",
        element: "Inspector",
        order: 961,
        story: Story {
            problem: "What a track holds, what its items mean, how it lies in the file and what it was made from stand \
                      in different places, and a person who wonders about a value has to know where to look.",
            setup: "A store of CAN frames, a motor's phase and the bursts found in a microphone's sound. The window of \
                    the bursts is open at their type.",
            try_it: "Open another track's window with a button above the timeline and lay the two side by side. Walk \
                     the sections with the up and down arrows. In Type, switch to ww_self, click a number to go to its \
                     entry and a field for its text. Escape closes the window.",
            solution: "Each track has a window of its own with the same six sections, each saying one fact while closed. \
                       Names, texts and units come from the definition saved in the file. A section reads the store \
                       only while it is open, and never holds up a frame.",
        },
        make: || {
            Box::new(SampledPage::new(SampleStore::with_bursts(SEED), SHOWN).inspecting(|s| {
                let [frames, _, phase] = s.tracks;
                let bursts = s.more.last().map(|t| ("Bursts", *t));
                bursts.into_iter().chain([("CAN frames", frames), ("Phase", phase)]).collect()
            }))
        },
    }
}

/// The seed of the sample store.
const SEED: u64 = 19;
/// What the page shows of it.
const SHOWN: Shown = Shown {
    title: "inspector",
    hint: "a window per track: its type here, the other sections in the rail",
    clock_name: "host · 1 ns",
    window: FloatSecs::of(2.0),
    run: Ticks(2_000_000_000),
};
