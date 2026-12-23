//! Headless UI tests of the timeline painters, driven through egui_kittest (wgpu render on a CPU rasteriser).
//!
//! The painters draw with egui's painter, so their shapes are not in the AccessKit tree. What the tests observe:
//! the layouts the view model hands the painters, pixels read back from the rendered frame, and image snapshots.
//! After an intended visual change: `just snapshots` and commit the PNG files under `tests/snapshots/`.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod apart;
mod applies;
mod clips;
mod comment_panel;
mod comments;
mod compare;
mod edge_pan;
mod edit;
mod expected;
mod folds;
mod follow_style;
mod grid_follow;
mod head_facts;
mod head_grid;
mod head_strip;
mod head_tools;
mod heatmap;
mod held_ring;
mod histogram;
mod host_bar;
mod host_lanes;
mod host_menus;
mod hosts;
mod hover;
mod info;
mod jump;
mod lane_fold;
mod lane_glyph;
mod lane_menu;
mod lane_range;
mod layer_clocks;
mod layers_list;
mod lineage;
mod live;
mod media;
mod organize;
mod pair;
mod project_colours;
mod resize;
mod rows;
mod ruler;
mod run_decoders;
mod run_end;
mod selection;
mod selection_move;
mod settings;
mod shapes;
mod sources;
mod status;
mod tape;
mod theme;
mod transport;
mod unsaved;
mod value_scale;
mod view_lanes;
mod widget;
mod window;
mod xy;

pub use eventfull_headless::cpu_harness;

use eventfull_testalloc as alloc;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// Steps `h` until the glide of the window `view` gives (TL-60) has arrived: a jump glides over the theme's
/// `Motion::glide`.
///
/// # Panics
///
/// The glide goes on past 60 frames.
pub(crate) fn glided<S>(h: &mut egui_kittest::Harness<'_, S>, view: impl Fn(&S) -> &eventfull_view::ViewState) {
    for _ in 0..60 {
        if !view(h.state()).gliding() {
            return;
        }
        h.step();
    }
    panic!("the glide did not arrive in 60 frames");
}
