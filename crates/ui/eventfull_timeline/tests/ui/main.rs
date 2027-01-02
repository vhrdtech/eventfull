//! Headless UI tests of the timeline painters, driven through egui_kittest (wgpu render on a CPU rasteriser).
//!
//! The painters draw with egui's painter, so their shapes are not in the AccessKit tree. What the tests observe:
//! the layouts the view model hands the painters, pixels read back from the rendered frame, and image snapshots.
//! After an intended visual change: `just snapshots` and commit the PNG files under `tests/snapshots/`.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod absence;
mod apart;
mod applies;
mod calm_focus;
mod card;
mod clips;
mod comment_panel;
mod comments;
mod compare;
mod edge_pan;
mod edit;
mod expected;
mod facts_beside;
mod filter;
mod fine_clock;
mod fine_signals;
mod folds;
mod follow_style;
mod graphs;
mod grid_follow;
mod head_facts;
mod head_grid;
mod head_strip;
mod head_tools;
mod heatmap;
mod held_ring;
mod hidden;
mod histogram;
mod host_bar;
mod host_lanes;
mod host_menus;
mod hosts;
mod hover;
mod info;
mod inspector;
mod inspector_contents;
mod jump;
mod keep;
mod lane_fold;
mod lane_glyph;
mod lane_menu;
mod lane_range;
mod lane_reader;
mod late;
mod layer_clocks;
mod layers_list;
mod lineage;
mod live;
mod live_steady;
mod marks;
mod media;
mod moved;
mod no_data;
mod organize;
mod orientation;
mod orientation_card;
mod own_clock;
mod pair;
mod pinned;
mod project_colours;
mod remote;
mod resize;
mod rows;
mod rows_note;
mod ruler;
mod run_decoders;
mod run_end;
mod run_look;
mod selection;
mod selection_move;
mod settings;
mod shapes;
mod shown;
mod signals;
mod small;
mod sources;
mod status;
mod tape;
mod theme;
mod things;
mod torch;
mod trace_panel;
mod transport;
mod under;
mod unsaved;
mod value_scale;
mod view_lanes;
mod widget;
mod window;
mod window_path;
mod xy;
mod xy_long;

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

/// Calls `see` with every shape of `h`'s last frame, groups taken apart.
fn each_shape<S>(h: &egui_kittest::Harness<'_, S>, see: &mut dyn FnMut(&egui::Shape)) {
    fn walk(shape: &egui::Shape, see: &mut dyn FnMut(&egui::Shape)) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, see)),
            shape => see(shape),
        }
    }
    for clipped in &h.output().shapes {
        walk(&clipped.shape, see);
    }
}

/// The rectangles `h`'s last frame filled with `ink`.
pub(crate) fn fills_in<S>(h: &egui_kittest::Harness<'_, S>, ink: egui::Color32) -> Vec<egui::Rect> {
    let mut out = Vec::new();
    each_shape(h, &mut |shape| {
        if let egui::Shape::Rect(r) = shape
            && r.fill == ink
        {
            out.push(r.rect);
        }
    });
    out
}

/// The texts of `h`'s last frame that have a part written in `ink`.
pub(crate) fn texts_in<S>(h: &egui_kittest::Harness<'_, S>, ink: egui::Color32) -> Vec<String> {
    let mut out = Vec::new();
    each_shape(h, &mut |shape| {
        let egui::Shape::Text(t) = shape else { return };
        let own = |c: egui::Color32| if c == egui::Color32::PLACEHOLDER { t.fallback_color } else { c };
        let mut inks = t.galley.job.sections.iter().map(|s| t.override_text_color.unwrap_or(own(s.format.color)));
        if inks.any(|c| c == ink) {
            out.push(t.galley.text().to_owned());
        }
    });
    out
}

/// The texts of `h`'s last frame whose middle lies in `area`, each as drawn.
pub(crate) fn texts_at<S>(h: &egui_kittest::Harness<'_, S>, area: egui::Rect) -> Vec<String> {
    let mut out = Vec::new();
    each_shape(h, &mut |shape| {
        if let egui::Shape::Text(t) = shape
            && area.contains(t.pos + t.galley.size() / 2.0)
        {
            out.push(t.galley.text().to_owned());
        }
    });
    out
}
