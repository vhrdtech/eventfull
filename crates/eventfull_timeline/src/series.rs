//! The series lane's texts (E4, frame 4), with time across or down.
//!
//! A [SeriesLane]'s lane names, pills, edge mark counts, "no data" and the cursor's values are drawn over the
//! envelopes, traces and lines the [surface](crate::surface) provider draws on the GPU.
//!
//! The layout answers along the axis and across the lane; [Frame] turns both into screen points by [Orientation]. A
//! restart is a dashed cut with "no data" along its gap; where the track's scale changes, and where a growing track's
//! range widened, a dashed line crosses the lane with a pill saying what changed. Samples a lane cannot draw (NaN,
//! infinities, values past its range) are a bar inside its edge ([edge_bar]) with their count. The value axis is
//! painted in the lane's head ([paint_value_axis]) and is its control there ([value_axis_control]): linear or log,
//! fitted to the window or to the whole track.

use egui::{Align2, Color32, CornerRadius, Id, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_view::Orientation;
use eventfull_view::colour::Axis;
use eventfull_view::series::{CursorSample, CursorValue, EdgeMark, Off, RangeMark, SeriesLane, ValueAxisState, ValueScale};

use crate::frame::{Frame, PixelGrid};
use crate::kept::Kept;
use crate::scale_texts::texts_with_room;
use crate::surface::Layer;
use crate::theme::{CATEGORIES, Theme};

/// A pill's inner pad and its distance from the lane's edge and its stretch's start, in points.
const PILL_PAD_PX: f32 = 4.0;
pub(crate) const PILL_INSET_PX: f32 = 3.0;

/// A value tick's length into the head, and the gap between it and its text, in points.
pub(crate) const VALUE_TICK_PX: f32 = 3.0;
pub(crate) const VALUE_TEXT_GAP_PX: f32 = 2.0;

/// Room "no data" needs beyond its text to be drawn in a gap, in points.
const NO_DATA_ROOM_PX: f32 = 12.0;

/// An edge mark's bar: its thickness inward from the lane's edge and its least length, in points.
const EDGE_MARK_PX: f32 = 3.0;
const EDGE_MARK_MIN_PX: f64 = 3.0;

/// Between the cursor's line and its values, in points.
const CURSOR_TEXT_GAP_PX: f32 = 4.0;

/// The room the cursor's values need after the cursor, in the tick font's sizes: with less they go before it.
const CURSOR_AFTER_ROOM_EM: f32 = 12.0;
/// The room past [CURSOR_AFTER_ROOM_EM] the cursor must leave before its values go back after it, in the tick font's
/// sizes: a cursor moving about one place keeps them on one side.
const CURSOR_SIDE_HYSTERESIS_EM: f32 = 3.0;

/// Between an edge mark's bar and its text, and between its text and the next mark, in points.
const EDGE_TEXT_GAP_PX: f32 = 2.0;

/// The colour of channel `c` of the category palette: a lane without a colour of its own.
pub fn channel_colour(theme: &Theme, c: usize) -> Color32 {
    theme.colors.cat.get(c % CATEGORIES).copied().unwrap_or(theme.colors.ink2)
}

/// The colour of channel `channel` of a body drawn as `layer`, its channels naming `axes` ([SeriesLane::axes]).
///
/// Its lane colour's for that channel (TL-161, [eventfull_view::colour::LaneHue::channel]), else the category palette's
/// after the channels drawn under it.
pub fn layer_colour(theme: &Theme, layer: Layer, channel: usize, axes: &[Option<Axis>]) -> Color32 {
    match layer.colour {
        Some(c) => theme.colors.lane(c.channel(channel, axes)),
        None => channel_colour(theme, usize::from(layer.colour_from) + channel),
    }
}

/// Paints the texts of `drawn` over `body`, whose length along the axis and thickness across are the layout's.
///
/// The count of a dropped stretch, the edge marks' counts, "no data" in a restart's gap, the lane names, the range
/// marks' pills, the marks of rows whose range leaves zero out and the cursor's values, over the envelopes and traces
/// the surface provider drew.
pub fn paint_over(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, drawn: &SeriesLane) {
    paint_layer_over(painter, (body, o), theme, drawn, (Layer::default(), &Kept::default()));
    crate::zero::paint(painter, (body, o), theme, drawn, None);
}

/// [paint_over] for one layer of an overlay lane: its cursor values in its own colours, under those of the layers below,
/// on the side of the cursor `kept` holds.
pub fn paint_layer_over(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    theme: &Theme,
    drawn: &SeriesLane,
    (layer, kept): (Layer, &Kept),
) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    crate::holes::paint_words(&painter, &f, theme, &drawn.holes, drawn.dropped.as_ref());
    if let Some(d) = &drawn.dropped {
        crate::events::dropped_text(&painter, &f, theme, d, (0.0, f.thick()));
    }
    edge_marks(&painter, &f, theme, drawn);
    for c in &drawn.cuts {
        no_data(&painter, &f, theme, (c.along0, c.along1));
    }
    paint_texts(&painter, &f, theme, drawn);
    if let Some(c) = &drawn.cursor {
        cursor_value(&painter, &f, theme, (drawn, c), (layer, kept));
    }
}

