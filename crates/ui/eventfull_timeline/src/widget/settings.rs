//! The timeline's view settings (TL-156): the gear beside the orientation switch opens a popover of settings the layout
//! saves, so they stay out of the main view. Its first: where the pointer puts the cursor ([CursorSnap]). Then how the
//! view shows stretches where no track has data (TL-50): folded or in true time, and the shortest it folds. Then how
//! follow moves the view (TL-197, [FollowStyle]): the data scrolls, or the window turns pages. Last, how long an item
//! must be drawn for the pointer to pick it alone rather than show the beam over what lies under it (TL-206), and
//! whether lanes fold to one line and how high a folded one is (TL-313).
//!
//! A snap to a period is worked out at once. A snap to a track's samples needs the track's reads, which the layout
//! holds: the cursor stays where it was until the layout answers with the nearest sample, then goes there. While a
//! drag goes on, each answer moves the cursor to the sample nearest where the pointer was a frame before.

use std::time::Duration;

use egui::{RectAlign, Ui};
use eventfull_core::TrackId;
use eventfull_store::Tracks;
use eventfull_time::{FloatSecs, Moment};
use eventfull_view::arrange::HeadStep;
use eventfull_view::events::PICK_MIN_PX_DEFAULT;
use eventfull_view::lanes::{Entry, Lanes};
use eventfull_view::snap::{CursorSnap, SNAP_PERIODS, snap_to_period};
use eventfull_view::{FOLDED_PX_LIMITS, FollowStyle, IdleMode, LayoutOwned, ViewState};

use crate::theme::Theme;
use ve_theme::segments::{Segment, Segments};

/// What the gear is named for assistive technology.
pub const SETTINGS_LABEL: &str = "view settings";
/// The radio button that folds idle stretches (TL-50).
pub const FOLDED_LABEL: &str = "Folded";
/// The radio button that shows idle stretches in true time (TL-50).
pub const TRUE_TIME_LABEL: &str = "True time";
/// The button that folds again every idle stretch a click opened (TL-50).
pub const FOLD_AGAIN_LABEL: &str = "Fold again";
/// The radio button where follow scrolls the data under the followed time (TL-197).
pub const SCROLL_LABEL: &str = "Scroll";
/// The radio button where follow turns a page at the window's far edge (TL-197).
pub const PAGE_LABEL: &str = "Page";
/// The label of the settings popover's tick that links the timelines' windows.
pub const LINK_WINDOWS_LABEL: &str = "Link windows";
/// The radio button where follow sweeps the window, the data standing still (TL-197).
pub const SWEEP_LABEL: &str = "Sweep";
/// The value that sets how long an item must be drawn for the pointer to pick it alone (TL-206).
pub const PICK_FROM_LABEL: &str = "Pick items from";
/// The choice that lets lanes fold to one line (TL-313).
pub const FOLD_LANES_LABEL: &str = "Fold to one line";
/// The value that sets how high a folded lane is (TL-313).
pub const FOLDED_SIZE_LABEL: &str = "Folded lane";
/// The choice of how much the lanes' heads show (TL-314).
pub const HEADS_CHOICE_LABEL: &str = "Lane heads";
/// The shortest idle stretch a drag on its value sets.
const IDLE_MIN_DRAG_MIN: FloatSecs = FloatSecs::of(0.001);
/// The popover's gap under the gear.
const POPOVER_GAP_PX: f32 = 2.0;
/// The popover's width.
const POPOVER_PX: f32 = 260.0;

/// A snap to a track's samples, asked of the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SnapAsk {
    /// The track.
    pub track: TrackId,
    /// The place to look around: the pointer's own.
    pub from: Moment,
    /// Where the cursor goes without a sample: the tick the pointer put it on.
    pub free: Moment,
    /// The ask's number.
    pub number: u64,
}

/// Snaps to a track's samples on their way through the layout.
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
    /// The pointer's place waits for the layout: the cursor stayed where it was.
    Waiting,
    /// The cursor went to a snapped place: a period's at once, or a sample the layout answered with.
    Moved,
}

