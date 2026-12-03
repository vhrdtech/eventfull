//! The overview's window box under the pointer: a drag inside it pans, a drag of either end moves that end (a zoom
//! about the other), a click beside it centres the window there.

use egui::{CursorIcon, Pos2, Rect, Sense, Ui};
use eventfull_time::TickSpan;
use eventfull_view::{ViewState, Viewport, WindowError};

use super::{WindowInput, chrome, rect};

/// Points either side of a box end that grab it.
const END_GRAB_PX: f32 = 4.0;
/// A box shorter than this takes no end drags, only a pan.
const ENDS_FROM_PX: f32 = 3.0 * END_GRAB_PX;
/// The accessible label of the strip.
pub const OVERVIEW_LABEL: &str = "overview";

/// What a drag on the strip holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grab {
    /// The box: the window pans.
    Body,
    /// The box's start: the window's start moves, its end stays.
    Start,
    /// The box's end: the window's end moves, its start stays.
    End,
}

/// The strip's response: a drag or a click moves `view`'s window over `input.run`.
///
/// # Errors
///
/// A window the view refuses to pan or zoom to.
pub(super) fn drag(ui: &Ui, origin: Pos2, view: &mut ViewState, input: &WindowInput) -> Result<(), WindowError> {
    let a = input.arrangement;
    let strip = rect(origin, a.overview);
    let (Some(run), Some(vp)) = (input.run, Viewport::new(f64::from(a.along_len()))) else {
        return Ok(());
    };
    let Some(map) = StripMap::new(strip, a.overview_down, view, run) else {
        return Ok(());
    };
    let resp = ui.interact(strip, ui.id().with("eventfull-overview"), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, OVERVIEW_LABEL));
    let key = ui.id().with("eventfull-overview-grab");
    if resp.drag_started()
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        let at = map.along(p);
        let grab = map.grab(at);
        if grab.is_none() {
            // a drag from beside the box takes the box there first
            map.centre_at(view, vp, at)?;
        }
        ui.data_mut(|d| d.insert_temp(key, grab.unwrap_or(Grab::Body)));
    }
    let hovered = resp.hover_pos().map(|p| map.grab(map.along(p)));
    if resp.dragged_by(egui::PointerButton::Primary) {
        let grab = ui.data(|d| d.get_temp::<Grab>(key)).unwrap_or(Grab::Body);
        let d = f64::from(if map.down { resp.drag_delta().y } else { resp.drag_delta().x });
        map.moved(view, vp, grab, d)?;
        ui.ctx().set_cursor_icon(map.icon(Some(grab), true));
    } else if let Some(g) = hovered {
        ui.ctx().set_cursor_icon(map.icon(g, false));
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
        && map.grab(map.along(p)).is_none()
    {
        map.centre_at(view, vp, map.along(p))?;
    }
    Ok(())
}

/// The strip's points along it against the run's seconds, and where the box sits.
struct StripMap {
    /// Whether the strip runs down.
    down: bool,
    /// The strip's start along the screen.
    start: f32,
    /// Seconds of the run per point along the strip.
    s_per_px: f64,
    /// The run's start, in the window's seconds.
    run0_s: f64,
    /// The box's ends along the strip, from its start.
    box_: (f32, f32),
}

impl StripMap {
    fn new(strip: Rect, down: bool, view: &ViewState, run: TickSpan) -> Option<Self> {
        let w = view.window();
        let r0 = w.seconds_of(view.clock(), run.start()).ok()?;
        let r1 = w.seconds_of(view.clock(), run.end()).ok()?;
        let len = if down { strip.height() } else { strip.width() };
        if r1 <= r0 || len <= 0.0 {
            return None;
        }
        let b = chrome::window_box(strip, down, view, run)?;
        let (start, b0, b1) = if down {
            (strip.top(), b.top(), b.bottom())
        } else {
            (strip.left(), b.left(), b.right())
        };
        Some(Self {
            down,
            start,
            s_per_px: (r1 - r0) / f64::from(len),
            run0_s: r0,
            box_: (b0 - start, b1 - start),
        })
    }

    /// Points along the strip of `p`.
    fn along(&self, p: Pos2) -> f32 {
        (if self.down { p.y } else { p.x }) - self.start
    }

    /// What a press at `at` along the strip grabs; none beside the box.
    fn grab(&self, at: f32) -> Option<Grab> {
        let (b0, b1) = self.box_;
        if b1 - b0 >= ENDS_FROM_PX {
            if (at - b0).abs() <= END_GRAB_PX {
                return Some(Grab::Start);
            }
            if (at - b1).abs() <= END_GRAB_PX {
                return Some(Grab::End);
            }
        }
        (b0..=b1).contains(&at).then_some(Grab::Body)
    }

    /// The pointer's look over `grab`, or beside the box with none.
    fn icon(&self, grab: Option<Grab>, dragging: bool) -> CursorIcon {
        match (grab, dragging) {
            (Some(Grab::Start | Grab::End), _) if self.down => CursorIcon::ResizeVertical,
            (Some(Grab::Start | Grab::End), _) => CursorIcon::ResizeHorizontal,
            (Some(Grab::Body), true) => CursorIcon::Grabbing,
            (Some(Grab::Body), false) => CursorIcon::Grab,
            (None, _) => CursorIcon::PointingHand,
        }
    }

    /// Moves `grab` by `d` points along the strip.
    fn moved(&self, view: &mut ViewState, vp: Viewport, grab: Grab, d: f64) -> Result<(), WindowError> {
        if d == 0.0 {
            return Ok(());
        }
        let ds = d * self.s_per_px;
        let span = view.window().span_s();
        match grab {
            Grab::Body => view.pan_px(ds / span * vp.len_px(), vp),
            Grab::Start | Grab::End => {
                let new_span = if grab == Grab::Start { span - ds } else { span + ds };
                // an end dragged past the other, or closer than a point of the strip, stops there
                if new_span <= self.s_per_px {
                    return Ok(());
                }
                let about = if grab == Grab::Start { vp.len_px() } else { 0.0 };
                view.zoom_about_px(about, span / new_span, vp)
            }
        }
    }

    /// Pans the window so its middle is at `at` points along the strip.
    fn centre_at(&self, view: &mut ViewState, vp: Viewport, at: f32) -> Result<(), WindowError> {
        let w = view.window();
        let ds = self.run0_s + f64::from(at) * self.s_per_px - w.center_s();
        view.pan_px(ds / w.span_s() * vp.len_px(), vp)
    }
}
