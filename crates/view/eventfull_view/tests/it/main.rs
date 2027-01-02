//! eventfull_view's tests: one binary, a module per part.

mod apart;
mod arrange;
mod bars;
mod bins;
mod clips;
mod clock_names;
mod coarse;
mod colour;
mod commands;
mod comments;
mod complex;
mod contents;
mod context;
mod decode;
mod dropped;
mod edit;
mod event_allocs;
mod event_chunks;
mod event_icons;
mod event_layers;
mod events;
mod events_through;
mod evolution;
mod filter;
mod fine;
mod fine_clock;
mod folds;
mod follow;
mod frames;
mod frames_through;
mod graphs;
mod heatmap;
mod heatmap_counts;
mod heatmap_levels;
mod histogram;
mod histogram_track;
mod holes;
mod host;
mod icons;
mod icons_through;
mod input;
mod inspect_overview;
mod inspect_time;
mod intents;
mod jump;
mod known_types;
mod lanes;
mod layout;
mod link_maps;
mod made_from;
mod media;
mod orientation_icons;
mod overlay;
mod overlay_styles;
mod overlays;
mod overview;
mod packets;
mod placement;
mod range_reads;
mod readout;
mod reorder;
mod rows;
mod ruler;
mod run_look;
mod running;
mod selection;
mod series;
mod series_allocs;
mod series_bits;
mod series_layers;
mod series_lengths;
mod series_rows;
mod series_runs;
mod series_steady;
mod series_through;
mod series_wrap;
mod settings;
mod shape;
mod shown;
mod slow_play;
mod snap;
mod sources;
mod states;
mod status;
mod storage;
mod table;
mod tape;
mod transport;
mod trim;
mod type_tree;
mod unrecorded;
mod window;
mod xy;
mod xy_grid;

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan};
use eventfull_view::{ViewState, Window};
use exact_units::Magnitude;

use eventfull_testalloc as alloc;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// The 1 ns host clock every view here counts.
pub(crate) fn ns() -> Clock {
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "host".to_owned()).expect("valid")
}

pub(crate) fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A view on [ns] showing `start_s` for `span_s` seconds after tick 0.
pub(crate) fn view(start_s: f64, span_s: f64) -> ViewState {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("valid window");
    ViewState::new(ns(), w).expect("same clock")
}

pub fn item(track: u64, ordinal: u64) -> ItemRef {
    ItemRef {
        run: RunId { record: [7; 16], nonce: 0 },
        track: TrackId(track),
        ordinal,
    }
}

pub fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
}