impl Snapping {
    /// Puts the cursor where `snap` says when the pointer moved it from `before` this frame (`moved`), and for a track's samples where the
    /// pointer itself is (`at`), if it is between ticks the cursor may not have moved by; `ask` is the request's snap, `answered` the shown list's answer to an ask.
    pub(super) fn frame(
        &mut self,
        view: &mut ViewState,
        snap: CursorSnap,
        (before, moved, at): (Option<Moment>, bool, Option<Moment>),
        (ask, answered): (&mut Option<SnapAsk>, Option<(SnapAsk, Option<Moment>)>),
    ) -> Snapped {
        let track = match snap {
            CursorSnap::Samples { track } => track,
            CursorSnap::Period { period_ns } => {
                *ask = None;
                let Some(t) = view.cursor().filter(|_| moved) else {
                    return Snapped::Not;
                };
                return match snap_to_period(view.clock(), t, Duration::from_nanos(period_ns)) {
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
        if let Some(free) = view.cursor_moment().filter(|_| moved || at.is_some()) {
            self.asked += 1;
            *ask = Some(SnapAsk { track, from: at.unwrap_or(free), free, number: self.asked });
            view.set_cursor_moment(before);
            out = Snapped::Waiting;
        }
        // an answer for this track newer than the last taken: the latest ask's, or one a drag already left
        if let Some((asked, to)) = answered.filter(|(a, _)| a.track == track && a.number > self.applied) {
            self.applied = asked.number;
            if *ask == Some(asked) {
                *ask = None;
            }
            view.set_cursor_moment(Some(to.unwrap_or(asked.free)));
            out = Snapped::Moved;
        }
        out
    }
}

/// The popover `id` the gear `gear` opens: where the pointer puts the cursor, set in `layout`, the tracks to snap to the
/// lanes' of `lanes`, named from `tracks`; how `view` shows idle stretches; whether its window is one with the other
/// timelines', which `peers` says are shown.
///
/// Its open state is its own, not egui's one open popup: a dropdown inside opens that one, which would close the
/// popover under it. A click outside closes it, except one that a dropdown open since the last frame takes.
pub(super) fn popover(
    gear: &egui::Response,
    id: egui::Id,
    theme: &Theme,
    (layout, view, peers): (&mut LayoutOwned, &mut ViewState, bool),
    (lanes, tracks): (&Lanes, &Tracks),
) {
    let ctx = gear.ctx.clone();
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
            crate::theme::compact(ui);
            ui.label(egui::RichText::new("Cursor").font(theme.label_font()).strong());
            snap_choice(ui, layout, (lanes, tracks));
            ui.separator();
            ui.label(egui::RichText::new("Idle time").font(theme.label_font()).strong());
            idle_choice(ui, theme, view);
            ui.separator();
            ui.label(egui::RichText::new("Follow").font(theme.label_font()).strong());
            follow_choice(ui, (layout, view));
            if view.has_own_place() {
                ui.separator();
                ui.label(egui::RichText::new("Other timelines").font(theme.label_font()).strong());
                link_choice(ui, (view, peers));
            }
            ui.separator();
            ui.label(egui::RichText::new("Pointer").font(theme.label_font()).strong());
            pick_choice(ui, layout);
            ui.separator();
            ui.label(egui::RichText::new("Lanes").font(theme.label_font()).strong());
            fold_choice(ui, layout);
            heads_choice(ui, layout);
        });
    if let Some(shown) = shown {
        let outside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !shown.response.rect.contains(p)));
        if was_open && outside && !inner_open && !gear.clicked() {
            open = false;
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, open));
}

/// The id of the popover of the window shown in `ui`.
pub(super) fn popover_id(ui: &egui::Ui) -> egui::Id {
    ui.scope_id().with("eventfull-settings-popover")
}

/// Whether the popover `id` is open ([popover]).
fn is_open(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
}

/// Whether the popover of the window shown in `ui` is open: its gear stays pressed.
pub(crate) fn popover_open(ui: &egui::Ui) -> bool {
    is_open(ui.ctx(), popover_id(ui))
}

