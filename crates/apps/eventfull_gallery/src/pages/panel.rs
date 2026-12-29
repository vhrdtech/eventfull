//! What the element pages share: panels of a ruler over a lane, each with a caption, panned and zoomed alone.

use std::cell::Cell;

use egui::{Align2, Label, Pos2, Rect, RichText, Sense, Ui, UiBuilder, Vec2, pos2, vec2};
use eventfull_time::{Clock, FloatSecs, Rounding};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{cut, ruler};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle};
use eventfull_view::time_text::duration_of;
use eventfull_view::{IdleMode, NO_SPANS, TimeAxis, ViewState, Viewport, WindowError};

use super::ruler::view_orientation;
use crate::{Globals, Orientation};

/// The head cell's length along a horizontal lane, and its height above a vertical one.
pub(super) const HEAD_H_PT: f32 = 140.0;
pub(super) const HEAD_V_PT: f32 = 40.0;
/// The longest a ruler head grows to show its texts whole: along a horizontal lane, and above a vertical one.
pub(super) const HEAD_H_MAX_PT: f32 = 320.0;
pub(super) const HEAD_V_MAX_PT: f32 = 120.0;
/// A panel's caption: its height over horizontal lanes, over vertical ones (it wraps).
pub(super) const CAPTION_H_PT: f32 = 20.0;
pub(super) const CAPTION_V_PT: f32 = 84.0;
/// Room after a panel, and for the scroll bar.
pub(super) const GAP_PT: f32 = 12.0;
pub(super) const SCROLL_BAR_PT: f32 = 14.0;

/// Seconds to the nanosecond, the samples' tick; "~" when that rounds.
pub(super) fn secs(s: f64) -> String {
    let text = format!("{s:.9}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.parse::<f64>() == Ok(s) {
        text.to_owned()
    } else {
        format!("~{text}")
    }
}

/// The head and body of a band `across` thick at `across0` from a panel's `origin`, the head `head` long along the
/// axis.
pub(super) fn cells(o: Orientation, origin: egui::Pos2, (across0, across): (f32, f32), head: f32, body_len: f32) -> (Rect, Rect) {
    match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin + vec2(0.0, across0), vec2(head, across)),
            Rect::from_min_size(origin + vec2(head, across0), vec2(body_len, across)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin + vec2(across0, 0.0), vec2(across, head)),
            Rect::from_min_size(origin + vec2(across0, head), vec2(across, body_len)),
        ),
    }
}

/// The ruler heads' length along the axis a page draws them at: the design's, grown to the most its heads have needed
/// ([ruler::head_need]) since the page's look `K` (style, size, orientation) last changed, up to the design's limit.
/// It only grows while the look holds, so it never moves as the view pans or zooms.
pub(super) struct HeadFit<K> {
    look: Option<K>,
    need: f32,
}

impl<K: PartialEq + Copy> HeadFit<K> {
    pub const fn new() -> Self {
        Self { look: None, need: 0.0 }
    }

    /// The heads' length for `look`, between `design` and `max`.
    pub fn len(&self, look: K, (design, max): (f32, f32)) -> f32 {
        if self.look == Some(look) {
            self.need.clamp(design, max)
        } else {
            design
        }
    }

    /// Takes what the heads drawn for `look` needed; where that changes their length, the frame is drawn again at
    /// the new length before it shows, so no head is shown at a stale length.
    pub fn settle(&mut self, ui: &Ui, look: K, needed: f32, limits: (f32, f32)) {
        let drawn = self.len(look, limits);
        self.need = if self.look == Some(look) { self.need.max(needed) } else { needed };
        self.look = Some(look);
        if self.len(look, limits) != drawn {
            ui.ctx().request_discard("ruler head length");
        }
    }
}

/// A head's design length and limit along the axis for orientation `o`.
pub(super) fn head_limits(o: Orientation) -> (f32, f32) {
    match o {
        Orientation::Horizontal => (HEAD_H_PT, HEAD_H_MAX_PT),
        Orientation::Vertical => (HEAD_V_PT, HEAD_V_MAX_PT),
    }
}

