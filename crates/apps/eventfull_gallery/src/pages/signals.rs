//! The digital signals pages (TL-394): a simulated design's signals as the widget lays them out by itself, and some of them
//! picked into lanes of the page's own.

use eventfull_samples::SampleError;
use eventfull_samples::logic::{self, CYCLE, CYCLES, signal};
use eventfull_samples::store::SampleStore;
use eventfull_signal_view::{Radix, ValueStyle};
use eventfull_time::{FloatSecs, Ticks};
use eventfull_timeline::signals::{SignalLane, SignalSource};

use super::sampled::{SampledPage, Shown};
use crate::{PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Digital signals",
        group: "Assembly",
        element: "Signal lane",
        order: 977,
        story: Story {
            problem: "A simulation or a logic capture has hundreds of signals, and most of the time each is 0, 1 or a bus \
                      value. The one that is undriven or unknown for half a cycle is the fault, and zoomed out it is \
                      far thinner than a pixel.",
            setup: "A core reads words from a flash over a serial bus for 2,000 clock cycles, kept as one bank of 13 \
                    signals in three scopes: the data bus is Z and turns around through X, sda is pulled up weakly, \
                    spare is never driven, enable was lost for 100 cycles and irq is X once, at 1.3 s.",
            try_it: "Look at irq over the whole run: its mark stands at 1.3 s. Zoom in there until single levels show. \
                     Click the head of \"flash\": the scope folds into one strip that says where something changes or is \
                     unknown. Rest on a signal for its state, and press ] and [ to go from change to change.",
            solution: "Every bank gets its lanes by itself, a group for each scope. A lane asks each signal for what it \
                       did per column, answered from summaries, so a column with any Z or X says so at every zoom, and a \
                       frame draws a bounded number of shapes.",
        },
        make: || Box::new(SampledPage::new(design(), SHOWN).without_tracks(|s| s.tracks.to_vec())),
    }
}

inventory::submit! {
    PageEntry {
        name: "Signals an app picked",
        group: "Assembly",
        element: "Signal lane",
        order: 978,
        story: Story {
            problem: "Reading a serial bus needs its four wires under each other, in the order of the protocol, not in \
                      the order the design declares them, and one lane for each takes too much room.",
            setup: "The design of the page \"Digital signals\". The page puts the select line, the clock and both data \
                    lines of the flash in one lane, \"Flash bus\", in a group of its own, and the address in decimal in \
                    a second one.",
            try_it: "Move the cursor over a read: the four wires each name their level there. Fold \"Read by hand\". In \
                     the bank's own group the picked signals are gone, the others stay.",
            solution: "An app builds a SignalLane from the signals it picks, of any banks or series of bits, and \
                       registers it as a view lane. The widget leaves those signals out of the bank's own lanes.",
        },
        make: || Box::new(SampledPage::new(design(), PICKED).without_tracks(|s| s.tracks.to_vec()).with_signals(picked)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 31;
/// The design's run.
const RUN: Ticks = Ticks(CYCLE * CYCLES);
/// The group of the lanes the second page picks.
const BY_HAND: &str = "Read by hand";

const SHOWN: Shown = Shown {
    title: "digital signals",
    hint: "a core reading a flash, 13 signals of one bank",
    clock_name: "host · 1 ns",
    window: FloatSecs::of(2.0),
    run: RUN,
};
const PICKED: Shown = Shown {
    title: "signals an app picked",
    hint: "the flash's wires in one lane, the address in decimal",
    clock_name: "host · 1 ns",
    window: FloatSecs::of(0.15),
    run: RUN,
};

/// A sample store with the design's run.
fn design() -> Result<SampleStore, SampleError> {
    let sample = SampleStore::new(SEED)?;
    logic::write(&sample.store)?;
    Ok(sample)
}

/// The lanes the second page registers, each with its id.
fn picked() -> Vec<(&'static str, SignalLane)> {
    let of = |number| SignalSource::bank(eventfull_store::describe::track_def_id(&logic::def(1)), number);
    let plain = ValueStyle::default;
    let bus = SignalLane::new("Flash bus")
        .with("cs_n", of(signal::CS_N), plain())
        .with("sck", of(signal::SCK), plain())
        .with("mosi", of(signal::MOSI), plain())
        .with("miso", of(signal::MISO), plain())
        .in_scope([BY_HAND]);
    let address = SignalLane::new("Address")
        .with("addr", of(signal::ADDR), ValueStyle { radix: Radix::Unsigned, ..plain() })
        .in_scope([BY_HAND]);
    vec![("gallery.flash_bus", bus), ("gallery.address", address)]
}