/// The marks on the lanes' edges, each text reaching to the next mark on the same edge or the lane's end.
fn edge_marks(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane) {
    for (i, m) in drawn.marks.iter().enumerate() {
        let next = drawn
            .marks
            .iter()
            .skip(i + 1)
            .find(|n| n.lane == m.lane && n.across == m.across)
            .map_or(f.len(), |n| n.along0);
        edge_mark(painter, f, theme, drawn, m, next);
    }
}

/// Opacity of the backing under a row of bits' name.
const BIT_NAME_BACKING_ALPHA: f32 = 0.85;

/// The name of row `l` of a lane of bits at the lane's start, centred across the row, on a backing over its bits: the
/// far end holds the cursor's values.
fn bit_row_name(painter: &Painter, f: &Frame, theme: &Theme, l: &eventfull_view::series::Lane, name: &str) {
    let mid = f64::midpoint(l.across0, l.across1) as f32;
    let at = f.pt(f64::from(PILL_INSET_PX), mid);
    let align = match f.o {
        Orientation::Horizontal => Align2::LEFT_CENTER,
        Orientation::Vertical => Align2::CENTER_TOP,
    };
    let galley = painter.layout_no_wrap(name.to_owned(), theme.tick_font(), theme.colors.ink3);
    let r = align.anchor_size(at, galley.size());
    painter.rect_filled(r.expand(1.0), theme.sizes.corner_px, theme.colors.bg.gamma_multiply(BIT_NAME_BACKING_ALPHA));
    painter.galley(r.min, galley, theme.colors.ink3);
}

/// The texts over the lane: lane names, and the pills where the scale changed and where the range widened, each
/// reaching to the next along the axis.
fn paint_texts(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane) {
    for l in &drawn.lanes {
        if let Some(name) = drawn.name(l).filter(|_| drawn.digital) {
            bit_row_name(painter, f, theme, l, name);
            continue;
        }
        if let Some(name) = drawn.name(l) {
            let at = f.pt(f.len() - f64::from(PILL_INSET_PX), (l.across0 as f32) + PILL_INSET_PX);
            let align = match f.o {
                Orientation::Horizontal => Align2::RIGHT_TOP,
                Orientation::Vertical => Align2::LEFT_BOTTOM,
            };
            painter.text(at, align, name, theme.tick_font(), theme.colors.ink3);
        }
    }
    marks(painter, f, theme, (drawn, &drawn.rescales));
    marks(painter, f, theme, (drawn, &drawn.widenings));
}

/// The pills of range marks, each with the longest of its texts that fits before the next along the axis; their
/// dashed lines are the surface provider's.
fn marks(painter: &Painter, f: &Frame, theme: &Theme, (drawn, marks): (&SeriesLane, &[RangeMark])) {
    let thick = f.thick();
    for (i, m) in marks.iter().enumerate() {
        // along the axis a pill reaches to the next one; across, the lane's thickness
        let room = match f.o {
            Orientation::Horizontal => (marks.get(i + 1).map_or(f.len(), |q| q.along) - m.along) as f32,
            Orientation::Vertical => thick,
        } - 2.0 * PILL_INSET_PX;
        pill(painter, f, theme, m.along, drawn.list(m.texts), room);
    }
}