/// Whether idle stretches fold, the shortest that folds, and a button that folds again those a click opened.
fn idle_choice(ui: &mut Ui, theme: &Theme, view: &mut ViewState) {
    let idle = view.idle();
    let folded = "Each stretch where no track has data shows as a narrow band with its length; a click on it opens it.";
    let modes = [
        (IdleMode::Folded, Segment::text(FOLDED_LABEL, folded)),
        (
            IdleMode::TrueTime,
            Segment::text(TRUE_TIME_LABEL, "Time stays proportional; a pill on the ruler skips each idle stretch."),
        ),
    ];
    let modes = Segments::new("eventfull-idle").choice(&idle, modes).look(theme.segment_look());
    if let Some(mode) = modes.show(ui).picked {
        view.set_idle(mode);
    }
    ui.horizontal(|ui| {
        let label = ui.label("Fold from");
        let mut s = view.settings().idle_min().get();
        let drag = egui::DragValue::new(&mut s).range(IDLE_MIN_DRAG_MIN.get()..=f64::MAX).speed(0.01).suffix(" s");
        let r = ui
            .add_enabled(idle == IdleMode::Folded, drag)
            .labelled_by(label.id)
            .on_disabled_hover_text("True time folds nothing.");
        if r.changed()
            && let Ok(settings) = view.settings().with_idle_min(FloatSecs::of(s))
        {
            // a threshold changes no window: nothing to refuse
            view.set_settings(settings).ok();
        }
    });
    let again = ui
        .add_enabled(idle == IdleMode::Folded && !view.opened().is_empty(), egui::Button::new(FOLD_AGAIN_LABEL))
        .on_hover_text("Folds every idle stretch a click opened.")
        .on_disabled_hover_text(if idle == IdleMode::Folded {
            "No fold was opened."
        } else {
            "True time folds nothing."
        });
    if again.clicked() {
        view.fold_all();
    }
}

/// How follow moves the view, saved in the layout and the transport's follow from this frame on.
fn follow_choice(ui: &mut Ui, (layout, view): (&mut LayoutOwned, &mut ViewState)) {
    let style = layout.follow.known();
    let choices = [
        (
            FollowStyle::Scroll,
            SCROLL_LABEL,
            "The followed time stays at its place and the data scrolls under it; a lane's dots rest while a frame moves them most of their spacing.",
        ),
        (
            FollowStyle::Page,
            PAGE_LABEL,
            "The data stays; the window turns a page when the followed time reaches its far edge.",
        ),
        (
            FollowStyle::Sweep,
            SWEEP_LABEL,
            "The data stands still; the followed time runs along and wraps to the start over the page before, as a patient monitor draws.",
        ),
    ];
    for (to, label, hint) in choices {
        if ui.radio(style == to, label).on_hover_text(hint).clicked() {
            layout.follow = to;
            view.transport_mut().set_follow(to.follow());
        }
    }
}

/// Whether the timelines of the project show one window, for comparing side by side; off, each keeps its own.
fn link_choice(ui: &mut Ui, (view, peers): (&mut ViewState, bool)) {
    let mut on = view.windows_linked();
    let shown = ui
        .add_enabled(peers || on, egui::Checkbox::new(&mut on, LINK_WINDOWS_LABEL))
        .on_hover_text("Every timeline of the project shows this one's window, and a pan or a zoom in one moves them all.")
        .on_disabled_hover_text("Only one timeline of the project is shown: open a second one to compare them.");
    if shown.changed() {
        view.link_windows(on);
    }
}

/// How long an item must be drawn for the pointer to pick it alone, in points, saved in the layout.
fn pick_choice(ui: &mut Ui, layout: &mut LayoutOwned) {
    ui.horizontal(|ui| {
        let label = ui.label(PICK_FROM_LABEL);
        let mut px = layout.pick_min_px.unwrap_or(PICK_MIN_PX_DEFAULT);
        ui.add(egui::DragValue::new(&mut px).range(1..=u8::MAX).suffix(" pt"))
            .labelled_by(label.id)
            .on_hover_text(
                "An item drawn at least this long is picked alone under the pointer, its card and links its own. \
             Shorter items and groups show the beam over everything under the pointer.",
            );
        if px != layout.pick_min_px.unwrap_or(PICK_MIN_PX_DEFAULT) {
            layout.pick_min_px = Some(px);
        }
    });
}