/// Pans `view` by a drag over `hit`, zooms it by Ctrl+wheel about the pointer.
pub(super) fn pan_and_zoom(ui: &Ui, hit: Rect, o: Orientation, vp: Viewport, view: &mut ViewState) -> Result<(), WindowError> {
    let along = |p: egui::Pos2| {
        f64::from(match o {
            Orientation::Horizontal => p.x - hit.left(),
            Orientation::Vertical => p.y - hit.top(),
        })
    };
    let response = ui.interact(hit, ui.scope_id().with("event-panel-body"), Sense::click_and_drag());
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        // a click puts the cursor on the tick nearest the pointer
        let w = view.window();
        let s = w.start().get() + along(p) / vp.len_px() * w.span().get();
        let t = w.anchor().tick_at(view.clock(), FloatSecs::of(s), Rounding::NearestEven);
        view.set_cursor(t);
    }
    if response.dragged() {
        let d = response.drag_delta();
        let d = match o {
            Orientation::Horizontal => d.x,
            Orientation::Vertical => d.y,
        };
        if d != 0.0 {
            view.pan_px(-f64::from(d), vp)?;
        }
    }
    if let Some(p) = response.hover_pos() {
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            view.zoom_about_px(along(p), f64::from(zoom), vp)?;
        }
    }
    Ok(())
}

/// A panel's caption and, beside or under it, its status in the faint ink.
pub(super) fn caption_ui(ui: &mut Ui, rect: Rect, theme: &Theme, caption: &str, status: &str, o: Orientation) {
    let text = RichText::new(caption).font(theme.ui_font()).color(theme.colors.ink);
    let faint = RichText::new(status).font(theme.ui_font()).color(theme.colors.ink4);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("event-caption", caption)));
    // a caption wrapped past its cell is cut there, so it never covers the head under it and takes its pointer
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    match o {
        Orientation::Horizontal => {
            child.horizontal(|ui| {
                ui.add(Label::new(text).truncate());
                ui.add(Label::new(faint).truncate());
            });
        }
        Orientation::Vertical => {
            child.add(Label::new(text).wrap());
            child.add(Label::new(faint).truncate());
        }
    }
}

/// A page's panel sizes: the ruler's style and the ruler's and the lane's thickness across, the bodies' length along,
/// and a panel's extent across with its caption and gap.
pub(super) struct Bands {
    /// The rulers' style, the page's.
    pub style: RulerStyle,
    /// The ruler's thickness across.
    pub thick: f32,
    /// The lane's thickness across.
    pub lane_px: f32,
    /// The bodies' length along.
    pub body_len: f32,
    /// A panel's thickness across, with its caption and the gap after it.
    pub extent: f32,
    /// The heads' length along the axis.
    pub head: f32,
    /// The most the ruler heads drawn this frame need along the axis ([ruler::head_need]).
    pub need: Cell<f32>,
}

impl Bands {
    /// The sizes in `room` of panels with a ruler in `style` over a lane `lane_px` thick, their heads `head` long.
    pub fn new(room: Vec2, theme: &Theme, o: Orientation, (lane_px, head): (f32, f32), style: RulerStyle) -> Self {
        let thick = ruler::thickness(theme, style, view_orientation(o));
        let (body_len, extent) = match o {
            Orientation::Horizontal => (room.x - head - SCROLL_BAR_PT, CAPTION_H_PT + thick + lane_px + GAP_PT),
            Orientation::Vertical => (room.y - CAPTION_V_PT - head - SCROLL_BAR_PT, (thick + lane_px).max(HEAD_H_PT) + GAP_PT),
        };
        Self {
            style,
            thick,
            lane_px,
            body_len: body_len.max(BODY_MIN_PT),
            extent,
            head,
            need: Cell::new(0.0),
        }
    }
}

/// The shortest body drawn, however small the window.
const BODY_MIN_PT: f32 = 40.0;

/// Where a panel in view goes: its caption, and the origin of its ruler and lane.
pub(super) struct Slot {
    /// The caption's cell.
    pub caption: Rect,
    /// Where the ruler and the lane start.
    pub origin: Pos2,
}