/// An edge mark's bar: where along it lies, the lane's edge across, and which way inward is (1 or -1).
struct EdgeBar {
    along: (f64, f64),
    edge: f32,
    inward: f32,
}

fn edge_geometry(drawn: &SeriesLane, m: &EdgeMark) -> Option<EdgeBar> {
    let lane = drawn.lanes.get(m.lane)?;
    let inward: f32 = if m.across <= f64::midpoint(lane.across0, lane.across1) {
        1.0
    } else {
        -1.0
    };
    let middle = f64::midpoint(m.along0, m.along1);
    let half = ((m.along1 - m.along0) / 2.0).max(EDGE_MARK_MIN_PX / 2.0);
    Some(EdgeBar {
        along: (middle - half, middle + half),
        edge: m.across as f32,
        inward,
    })
}

/// The bar of samples a lane cannot draw, inward from its edge, and its colour: warn for values past the range,
/// error for NaN. `None` for a mark of no lane.
pub fn edge_bar(f: &Frame, theme: &Theme, drawn: &SeriesLane, m: &EdgeMark) -> Option<(Rect, Color32)> {
    let b = edge_geometry(drawn, m)?;
    let inner = b.edge + b.inward * EDGE_MARK_PX;
    Some((f.rect(b.along.0, b.along.1, b.edge.min(inner), b.edge.max(inner)), edge_colour(theme, m.off)))
}

fn edge_colour(theme: &Theme, off: Off) -> Color32 {
    match off {
        Off::NotANumber => theme.colors.error,
        Off::Above | Off::Below => theme.colors.warn,
    }
}

/// The count of samples a lane cannot draw beside its [edge_bar]: the longest of its texts that fits before `next`
/// along and in the lane across.
fn edge_mark(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane, m: &EdgeMark, next: f64) {
    let (Some(lane), Some(b)) = (drawn.lanes.get(m.lane), edge_geometry(drawn, m)) else {
        return;
    };
    let colour = edge_colour(theme, m.off);
    let a0 = b.along.0;
    let inner = b.edge + b.inward * EDGE_MARK_PX;
    let room_along = (next - a0) as f32 - EDGE_TEXT_GAP_PX;
    let room_across = (lane.across1 - lane.across0) as f32 - EDGE_MARK_PX - EDGE_TEXT_GAP_PX;
    let fits = drawn
        .list(m.texts)
        .map(|t| painter.layout_no_wrap(t.to_owned(), theme.tick_font(), colour))
        .find(|g| {
            let (along, across) = match f.o {
                Orientation::Horizontal => (g.size().x, g.size().y),
                Orientation::Vertical => (g.size().y, g.size().x),
            };
            along <= room_along && across <= room_across
        });
    let Some(text) = fits else { return };
    let at = f.pt(a0, inner + b.inward * EDGE_TEXT_GAP_PX);
    let size = text.size();
    let top_left = match (f.o, b.inward > 0.0) {
        (_, true) => at,
        (Orientation::Horizontal, false) => at - vec2(0.0, size.y),
        (Orientation::Vertical, false) => at - vec2(size.x, 0.0),
    };
    painter.galley(top_left, text, colour);
}

/// Radius of the ring about a held sample's dot, in points: outside the dot's own ring.
const HELD_RING_PX: f32 = 4.5;

