//! The timeline's view settings (TL-156): the gear beside the orientation switch opens a popover of settings the layout
//! saves, so they stay out of the main view. Its first: where the pointer puts the cursor ([CursorSnap]).
//!
//! A snap to a period is worked out at once. A snap to a track's samples needs the track's reads, which the worker
//! holds: the cursor stays where it was until the worker answers with the nearest sample, then goes there. While a
//! drag goes on, each answer moves the cursor to the sample nearest where the pointer was a frame before.

use egui::{RectAlign, Ui};
use eventfull_core::TrackId;
use eventfull_store::Tracks;
use eventfull_time::Tick;
use eventfull_view::lanes::{Entry, Lanes};
use eventfull_view::snap::{CursorSnap, SNAP_PERIODS_NS, snap_to_period};
use eventfull_view::{LayoutOwned, ViewState};

use crate::theme::Theme;

/// What the gear is named for assistive technology.
pub const SETTINGS_LABEL: &str = "view settings";
/// The popover's gap under the gear.
const POPOVER_GAP_PX: f32 = 2.0;
/// The popover's width.
const POPOVER_PX: f32 = 260.0;

/// A snap to a track's samples, asked of the worker: the track, the pointer's tick and the ask's number.
pub(crate) type SnapAsk = (TrackId, Tick, u64);

/// Snaps to a track's samples on their way through the worker.
#[derive(Debug, Default)]
pub(super) struct Snapping {
    /// The number of the last ask.
    asked: u64,
    /// The number of the ask whose answer last moved the cursor: an answer moves it once, an older one never.
    applied: u64,
}

/// What a frame's snap did to the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Snapped {
    /// Nothing: the cursor is where the pointer, a key or the playhead put it.
    Not,
    /// The pointer's tick waits for the worker: the cursor stayed where it was.
    Waiting,
    /// The cursor went to a snapped tick: a period's at once, or a sample the worker answered with.
    Moved,
}

impl Snapping {
    /// Puts the cursor where `snap` says when the pointer moved it from `before` this frame (`moved`); `ask` is the
    /// request's snap, `answered` the shown list's answer to an ask.
    pub(super) fn frame(
        &mut self,
        view: &mut ViewState,
        snap: CursorSnap,
        (before, moved): (Option<Tick>, bool),
        (ask, answered): (&mut Option<SnapAsk>, Option<(SnapAsk, Option<Tick>)>),
    ) -> Snapped {
        let track = match snap {
            CursorSnap::Samples { track } => track,
            CursorSnap::Period { period_ns } => {
                *ask = None;
                let Some(t) = view.cursor().filter(|_| moved) else {
                    return Snapped::Not;
                };
                return match snap_to_period(view.clock(), t, period_ns) {
                    Some(at) => {
                        view.set_cursor(Some(at));
                        Snapped::Moved
                    }
                    None => Snapped::Not,
                };
            }
            CursorSnap::Free | CursorSnap::Unknown(_) => {
                *ask = None;
                return Snapped::Not;
            }
        };
        let mut out = Snapped::Not;
        if let Some(t) = view.cursor().filter(|_| moved) {
            self.asked += 1;
            *ask = Some((track, t, self.asked));
            view.set_cursor(before);
            out = Snapped::Waiting;
        }
        // an answer for this track newer than the last taken: the latest ask's, or one a drag already left
        if let Some(((t, at, n), to)) = answered.filter(|((t, _, n), _)| *t == track && *n > self.applied) {
            self.applied = n;
            if *ask == Some((t, at, n)) {
                *ask = None;
            }
            view.set_cursor(Some(to.unwrap_or(at)));
            out = Snapped::Moved;
        }
        out
    }
}

/// The popover the gear `gear` opens: where the pointer puts the cursor, set in `layout`; the tracks to snap to are
/// the lanes' of `lanes`, named from `tracks`.
///
/// Its open state is its own, not egui's one open popup: a dropdown inside opens that one, which would close the
/// popover under it. A click outside closes it, except one that a dropdown open since the last frame takes.
pub(super) fn popover(gear: &egui::Response, theme: &Theme, layout: &mut LayoutOwned, (lanes, tracks): (&Lanes, &Tracks)) {
    let ctx = gear.ctx.clone();
    let id = egui::Popup::default_response_id(gear);
    let was_open = is_open(&ctx, id);
    let mut open = was_open != gear.clicked();
    // a dropdown open from the last frame closes on this frame's click, which is its, not the popover's
    let inner_open = egui::Popup::is_any_open(&ctx);
    let shown = egui::Popup::from_response(gear)
        .id(id)
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .open_bool(&mut open)
        .align(RectAlign::BOTTOM_START)
        .gap(POPOVER_GAP_PX)
        .width(POPOVER_PX)
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .show(|ui| {
            ui.label(egui::RichText::new("Cursor").font(theme.label_font()).strong());
            snap_choice(ui, layout, (lanes, tracks));
        });
    if let Some(shown) = shown {
        let outside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !shown.response.rect.contains(p)));
        if was_open && outside && !inner_open && !gear.clicked() {
            open = false;
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, open));
}

