//! eventfull_gallery's tests: one binary, a module per part.

mod cut;
mod events;
mod live;
mod lock;
mod marks;
mod media;
mod overlay;
mod packets;
mod pages;
mod panel;
mod rows;
mod ruler;
mod saved;
mod scale;
mod series;
mod snapshots;
mod trace;
mod view_model;
mod viewer;
mod window;

use egui::vec2;
use egui_kittest::Harness;
use eventfull_gallery::{Gallery, Settings};

/// The gallery's default window size.
pub const WINDOW: egui::Vec2 = vec2(1280.0, 860.0);

/// A gallery in a harness the size of its window, showing `settings`, its pages without the times they measured
/// (a snapshot is the same on every run).
pub fn gallery(settings: Settings) -> Harness<'static, Gallery> {
    let (builder, render_state) = eventfull_headless::gpu_harness();
    builder
        .with_size(WINDOW)
        .build_ui_state(|ui, g: &mut Gallery| g.ui(ui, None), Gallery::new(settings, Some(render_state)).without_timings())
}