/// Whether the cursor's values go after the cursor at `along`, else before it: after while the room to the lanes' far
/// end is [CURSOR_AFTER_ROOM_EM], back after only past [CURSOR_SIDE_HYSTERESIS_EM] more.
///
/// One side for every lane and layer of one time axis of a timeline, `kept` between frames, whether the value is a sample, held or
/// missing: the values stay put while the cursor moves about one place.
pub(crate) fn cursor_after(kept: &Kept, f: &Frame, theme: &Theme, along: f64) -> bool {
    let (a0, a1) = match f.o {
        Orientation::Horizontal => (f.rect.min.x, f.rect.max.x),
        Orientation::Vertical => (f.rect.min.y, f.rect.max.y),
    };
    let em = theme.tick_font().size;
    let room = (f.len() - along) as f32;
    kept.cursor_after((a0.round() as i32, a1.round() as i32), |was| {
        let hysteresis = if was { 0.0 } else { CURSOR_SIDE_HYSTERESIS_EM };
        room >= (CURSOR_AFTER_ROOM_EM + hysteresis) * em
    })
}

/// Beside the cursor's line (the surface provider's), at the top of each lane, its channels' values in their colours,
/// one under the other, on the side [cursor_after] keeps. A held sample (TRK-2) has its dots ringed where the lane
/// draws dots, and its age faintly under the values where it fits in the lane.
fn cursor_value(painter: &Painter, f: &Frame, theme: &Theme, (drawn, c): (&SeriesLane, &CursorValue), (layer, kept): (Layer, &Kept)) {
    if let Some(h) = &c.held {
        held_rings(painter, f, theme, drawn, (h.index, layer));
    }
    let age = c.held.and_then(|h| h.age).map(|t| drawn.text(t));
    let after = cursor_after(kept, f, theme, c.along);
    let line = painter.ctx().fonts_mut(|f| f.row_height(&theme.tick_font()));
    let below = f32::from(layer.lines_from) * line;
    for l in &drawn.lanes {
        // one value under the other on screen: across a horizontal lane, along a vertical one
        let (mut across, mut down) = match f.o {
            Orientation::Horizontal => (l.across0 as f32 + PILL_INSET_PX + below, 0.0_f32),
            Orientation::Vertical => (l.across0 as f32 + PILL_INSET_PX, if after { below } else { -below }),
        };
        for ch in l.channels.clone() {
            let Some(text) = drawn.texts.nth(c.texts, ch) else { continue };
            let colour = if c.at == CursorSample::NoData {
                theme.colors.ink3
            } else {
                layer_colour(theme, layer, ch, &drawn.axes)
            };
            let g = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), colour);
            let size = g.size();
            let gap = f64::from(CURSOR_TEXT_GAP_PX);
            let at = f.pt(if after { c.along + gap } else { c.along - gap }, across) + vec2(0.0, down);
            // after the line along the axis, or before it
            let top_left = match (f.o, after) {
                (_, true) => at,
                (Orientation::Horizontal, false) => at - vec2(size.x, 0.0),
                (Orientation::Vertical, false) => at - vec2(0.0, size.y),
            };
            let r = Rect::from_min_size(top_left, size).expand(1.0);
            painter.rect_filled(r, theme.sizes.corner_px, theme.colors.bg);
            painter.galley(top_left, g, colour);
            match f.o {
                Orientation::Horizontal => across += size.y,
                Orientation::Vertical => down += if after { size.y } else { -size.y },
            }
        }
        if let Some(age) = age {
            held_age(painter, f, theme, (l, age), (c.along, after, across, down));
        }
    }
}

/// A ring about the dot of sample `index` in each channel's trace, in the channel's colour; none where the lane draws
/// no dots (dense samples, an envelope), so the ring never marks a dot that is not there.
fn held_rings(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane, (index, layer): (u64, Layer)) {
    if !drawn.dots {
        return;
    }
    for t in &drawn.traces {
        let Some(p) = drawn.points_of(t).iter().find(|p| p.index == index) else {
            continue;
        };
        let across = t.map.across(p.value);
        if !across.is_finite() {
            continue;
        }
        let colour = layer_colour(theme, layer, t.channel, &drawn.axes);
        painter.circle_stroke(f.pt(p.along, across as f32), HELD_RING_PX, Stroke::new(theme.sizes.hairline_px * 1.5, colour));
    }
}