/// Shows `n` panels of `bands` in a scroll area, down for time across and across for time down: `show` gets each
/// panel's number and its slot, None for a panel out of view, which is not laid out.
pub(super) fn scroll(ui: &mut Ui, o: Orientation, bands: &Bands, n: usize, mut show: impl FnMut(&mut Ui, usize, Option<Slot>)) {
    let room = ui.available_size();
    let extent = bands.extent;
    #[expect(clippy::cast_precision_loss, reason = "a few panels")]
    let total = extent * n as f32;
    let area = match o {
        Orientation::Horizontal => egui::ScrollArea::vertical(),
        Orientation::Vertical => egui::ScrollArea::horizontal(),
    };
    let source = egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() };
    area.scroll_source(source).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
        let top_left = ui.max_rect().min;
        let size = match o {
            Orientation::Horizontal => vec2(room.x - SCROLL_BAR_PT, total),
            Orientation::Vertical => vec2(total, room.y - SCROLL_BAR_PT),
        };
        ui.allocate_rect(Rect::from_min_size(top_left, size), Sense::hover());
        for k in 0..n {
            #[expect(clippy::cast_precision_loss, reason = "a few panels")]
            let at = extent * k as f32;
            let span = match o {
                Orientation::Horizontal => Rect::from_min_size(pos2(0.0, at), vec2(viewport.width(), extent)),
                Orientation::Vertical => Rect::from_min_size(pos2(at, 0.0), vec2(extent, viewport.height())),
            };
            if !span.intersects(viewport) {
                show(ui, k, None);
                continue;
            }
            let origin = top_left + span.min.to_vec2();
            let slot = match o {
                Orientation::Horizontal => Slot {
                    caption: Rect::from_min_size(origin, vec2(span.width(), CAPTION_H_PT)),
                    origin: origin + vec2(0.0, CAPTION_H_PT),
                },
                Orientation::Vertical => Slot {
                    caption: Rect::from_min_size(origin, vec2(extent - GAP_PT, CAPTION_V_PT)),
                    origin: origin + vec2(0.0, CAPTION_V_PT),
                },
            };
            show(ui, k, Some(slot));
        }
    });
}

/// A panel's time axis, and the head and body cells of its lane.
pub(super) struct Band {
    /// The axis of the panel's view.
    pub axis: TimeAxis,
    /// Its clock.
    pub clock: Clock,
    /// The lane's head cell.
    pub head: Rect,
    /// The lane's body cell.
    pub body: Rect,
}

/// Pans and zooms `view` by the pointer over the panel at `origin`, paints its ruler in the page's style with its
/// live head, whose switch sets `style`, and its lane's head named `name`; the axis and cells for the lane, None where
/// the body has no length.
pub(super) fn ruler_band(
    ui: &Ui,
    g: &Globals,
    origin: Pos2,
    bands: &Bands,
    view: &mut ViewState,
    (name, style): (&str, &mut RulerStyle),
) -> Result<Option<Band>, WindowError> {
    let (o, vo, theme) = (g.orientation, view_orientation(g.orientation), &g.theme);
    let (rhead, rbody) = cells(o, origin, (0.0, bands.thick), bands.head, bands.body_len);
    let (head, body) = cells(o, origin, (bands.thick, bands.lane_px), bands.head, bands.body_len);
    let Some(vp) = Viewport::new(f64::from(bands.body_len)) else {
        return Ok(None);
    };
    pan_and_zoom(ui, rbody.union(body), o, vp, view)?;
    let clock = view.clock().clone();
    let axis = TimeAxis::new(&clock, view.window(), vp, NO_SPANS, IdleMode::TrueTime)?;
    let input = RulerInput {
        style: bands.style,
        clock: &clock,
        cursor: view.cursor(),
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        played_from: None,
        looping: false,
        date: DateStyle::default(),
        wall_zero: view.wall_zero(),
        extent: view.held_extent(),
    };
    let painter = ui.painter();
    let tick_w = ruler::tick_width(painter, theme);
    let rl = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(vo, &tick_w));
    ruler::paint(painter, rbody, theme, &rl);
    #[expect(clippy::cast_possible_truncation, reason = "a window's span in nanoseconds")]
    let span_ns = (view.window().span().get() * 1e9) as i128;
    let clock_name = format!("host · {}", duration_of(span_ns, 1_000_000_000));
    let across = match o {
        Orientation::Horizontal => rhead.height(),
        Orientation::Vertical => rhead.width(),
    };
    bands.need.set(bands.need.get().max(ruler::head_need(painter, theme, &rl, &clock_name, across)));
    ruler::show_head(ui, painter, rhead, theme, &rl, &clock_name, style);
    painter.rect_filled(head, 0.0, theme.colors.surface);
    let font = theme.label_font();
    let (shown, cut) = cut::fit(painter, name, &font, head.width() - 16.0);
    let rect = painter.text(head.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, &shown, font, theme.colors.ink);
    if cut {
        cut::show(ui, &[cut::Cut { rect, shown, full: name.to_owned() }]);
    }
    Ok(Some(Band { axis, clock, head, body }))
}