/// Whether the popover of the gear whose popup id is `id` is open ([popover]).
fn is_open(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
}

/// Whether the popover of the gear `gear` is open: it lights the gear.
pub(crate) fn popover_open(gear: &egui::Response) -> bool {
    is_open(&gear.ctx, egui::Popup::default_response_id(gear))
}

/// The kind of snap, its track and its period, as radio buttons and lists.
fn snap_choice(ui: &mut Ui, layout: &mut LayoutOwned, (lanes, tracks): (&Lanes, &Tracks)) {
    let order: Vec<TrackId> = lanes
        .groups
        .iter()
        .flat_map(|g| g.pinned.iter().chain(&g.entries))
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some(*track),
            Entry::Group { .. } => None,
        })
        .collect();
    let name = |t: TrackId| tracks.get(t).map_or_else(|| format!("track {}", t.0), |f| f.display.clone());
    let snap = &mut layout.cursor_snap;
    if ui
        .radio(matches!(snap, CursorSnap::Free | CursorSnap::Unknown(_)), "Free")
        .on_hover_text("The cursor goes to the tick under the pointer.")
        .clicked()
    {
        *snap = CursorSnap::Free;
    }
    ui.horizontal(|ui| {
        let on = matches!(snap, CursorSnap::Samples { .. });
        let first = order.first().copied();
        let r = ui
            .add_enabled(first.is_some(), egui::RadioButton::new(on, "Samples of"))
            .on_hover_text("The cursor goes to the nearest sample or item of a track.")
            .on_disabled_hover_text("No lane to snap to.");
        if r.clicked()
            && !on
            && let Some(t) = first
        {
            *snap = CursorSnap::Samples { track: t };
        }
        let current = match *snap {
            CursorSnap::Samples { track } => Some(track),
            _ => None,
        };
        let shown = current.map_or_else(|| "a track".to_owned(), name);
        egui::ComboBox::from_id_salt("eventfull-snap-track").selected_text(shown).show_ui(ui, |ui| {
            for &t in &order {
                if ui.selectable_label(current == Some(t), name(t)).clicked() {
                    *snap = CursorSnap::Samples { track: t };
                }
            }
        });
    });
    ui.horizontal(|ui| {
        let on = matches!(snap, CursorSnap::Period { .. });
        let r = ui
            .radio(on, "Every")
            .on_hover_text("The cursor goes to the nearest multiple of a period, counted from the clock's zero.");
        if r.clicked() && !on {
            *snap = CursorSnap::Period { period_ns: SNAP_PERIOD_DEFAULT_NS };
        }
        let current = match *snap {
            CursorSnap::Period { period_ns } => Some(period_ns),
            _ => None,
        };
        let shown = current.map_or_else(|| period_text(SNAP_PERIOD_DEFAULT_NS), period_text);
        egui::ComboBox::from_id_salt("eventfull-snap-period").selected_text(shown).show_ui(ui, |ui| {
            for p in SNAP_PERIODS_NS {
                if ui.selectable_label(current == Some(p), period_text(p)).clicked() {
                    *snap = CursorSnap::Period { period_ns: p };
                }
            }
        });
    });
}

/// The period a snap to periods starts with: 1 ms.
const SNAP_PERIOD_DEFAULT_NS: u64 = 1_000_000;

/// A period in nanoseconds as people read it: "1 ms", "10 µs".
fn period_text(ns: u64) -> String {
    let (unit, per) = match ns {
        n if n >= 1_000_000_000 && n.is_multiple_of(1_000_000_000) => ("s", 1_000_000_000),
        n if n >= 1_000_000 && n.is_multiple_of(1_000_000) => ("ms", 1_000_000),
        n if n >= 1_000 && n.is_multiple_of(1_000) => ("\u{b5}s", 1_000),
        _ => ("ns", 1),
    };
    format!("{} {unit}", ns / per)
}

#[cfg(test)]
mod tests {
    use super::period_text;

    #[test]
    fn periods_read_in_their_unit() {
        assert_eq!(period_text(1_000_000), "1 ms");
        assert_eq!(period_text(10_000), "10 \u{b5}s");
        assert_eq!(period_text(1_000_000_000), "1 s");
        assert_eq!(period_text(1_500_000), "1500 \u{b5}s");
        assert_eq!(period_text(7), "7 ns");
    }
}