/// A held sample's `age`, faint, under lane `l`'s values beside the cursor at `along`, `across` and `down` from its
/// start; left out where it would pass the lane's far edge.
fn held_age(
    painter: &Painter,
    f: &Frame,
    theme: &Theme,
    (l, age): (&eventfull_view::series::Lane, &str),
    (along, after, across, down): (f64, bool, f32, f32),
) {
    let g = painter.layout_no_wrap(age.to_owned(), theme.tick_font(), theme.colors.ink3);
    let size = g.size();
    let room = match f.o {
        Orientation::Horizontal => across + size.y <= l.across1 as f32,
        Orientation::Vertical => size.x + PILL_INSET_PX <= (l.across1 - l.across0) as f32,
    };
    if !room {
        return;
    }
    let gap = f64::from(CURSOR_TEXT_GAP_PX);
    let at = f.pt(if after { along + gap } else { along - gap }, across) + vec2(0.0, down);
    let top_left = match (f.o, after) {
        (_, true) => at,
        (Orientation::Horizontal, false) => at - vec2(size.x, 0.0),
        (Orientation::Vertical, false) => at - vec2(0.0, size.y),
    };
    painter.rect_filled(Rect::from_min_size(top_left, size).expand(1.0), theme.sizes.corner_px, theme.colors.bg);
    painter.galley(top_left, g, theme.colors.ink3);
}

/// "no data" along a restart's gap, where it fits; the gap's dashed lines are the surface provider's.
fn no_data(painter: &Painter, f: &Frame, theme: &Theme, (along0, along1): (f64, f64)) {
    let mid = f.thick() / 2.0;
    let text = painter.layout_no_wrap("no data".to_owned(), theme.tick_font(), theme.colors.ink3);
    let room = (along1 - along0) as f32;
    let need = match f.o {
        Orientation::Horizontal => text.size().x,
        Orientation::Vertical => text.size().y,
    };
    if room >= need + NO_DATA_ROOM_PX {
        let at = f.pt(f64::midpoint(along0, along1), mid);
        let r = Rect::from_center_size(at, text.size() + vec2(4.0, 2.0));
        painter.rect_filled(r, theme.sizes.corner_px, theme.colors.bg);
        painter.galley(r.center() - text.size() / 2.0, text, theme.colors.ink3);
    }
}

/// A pill naming a stretch, at its start inside the lane's top edge (its left edge with time down): the longest of
/// `texts` whose pill is at most `room` wide, none when no text fits.
fn pill<'t>(painter: &Painter, f: &Frame, theme: &Theme, along: f64, mut texts: impl Iterator<Item = &'t str>, room: f32) {
    let Some(g) = texts
        .by_ref()
        .map(|t| painter.layout_no_wrap(t.to_owned(), theme.tick_font(), theme.colors.ink2))
        .find(|g| g.size().x + 2.0 * PILL_PAD_PX <= room)
    else {
        return;
    };
    let size = g.size() + vec2(2.0 * PILL_PAD_PX, 2.0);
    let corner = f.pt(along + f64::from(PILL_INSET_PX), PILL_INSET_PX);
    let r = Rect::from_min_size(corner, size);
    let radius = CornerRadius::same((size.y / 2.0).min(255.0) as u8);
    painter.rect(
        r,
        radius,
        theme.colors.bg,
        Stroke::new(theme.sizes.hairline_px, theme.colors.ink3),
        StrokeKind::Inside,
    );
    painter.galley(r.min + vec2(PILL_PAD_PX, 1.0), g, theme.colors.ink2);
}

