//! What the element pages' tests share: labels by their start, panel windows from status lines, drags and the wheel.

use egui::{Modifiers, Pos2, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::Orientation;

pub type H = egui_kittest::Harness<'static, eventfull_gallery::Gallery>;

/// The first label whose text starts with `start`.
pub fn label(h: &H, start: &str) -> Option<String> {
    h.query_all_by_label_contains(start)
        .filter_map(|n| n.accesskit_node().value())
        .find(|l| l.starts_with(start))
}

/// "z2 · 58.2 s + 2 s" of a status.
pub fn window(s: &str) -> String {
    s.split(" s · ").next().unwrap_or_default().to_owned()
}

/// The span of a status' window, seconds.
pub fn span_s(s: &str) -> f64 {
    let w = window(s);
    w.rsplit(" + ").next().and_then(|x| x.trim_start_matches('~').parse().ok()).expect("a span")
}

/// A click at `at`.
pub fn click(h: &mut H, at: Pos2) {
    h.hover_at(at);
    h.run();
    h.drag_at(at);
    h.run();
    h.drop_at(at);
    h.run_steps(3);
}

/// A drag from `from` 150 points back along the axis.
pub fn drag_back(h: &mut H, from: Pos2, o: Orientation) {
    let to = match o {
        Orientation::Horizontal => pos2(from.x - 150.0, from.y),
        Orientation::Vertical => pos2(from.x, from.y - 150.0),
    };
    h.hover_at(from);
    h.run();
    h.drag_at(from);
    h.run();
    for k in 1..=4 {
        h.hover_at(from + (to - from) * (k as f32 / 4.0));
        h.run();
    }
    h.drop_at(to);
    h.run_steps(3);
}

/// The wheel over `at`, scrolling the panels towards their end.
pub fn scroll_on(h: &mut H, at: Pos2, o: Orientation) {
    let delta = match o {
        Orientation::Horizontal => vec2(0.0, -4000.0),
        Orientation::Vertical => vec2(-6000.0, 0.0),
    };
    h.hover_at(at);
    h.run();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(6);
}