/// Whether lanes fold to one line and how high a folded one is (TL-313), saved in the layout.
fn fold_choice(ui: &mut Ui, layout: &mut LayoutOwned) {
    let mut fold = !layout.lanes_stay_open;
    ui.checkbox(&mut fold, FOLD_LANES_LABEL).on_hover_text(
        "With the pointer on a lane's head its icon is an arrow that folds the lane to one line. Off, every lane stands open.",
    );
    layout.lanes_stay_open = !fold;
    ui.horizontal(|ui| {
        let label = ui.label(FOLDED_SIZE_LABEL);
        let was = layout.folded_px();
        let mut px = was;
        ui.add_enabled(fold, egui::DragValue::new(&mut px).range(FOLDED_PX_LIMITS).suffix(" pt"))
            .labelled_by(label.id)
            .on_hover_text("The height of a folded lane; its width with time down.")
            .on_disabled_hover_text("No lane folds.");
        if px != was {
            layout.folded_px = Some(px);
        }
    });
}

/// How much the lanes' heads show (TL-314), as the corner's switch steps it.
fn heads_choice(ui: &mut Ui, layout: &mut LayoutOwned) {
    ui.horizontal(|ui| {
        ui.label(HEADS_CHOICE_LABEL);
        let heads = &mut layout.arrangement.heads;
        *heads = heads.known();
        for (step, label, tip) in [
            (HeadStep::Full, "Full", "Everything a head has."),
            (HeadStep::Names, "Names", "The kind, the name and the light; the pointer opens the full head."),
            (HeadStep::Icons, "Icons", "The kind and the light; the pointer opens the full head."),
        ] {
            ui.radio_value(heads, step, label).on_hover_text(tip);
        }
    });
}

/// The kind of snap, its track and its period, as radio buttons and lists.
fn snap_choice(ui: &mut Ui, layout: &mut LayoutOwned, (lanes, tracks): (&Lanes, &Tracks)) {
    let mut order: Vec<TrackId> = lanes
        .groups
        .iter()
        .flat_map(|g| g.pinned.iter().chain(&g.entries))
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some(track.track),
            Entry::Group { .. } | Entry::View { .. } => None,
        })
        .collect();
    // a track kept apart has a lane per project: the snap goes to the track
    order.dedup();
    let name = |t: TrackId| tracks.parts(t).next().map_or_else(|| format!("track {}", t.0), |f| f.display.clone());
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
            crate::theme::compact(ui);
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
            *snap = every(SNAP_PERIOD_DEFAULT);
        }
        let current = match *snap {
            CursorSnap::Period { period_ns } => Some(Duration::from_nanos(period_ns)),
            _ => None,
        };
        let shown = current.map_or_else(|| period_text(SNAP_PERIOD_DEFAULT), period_text);
        egui::ComboBox::from_id_salt("eventfull-snap-period").selected_text(shown).show_ui(ui, |ui| {
            crate::theme::compact(ui);
            for p in SNAP_PERIODS {
                if ui.selectable_label(current == Some(p), period_text(p)).clicked() {
                    *snap = every(p);
                }
            }
        });
    });
}

/// The period a snap to periods starts with: 1 ms.
const SNAP_PERIOD_DEFAULT: Duration = Duration::from_millis(1);

/// A snap to every `period`; one past `u64` nanoseconds snaps to the longest the saved field holds.
fn every(period: Duration) -> CursorSnap {
    CursorSnap::Period { period_ns: u64::try_from(period.as_nanos()).unwrap_or(u64::MAX) }
}

/// A period as people read it: "1 ms", "10 µs".
fn period_text(period: Duration) -> String {
    let ns = period.as_nanos();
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
    use std::time::Duration;

    use super::period_text;

    #[test]
    fn periods_read_in_their_unit() {
        assert_eq!(period_text(Duration::from_millis(1)), "1 ms");
        assert_eq!(period_text(Duration::from_micros(10)), "10 \u{b5}s");
        assert_eq!(period_text(Duration::from_secs(1)), "1 s");
        assert_eq!(period_text(Duration::from_micros(1500)), "1500 \u{b5}s");
        assert_eq!(period_text(Duration::from_nanos(7)), "7 ns");
    }
}