/// Paints the value ticks of `drawn`'s lanes in `head`, at its edge next to the body.
///
/// The ticks sit at the right edge of a horizontal lane's head, the bottom of a vertical one's. A log axis says so in
/// the head's far corner from its name. A text without room beside the others is left out, its tick kept
/// (`texts_with_room`).
pub fn paint_value_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, drawn: &SeriesLane) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    if drawn.axis.is_some_and(|a| a.scale() == ValueScale::Log) {
        let (at, align) = match o {
            Orientation::Horizontal => (head.left_bottom() + vec2(PILL_INSET_PX, -PILL_INSET_PX), Align2::LEFT_BOTTOM),
            Orientation::Vertical => (head.right_top() + vec2(-PILL_INSET_PX, PILL_INSET_PX), Align2::RIGHT_TOP),
        };
        painter.text(at, align, "log", theme.tick_font(), theme.colors.accent);
    }
    for l in &drawn.lanes {
        let place = |a: f32| {
            let (p, q, at, align) = match o {
                Orientation::Horizontal => {
                    let y = (head.top() + a).round() + 0.5;
                    let x = head.right();
                    (
                        Pos2::new(x - VALUE_TICK_PX, y),
                        Pos2::new(x, y),
                        Pos2::new(x - VALUE_TICK_PX - VALUE_TEXT_GAP_PX, y),
                        Align2::RIGHT_CENTER,
                    )
                }
                Orientation::Vertical => {
                    let x = (head.left() + a).round() + 0.5;
                    let y = head.bottom();
                    (
                        Pos2::new(x, y - VALUE_TICK_PX),
                        Pos2::new(x, y),
                        Pos2::new(x, y - VALUE_TICK_PX - VALUE_TEXT_GAP_PX),
                        Align2::CENTER_BOTTOM,
                    )
                }
            };
            // the end ticks' texts stay inside the lane: the outer ones lean inwards
            ([p, q], at, edge_align(o, align, a, (l.across0 as f32, l.across1 as f32)))
        };
        let room = texts_with_room(painter, theme, (drawn, l), |a| {
            let (_, at, align) = place(a);
            (at, align)
        });
        for (t, shows) in drawn.ticks_of(l).iter().zip(room) {
            let (tick, at, align) = place(t.across as f32);
            painter.line_segment(tick, stroke);
            if shows {
                painter.text(at, align, drawn.text(t.text), theme.tick_font(), theme.colors.ink3);
            }
        }
    }
}

/// How far in from the head's right edge the value axis' texts reach with time across, tick and gap included: the room
/// a lane's name leaves free beside them. Zero with no tick text.
pub fn value_axis_room(painter: &Painter, theme: &Theme, drawn: &SeriesLane) -> f32 {
    let widest = drawn
        .lanes
        .iter()
        .flat_map(|l| drawn.ticks_of(l))
        .map(|t| drawn.text(t.text))
        .filter(|text| !text.is_empty())
        .map(|text| painter.layout_no_wrap(text.to_owned(), theme.tick_font(), theme.colors.ink3).size().x)
        .fold(0.0_f32, f32::max);
    if widest > 0.0 {
        widest + VALUE_TICK_PX + VALUE_TEXT_GAP_PX
    } else {
        0.0
    }
}

/// What a series lane's value axis control changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueAxisChange {
    /// Linear or log, picked from the menu or toggled by its key.
    Scale(ValueScale),
    /// The range fitted to the window's data (autoscale).
    Fitted,
    /// The range following the whole track again.
    WholeTrack,
}

/// The widget key that toggles linear and log while the pointer is over the value axis: L unless the host's input map
/// binds another (IX-11).
pub const VALUE_SCALE_KEY: &str = "series.value_scale";

/// Makes `head`, where [paint_value_axis] paints `drawn`'s ticks, the control of its value axis `state`, named
/// "`name` value axis" for assistive technology.
///
/// Double-click fits the range to the data in the window (autoscale), on a linear and a log axis alike. Right-click
/// opens the menu: linear, log, fit to the window, follow the whole track. [VALUE_SCALE_KEY] toggles linear and log
/// while the pointer is over it. Returns the change, and the head's response for the caller's own use.
pub fn value_axis_control(
    ui: &Ui,
    (head, id, name): (Rect, Id, &str),
    state: &mut ValueAxisState,
    drawn: &SeriesLane,
) -> (Option<ValueAxisChange>, Response) {
    let r = ui.interact(head, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name} value axis")));
    let mut change = None;
    if r.double_clicked() {
        state.autoscale(drawn);
        change = Some(if state.fitted.is_some() {
            ValueAxisChange::Fitted
        } else {
            ValueAxisChange::WholeTrack
        });
    }
    if r.hovered() && crate::input::pressed(ui, VALUE_SCALE_KEY) {
        state.toggle();
        change = Some(ValueAxisChange::Scale(state.scale));
    }
    r.context_menu(|ui| {
        for scale in [ValueScale::Linear, ValueScale::Log] {
            let text = match scale {
                ValueScale::Log => "Log (L)",
                _ => "Linear (L)",
            };
            if ui.radio(state.scale == scale, text).clicked() && state.scale != scale {
                state.scale = scale;
                change = Some(ValueAxisChange::Scale(scale));
                ui.close();
            }
        }
        ui.separator();
        let fit = ui
            .add_enabled(drawn.seen.whole().is_some(), egui::Button::new("Fit to window (double-click)"))
            .on_disabled_hover_text("No data in the window: pan or zoom to some samples");
        if fit.clicked() {
            state.autoscale(drawn);
            change = Some(ValueAxisChange::Fitted);
            ui.close();
        }
        let whole = ui
            .add_enabled(state.fitted.is_some(), egui::Button::new("Whole track"))
            .on_disabled_hover_text("The range already follows the whole track");
        if whole.clicked() {
            state.whole_track();
            change = Some(ValueAxisChange::WholeTrack);
            ui.close();
        }
    });
    let r = r.on_hover_text(format!(
        "Value axis: {}. Double-click: fit to the window. Right-click: menu. L: linear or log.",
        state.text()
    ));
    (change, r)
}

/// `align` turned so a text at `a` near a lane end lies inside the lane.
pub(crate) fn edge_align(o: Orientation, align: Align2, a: f32, (a0, a1): (f32, f32)) -> Align2 {
    let near0 = a - a0 < 6.0;
    let near1 = a1 - a < 6.0;
    match (o, near0, near1) {
        (Orientation::Horizontal, true, _) => Align2::RIGHT_TOP,
        (Orientation::Vertical, true, _) => Align2::LEFT_BOTTOM,
        (_, _, true) => Align2::RIGHT_BOTTOM,
        _ => align,
    }
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};
    use eventfull_view::Orientation;

    use super::{CURSOR_AFTER_ROOM_EM, CURSOR_SIDE_HYSTERESIS_EM, cursor_after};
    use crate::frame::{Frame, PixelGrid};
    use crate::kept::Kept;
    use crate::theme::{Mode, Theme};

    /// The cursor's values stay after it until the lane's far end is near, then before it until the cursor has moved
    /// back past the hysteresis; a cursor that moves about one place keeps them on one side.
    #[test]
    fn the_cursor_s_values_keep_one_side_and_flip_only_near_the_end() {
        let kept = Kept::default();
        let theme = Theme::of(Mode::Light);
        let em = f64::from(theme.tick_font().size);
        let f = Frame {
            rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 40.0)),
            o: Orientation::Horizontal,
            k: 1.0,
            pixels: PixelGrid::POINTS,
        };
        let flip = 1000.0 - f64::from(CURSOR_AFTER_ROOM_EM) * em;
        let back = 1000.0 - f64::from(CURSOR_AFTER_ROOM_EM + CURSOR_SIDE_HYSTERESIS_EM) * em;
        let sides: Vec<bool> = [
            10.0,
            600.0,
            flip - 1.0,
            flip + 1.0,
            flip - 1.0,
            back + 1.0,
            flip + 1.0,
            back - 1.0,
            flip - 1.0,
        ]
        .into_iter()
        .map(|along| cursor_after(&kept, &f, &theme, along))
        .collect();
        assert_eq!(sides, [true, true, true, false, false, false, false, true, true], "flip {flip}, back {back}");
        let other = Frame { rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 40.0)), ..f };
        assert!(cursor_after(&kept, &other, &theme, 10.0), "another axis keeps its own side");
        assert!(
            cursor_after(&Kept::default(), &f, &theme, flip - 1.0),
            "another timeline over the same points keeps its own side"
        );
    }
}
