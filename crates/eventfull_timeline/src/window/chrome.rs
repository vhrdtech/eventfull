//! The window's parts, each painted from the arrangement.

use egui::{Align2, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use eventfull_view::arrange::{Arrangement, GroupHead, HeadStep, Slot, SlotKind};
use eventfull_view::ruler::RulerLayout;
use eventfull_view::{GroupKeyOwned, Orientation, Selection, ViewState};

use super::{LaneContent, WindowInput, rect};
use crate::cut;
use crate::head::{self, HeadGrid, HeadIcon, HeadState, LaneHead};
use crate::theme::Theme;
use eventfull_time::FloatSecs;

/// Room inside a cell before its text, in points.
pub(super) const PAD_PX: f32 = 8.0;
/// The settings gear's id within the window's.
pub(crate) const SETTINGS_KEY: &str = "eventfull-settings";
/// The orientation switch's cells, side by side.
const SWITCH_CELL_PX: (f32, f32) = (32.0, 20.0);
/// The scroll bar's thickness.
const SCROLL_BAR_PX: f32 = 4.0;
/// The shortest the scroll bar's thumb gets.
const SCROLL_THUMB_MIN_PX: f32 = 16.0;
/// The strip along the lanes' edge that takes a drag of the scroll bar, wider than the bar to be easy to hit.
pub(crate) const SCROLL_GRAB_PX: f32 = 12.0;
/// The dashes of the selection's edges.
const DASH_PX: (f32, f32) = (4.0, 3.0);

/// The lanes: their bodies through `content`, clipped to the lanes' area or the pinned area (TRK-20), a separator after
/// each; the view lanes' last, into `ui` (TL-202).
pub(super) fn lanes(
    ui: &mut Ui,
    (painter, origin, theme): (&Painter, Pos2, &Theme),
    (input, view): (&WindowInput, &mut ViewState),
    content: &mut dyn LaneContent,
) {
    let a = input.arrangement;
    let clip = painter.with_clip_rect(rect(origin, a.lanes_area()));
    let clip_of = |slot: &Slot| painter.with_clip_rect(rect(origin, a.clip_of(slot)));
    let c = &theme.colors;
    // the stripes count from the first scrolling lane: the pinned lanes move no stripe
    let pinned_n = a.slots.iter().take_while(|s| s.pinned).count();
    for (i, slot) in a.visible_slots() {
        let r = rect(origin, slot.body);
        let nth = if slot.pinned { i } else { i - pinned_n };
        let fill = match slot.kind {
            SlotKind::Track(_) | SlotKind::View(_) if nth % 2 == 1 => c.stripe,
            SlotKind::Track(_) | SlotKind::View(_) => c.bg,
            _ => c.surface,
        };
        let clip = clip_of(slot);
        clip.rect_filled(r, 0.0, fill);
        let (p0, p1) = match a.orientation {
            Orientation::Horizontal => (pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)),
            Orientation::Vertical => (pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())),
        };
        clip.line_segment([p0, p1], Stroke::new(theme.sizes.hairline_px, c.grid));
        content.background(&clip, slot, r, a.orientation);
    }
    let pinned = rect(origin, a.pinned);
    if pinned.is_positive() {
        divider(painter, theme, pinned, a.orientation);
    }
    // every body over every lane's background, so a body drawn in one pass for all lanes sits over them all
    content.bodies(&clip);
    for (_, slot) in a.visible_slots() {
        content.body(&clip_of(slot), slot, rect(origin, slot.body), a.orientation, input.axis);
    }
    for (_, slot) in a.visible_slots().filter(|(_, s)| s.view().is_some()) {
        let placed = (slot, rect(origin, slot.body), rect(origin, a.clip_of(slot)));
        content.view_body(ui, view, placed, input.axis);
    }
}

/// A line across the lanes at `along` points from their start, from `a0` to `a1` of the window across.
fn across_line(o: Orientation, body: Rect, along: f32) -> [Pos2; 2] {
    match o {
        Orientation::Horizontal => [pos2(body.left() + along, body.top()), pos2(body.left() + along, body.bottom())],
        Orientation::Vertical => [pos2(body.left(), body.top() + along), pos2(body.right(), body.top() + along)],
    }
}

/// The span of `body` from `along0` to `along1` points along time.
fn along_span(o: Orientation, body: Rect, along0: f32, along1: f32) -> Rect {
    match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(body.left() + along0..=body.left() + along1, body.y_range()),
        Orientation::Vertical => Rect::from_x_y_ranges(body.x_range(), body.top() + along0..=body.top() + along1),
    }
}

/// The selection's wash with dashed edges and the cursor's line, over the lanes and the marker column; a shaped
/// selection washes the marker column only.
pub(super) fn marks(painter: &Painter, origin: Pos2, theme: &Theme, (a, selection): (&Arrangement, &Selection), ruler: &RulerLayout) {
    let c = &theme.colors;
    let o = a.orientation;
    for part in [a.body, a.pinned, a.markers] {
        let body = rect(origin, part);
        let clip = painter.with_clip_rect(body);
        // a shape draws its own outline over the lanes (TL-207); the marker column keeps the range's wash
        if let Some(sel) = &ruler.selection
            && (part == a.markers || selection.shape().is_none())
        {
            let (a0, a1) = (sel.along0 as f32, sel.along1 as f32);
            let stroke = Stroke::new(theme.sizes.hairline_px, c.accent);
            washed(origin, (a, selection), (part == a.markers, body), |across| {
                clip.rect_filled(along_span(o, across, a0, a1), 0.0, c.accent_wash);
                for edge in [a0, a1] {
                    let line = across_line(o, across, edge.round() + 0.5);
                    clip.extend(egui::Shape::dashed_line(&line, stroke, DASH_PX.0, DASH_PX.1));
                }
            });
        }
        if let Some(flag) = &ruler.cursor {
            // a cursor at the lanes' end, as a sweep's write point (TL-197), keeps its line inside them
            let len = match o {
                Orientation::Horizontal => body.width(),
                Orientation::Vertical => body.height(),
            };
            let line = across_line(o, body, ((flag.along as f32).round() + 0.5).min(len - 0.5));
            clip.line_segment(line, Stroke::new(theme.sizes.hairline_px, c.accent));
        }
    }
}

/// Calls `each` where the selected range washes `body`: all of it for the marker column (`markers`) or a range over every track, else
/// the body of each visible lane showing a track it covers.
fn washed(origin: Pos2, (a, selection): (&Arrangement, &Selection), (markers, body): (bool, Rect), mut each: impl FnMut(Rect)) {
    if markers || selection.tracks().is_none() {
        each(body);
        return;
    }
    a.visible_slots()
        .filter(|(_, s)| s.tracks().iter().any(|t| selection.covers(t.track)))
        .for_each(|(_, s)| each(rect(origin, s.body)));
}

/// The skimmer another view's pointer gives (IX-1): a dashed line across the lanes and the marker column at the time
/// it points at, such as the XY view's point under the pointer (TL-150).
pub(super) fn skim(painter: &Painter, origin: Pos2, theme: &Theme, input: &WindowInput, view: &ViewState) {
    let a = input.arrangement;
    let Some(along) = view
        .skim_elsewhere()
        .and_then(|t| input.axis.offset_of(view.clock(), t))
        .and_then(|s| input.axis.along_at(s))
    else {
        return;
    };
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink2);
    for part in [a.body, a.pinned, a.markers] {
        let body = rect(origin, part);
        let line = across_line(a.orientation, body, (along as f32).round() + 0.5);
        painter.with_clip_rect(body).extend(egui::Shape::dashed_line(&line, stroke, DASH_PX.0, DASH_PX.1));
    }
}

/// The hover line (TL-188): a line across the lanes and the marker column at the time of the pointer `at`, while it is
/// over the lanes, the marker column or the ruler. Fainter than the cursor's line; it moves nothing. Gives where it
/// is, in points along time.
pub(super) fn hover_line(painter: &Painter, origin: Pos2, theme: &Theme, a: &Arrangement, at: Pos2) -> Option<f32> {
    let over = [a.body, a.pinned, a.markers, a.ruler].into_iter().any(|part| rect(origin, part).contains(at));
    let raised = a.raised.is_some_and(|r| rect(origin, r.shown).contains(at));
    if !over || raised {
        return None;
    }
    let along = a.along_at(at.x - origin.x, at.y - origin.y);
    let stroke = Stroke::new(theme.sizes.hover_line_px, theme.colors.hover_line);
    for part in [a.body, a.pinned, a.markers] {
        let body = rect(origin, part);
        painter
            .with_clip_rect(body)
            .line_segment(across_line(a.orientation, body, along.round() + 0.5), stroke);
    }
    Some(along)
}

/// The marker column (or lane): a numbered box per marker, its name beside it when the column shows names; nothing
/// while no marker exists, the arrangement giving it no room.
pub(super) fn markers(painter: &Painter, origin: Pos2, theme: &Theme, input: &WindowInput, view: &ViewState) {
    let a = input.arrangement;
    let c = &theme.colors;
    let area = rect(origin, a.markers);
    if !area.is_positive() {
        return;
    }
    painter.rect_filled(area, 0.0, c.surface);
    divider(painter, theme, area, a.orientation);
    let head = rect(origin, a.markers_head);
    painter.rect_filled(head, 0.0, c.surface);
    if !a.is_strip() {
        markers_title(painter, theme, head, a);
    }
    let clip = painter.with_clip_rect(area);
    let font = theme.label_bold_font();
    for m in input.markers {
        let Some(along) = input.axis.offset_of(view.clock(), m.tick).and_then(|s| input.axis.along_at(s)) else {
            continue;
        };
        let at = match a.orientation {
            Orientation::Horizontal => pos2(area.left() + along as f32, area.center().y),
            Orientation::Vertical => pos2(area.left() + 4.0, area.top() + along as f32),
        };
        let number = m.number.to_string();
        let galley = clip.layout_no_wrap(number, font.clone(), c.bg);
        let box_ = Rect::from_min_size(at - vec2(0.0, galley.size().y / 2.0 + 1.0), galley.size() + vec2(6.0, 2.0));
        clip.rect_filled(box_, 1.0, c.ink);
        clip.galley(box_.min + vec2(3.0, 1.0), galley, c.bg);
        if a.marker_names || a.orientation == Orientation::Horizontal {
            clip.text(box_.right_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, m.name, theme.label_font(), c.ink);
        }
    }
}

/// The marker column's name in its head cell `head`.
pub(super) fn markers_title(painter: &Painter, theme: &Theme, head: Rect, a: &Arrangement) {
    let title = if a.marker_names || a.orientation == Orientation::Horizontal {
        "▸ markers"
    } else {
        "▸"
    };
    painter.text(head.left_top() + vec2(PAD_PX, 6.0), Align2::LEFT_TOP, title, theme.ui_font(), theme.colors.ink3);
}

/// A divider on the side of `r` that faces the lanes.
fn divider(painter: &Painter, theme: &Theme, r: Rect, o: Orientation) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
    match o {
        Orientation::Horizontal => painter.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], stroke),
        Orientation::Vertical => painter.line_segment([pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())], stroke),
    };
}

/// The heads: the band's or column's ground, every visible slot's head through `content` and the group heads, which
/// fold on a click; the group clicked, if any.
pub(super) fn heads(
    ui: &mut Ui,
    (painter, origin, theme): (&Painter, Pos2, &Theme),
    a: &Arrangement,
    content: &mut dyn LaneContent,
) -> Option<GroupKeyOwned> {
    let c = &theme.colors;
    let area = rect(origin, a.heads);
    let pinned = rect(origin, a.pinned_head);
    painter.rect_filled(area, 0.0, c.surface);
    painter.rect_filled(pinned, 0.0, c.surface);
    if pinned.is_positive() {
        divider(painter, theme, pinned, a.orientation);
    }
    for (_, slot) in a.visible_slots() {
        let r = rect(origin, slot.head);
        let clip = painter.with_clip_rect(rect(origin, a.head_clip_of(slot)));
        if !matches!(slot.kind, SlotKind::Group { .. }) {
            content.head_ui(ui, &clip, slot, r, a.orientation);
        }
        let stroke = Stroke::new(theme.sizes.hairline_px, c.grid);
        match a.orientation {
            Orientation::Horizontal => clip.line_segment([pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)], stroke),
            Orientation::Vertical => clip.line_segment([pos2(r.right() - 0.5, r.top()), pos2(r.right() - 0.5, r.bottom())], stroke),
        };
    }
    let mut toggled = None;
    for (i, g) in a.groups.iter().enumerate() {
        let row = a.slots.get(g.slots.start);
        // the row of a group in a group that folds or opens slides with its lanes (TL-269)
        let cut = row
            .filter(|s| a.orientation == Orientation::Horizontal || matches!(s.kind, SlotKind::Group { .. }))
            .map_or(area, |s| rect(origin, a.head_clip_of(s)));
        let (r, shown) = (rect(origin, g.area), rect(origin, g.area).intersect(cut));
        if !shown.is_positive() {
            continue;
        }
        let clip = painter.with_clip_rect(cut);
        let own = row.filter(|_| g.collapsed);
        let lanes = match own.map_or(0, |s| s.tracks().len()) {
            1 => "1 lane".to_owned(),
            n => format!("{n} lanes"),
        };
        let light = HeadGrid::of(a.head_step, (r, a.orientation), g.depth, false).light;
        let state = own.and_then(|s| content.folded_state(s, light));
        let cut = group_head(&clip, theme, (g, &lanes, state), (r, a.orientation), a.head_step);
        let id = ui.id().with(("eventfull-group-head", i));
        let mut resp = ui.interact(shown, id, Sense::click());
        if cut {
            // the name cut short in the head shows whole on hover
            resp = resp.on_hover_text_at_pointer(&g.label);
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("group {}", g.label)));
        if resp.clicked() {
            toggled = Some(g.key.clone());
        }
    }
    let line = Stroke::new(theme.sizes.hairline_px, c.line);
    match a.orientation {
        Orientation::Horizontal => {
            painter.line_segment([pos2(area.right() - 0.5, area.top()), pos2(area.right() - 0.5, area.bottom())], line)
        }
        Orientation::Vertical => {
            painter.line_segment([pos2(area.left(), area.bottom() - 0.5), pos2(area.right(), area.bottom() - 0.5)], line)
        }
    };
    toggled
}

/// One group's head: a chevron and its name, and folded the most pressing `state` of its lanes with their number,
/// `lanes` in words (TL-313). A folded group's column with time down has its name written down it. In a strip (TL-314)
/// the lanes' number is left out. Whether the name was cut to fit.
fn group_head(
    painter: &Painter,
    theme: &Theme,
    (g, lanes, state): (&GroupHead, &str, Option<HeadState>),
    (r, o): (Rect, Orientation),
    step: HeadStep,
) -> bool {
    let c = &theme.colors;
    let icon = if g.collapsed { HeadIcon::Unfold } else { HeadIcon::Fold };
    let font = theme.caption_font();
    let head = LaneHead {
        font: Some(&font),
        step,
        depth: g.depth,
        state,
        value: (g.collapsed && step == HeadStep::Full).then_some((lanes, c.ink3)),
        ..LaneHead::new(icon, &g.label)
    };
    let cut = head::paint(painter, theme, &head, (r, o)).cut.is_some();
    if o == Orientation::Vertical && !g.collapsed {
        let stroke = Stroke::new(theme.sizes.hairline_px, c.line);
        painter.line_segment([pos2(r.left() + 0.5, r.top()), pos2(r.left() + 0.5, r.bottom())], stroke);
        painter.line_segment(
            [pos2(r.left(), r.bottom() - 0.5), pos2(r.right(), r.bottom() - 0.5)],
            Stroke::new(theme.sizes.hairline_px, c.grid),
        );
    }
    cut
}

/// The overview strip: its ground, the host's content, the window's box over the run, and its name.
pub(super) fn overview(
    painter: &Painter,
    origin: Pos2,
    theme: &Theme,
    input: &WindowInput,
    view: &ViewState,
    content: &mut dyn LaneContent,
) {
    let a = input.arrangement;
    let c = &theme.colors;
    let strip = rect(origin, a.overview);
    painter.rect_filled(strip, 0.0, c.surface);
    // down the right edge, it runs along its height
    let down = a.overview_down;
    let clip = painter.with_clip_rect(strip);
    content.overview(&clip, strip, if down { Orientation::Vertical } else { Orientation::Horizontal });
    if let Some(run) = input.run
        && let Some(b) = window_box(strip, down, view, run)
    {
        let b = if down {
            b.shrink2(vec2(2.0, 0.0))
        } else {
            b.shrink2(vec2(0.0, 2.0))
        };
        painter.rect_stroke(b, 1.0, Stroke::new(theme.sizes.emphasis_px, c.accent), egui::StrokeKind::Inside);
    }
    let edge = Stroke::new(theme.sizes.hairline_px, c.line);
    if down {
        painter.line_segment([pos2(strip.left() + 0.5, strip.top()), pos2(strip.left() + 0.5, strip.bottom())], edge);
    } else {
        painter.line_segment([pos2(strip.left(), strip.bottom() - 0.5), pos2(strip.right(), strip.bottom() - 0.5)], edge);
    }
}

/// The view's window as a box over `strip`, which shows `run`; at least 3 points long.
pub(super) fn window_box(strip: Rect, down: bool, view: &ViewState, run: eventfull_time::TickSpan) -> Option<Rect> {
    let w = view.window();
    let (r0, r1) = (w.offset_of(view.clock(), run.start()).ok()?, w.offset_of(view.clock(), run.end()).ok()?);
    if r1.get() <= r0.get() {
        return None;
    }
    let len = f64::from(if down { strip.height() } else { strip.width() });
    let at = |s: FloatSecs| ((s - r0).get() / (r1 - r0).get()).clamp(0.0, 1.0) * len;
    let (a0, a1) = (at(w.start()) as f32, at(w.end()) as f32);
    let a1 = a1.max(a0 + 3.0);
    Some(if down {
        Rect::from_x_y_ranges(strip.x_range(), strip.top() + a0..=strip.top() + a1)
    } else {
        Rect::from_x_y_ranges(strip.left() + a0..=strip.left() + a1, strip.y_range())
    })
}

/// The head cell of an overview down the side, blank.
pub(super) fn overview_head(painter: &Painter, (origin, theme): (Pos2, &Theme), a: &Arrangement) {
    let edge = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
    let head = rect(origin, a.overview_head);
    if head.is_positive() {
        painter.rect_filled(head, 0.0, theme.colors.surface);
        painter.line_segment([pos2(head.left() + 0.5, head.top()), pos2(head.left() + 0.5, head.bottom())], edge);
        painter.line_segment([pos2(head.left(), head.bottom() - 0.5), pos2(head.right(), head.bottom() - 0.5)], edge);
    }
}

/// The brand cell `cell` at the top left: the orientation switch (S1), `title` cut to fit ("eventfull" where it is empty), its
/// whole form the tooltip of a cut one, and the gear.
///
/// Answers the orientation picked, if any, and the gear's response.
///
/// The switch comes first, `start` points into the cell, so it sits on the same points in both orientations; the name
/// follows, left out where the cell is too narrow for it; the settings gear, where asked for, sits at the cell's right
/// end.
pub(super) fn brand(
    ui: &Ui,
    painter: &Painter,
    theme: &Theme,
    (cell, start, now): (Rect, f32, Orientation),
    (title, gear): (&str, bool),
) -> (Option<Orientation>, Option<egui::Response>) {
    let c = &theme.colors;
    let edge = Stroke::new(theme.sizes.hairline_px, c.line);
    if !cell.is_positive() {
        return (None, None);
    }
    painter.rect_filled(cell, 0.0, c.surface);
    let mid = cell.center().y;
    let size = vec2(SWITCH_CELL_PX.0, SWITCH_CELL_PX.1);
    let first = pos2(cell.left() + start, mid - size.y / 2.0);
    let cells = [
        Rect::from_min_size(first, size),
        Rect::from_min_size(first + vec2(size.x, 0.0), size),
    ];
    // the settings gear: a third cell of the switch's group, where the cell has room for it
    let gear = gear.then(|| Rect::from_min_size(cells[1].right_top(), size)).filter(|g| cell.contains_rect(*g));
    let group_end = gear.unwrap_or(cells[1]).right();
    let mark = Rect::from_min_size(pos2(group_end + 12.0, mid - 7.0), vec2(3.0, 14.0));
    painter.rect_filled(mark, 0.0, c.accent);
    let mut name = mark;
    let full = if title.is_empty() { "eventfull" } else { title };
    let left = mark.right() + 5.0;
    let room = cell.right() - PAD_PX - left;
    let (shown, cut) = cut::fit(painter, full, &theme.caption_font(), room);
    let galley = painter.layout_no_wrap(shown, theme.caption_font(), c.ink);
    let at = pos2(left, mid - galley.size().y / 2.0);
    if galley.size().x <= room {
        name = name.union(Rect::from_min_size(at, galley.size()));
        painter.galley(at, galley, c.ink);
    }
    let resp = ui.interact(name.expand(3.0), ui.id().with("eventfull-name"), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, full));
    if cut {
        resp.on_hover_text(full);
    }
    let mut picked = None;
    for (k, (o, glyph, what)) in [
        (Orientation::Horizontal, "⟶", "time across"),
        (Orientation::Vertical, "↓", "time down"),
    ]
    .into_iter()
    .enumerate()
    {
        let Some(&r) = cells.get(k) else { continue };
        let on = now == o;
        let (fill, ink) = if on { (c.ink, c.bg) } else { (c.bg, c.ink3) };
        painter.rect(r, 2.0, fill, Stroke::new(theme.sizes.hairline_px, c.line), egui::StrokeKind::Inside);
        painter.text(r.center(), Align2::CENTER_CENTER, glyph, theme.ui_font(), ink);
        let resp = ui.interact(r, ui.id().with(("eventfull-orientation", k)), Sense::click()).on_hover_text(what);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, what));
        if resp.clicked() && !on {
            picked = Some(o);
        }
    }
    painter.line_segment([pos2(cell.left(), cell.bottom() - 0.5), pos2(cell.right(), cell.bottom() - 0.5)], edge);
    (picked, gear.map(|r| gear_button(ui, painter, theme, r)))
}

/// The settings gear at `r`: a toothed wheel, lit while hovered or while its popover is open.
fn gear_button(ui: &Ui, painter: &Painter, theme: &Theme, r: Rect) -> egui::Response {
    let c = &theme.colors;
    let resp = ui.interact(r, ui.id().with(SETTINGS_KEY), Sense::click()).on_hover_text("View settings");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::widget::SETTINGS_LABEL));
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp)) || crate::widget::settings_open(&resp);
    let ink = if resp.hovered() || open { c.ink } else { c.ink3 };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect(
        r,
        2.0,
        c.bg,
        Stroke::new(theme.sizes.hairline_px, if open { c.accent } else { c.line }),
        egui::StrokeKind::Inside,
    );
    let (centre, radius) = (r.center(), r.height().min(r.width()) * 0.22);
    let stroke = Stroke::new(1.5, ink);
    painter.circle_stroke(centre, radius, stroke);
    for k in 0..GEAR_TEETH {
        #[expect(clippy::cast_precision_loss, reason = "a tooth's place on the wheel")]
        let angle = k as f32 * std::f32::consts::TAU / GEAR_TEETH as f32;
        let dir = vec2(angle.cos(), angle.sin());
        painter.line_segment([centre + dir * radius, centre + dir * radius * 1.6], stroke);
    }
    resp
}

/// The gear's teeth.
const GEAR_TEETH: usize = 8;

/// The chips and the scroll bar of lanes that overflow; each moves `scroll` for the next frame.
///
/// The "+N lanes ⌄" ("+N lanes ›" with time down) chip sits over the heads where lanes continue past the far edge and
/// scrolls a page on when clicked; the "+N lanes ⌃" ("‹ +N lanes") chip sits at the near edge where lanes were
/// scrolled past and scrolls a page back. The scroll bar takes a drag.
pub(super) fn overflow(ui: &Ui, painter: &Painter, origin: Pos2, theme: &Theme, a: &Arrangement, scroll: &mut f32) {
    if a.after > 0 && more_chip(ui, painter, (origin, theme), a, Edge::Far) {
        *scroll = a.page_on();
    }
    if a.before > 0 && more_chip(ui, painter, (origin, theme), a, Edge::Near) {
        *scroll = a.page_back();
    }
    let s = a.scroll;
    if s.max > 0.0 && s.content > 0.0 {
        scroll_bar(ui, painter, origin, theme, a, scroll);
    }
}

/// Which edge of the lanes across a chip stands at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// The top, or the left with time down: lanes scrolled past.
    Near,
    /// The bottom, or the right with time down: lanes still to come.
    Far,
}

/// A chip of lanes past `edge` at the heads' corner there; whether it was clicked.
fn more_chip(ui: &Ui, painter: &Painter, (origin, theme): (Pos2, &Theme), a: &Arrangement, edge: Edge) -> bool {
    let c = &theme.colors;
    let heads = rect(origin, a.heads);
    let (text, anchor, at, what) = match (a.orientation, edge) {
        (Orientation::Vertical, Edge::Far) => (
            format!("+{} lanes ›", a.after),
            Align2::RIGHT_TOP,
            heads.right_top() + vec2(-4.0, 4.0),
            "Scroll right a page: the lanes past the right edge come in",
        ),
        (Orientation::Vertical, Edge::Near) => (
            format!("‹ +{} lanes", a.before),
            Align2::LEFT_TOP,
            heads.left_top() + vec2(4.0, 4.0),
            "Scroll left a page: the lanes past the left edge come back",
        ),
        (Orientation::Horizontal, Edge::Far) => (
            format!("+{} lanes ⌄", a.after),
            Align2::RIGHT_BOTTOM,
            heads.right_bottom() + vec2(-6.0, -3.0),
            "Scroll down a page: the lanes past the bottom edge come in",
        ),
        (Orientation::Horizontal, Edge::Near) => (
            format!("+{} lanes ⌃", a.before),
            Align2::RIGHT_TOP,
            heads.right_top() + vec2(-6.0, 3.0),
            "Scroll up a page: the lanes past the top edge come back",
        ),
    };
    let whole = painter.layout_no_wrap(text.clone(), theme.ui_font(), c.ink2);
    // the words go where a strip has no room for them (TL-314)
    let galley = if a.orientation == Orientation::Horizontal && whole.size().x + 2.0 * PAD_PX > heads.width() {
        painter.layout_no_wrap(text.replace(" lanes", ""), theme.ui_font(), c.ink2)
    } else {
        whole
    };
    let r = anchor.anchor_size(at, galley.size()).expand2(vec2(5.0, 2.0));
    let id = ui.id().with(("eventfull-window-more", edge == Edge::Near));
    let resp = ui.interact(r, id, Sense::click()).on_hover_text(what);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &text));
    let (line, ink) = if resp.hovered() { (c.accent, c.ink) } else { (c.line, c.ink2) };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect(r, 3.0, c.raised, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
    painter.galley(r.min + vec2(5.0, 2.0), galley, ink);
    resp.clicked()
}

/// Where the scroll bar takes the pointer: along the far edge of the lanes that scroll.
fn scroll_track(origin: Pos2, a: &Arrangement) -> Rect {
    let body = rect(origin, a.body);
    match a.orientation {
        Orientation::Vertical => Rect::from_x_y_ranges(body.x_range(), body.bottom() - SCROLL_GRAB_PX..=body.bottom()),
        Orientation::Horizontal => Rect::from_x_y_ranges(body.right() - SCROLL_GRAB_PX..=body.right(), body.y_range()),
    }
}

/// What of `r`, a part of a lane's body, lies clear of the scroll bar where there is one.
pub(crate) fn clear_of_scroll_bar(r: Rect, origin: Pos2, a: &Arrangement) -> Rect {
    let track = scroll_track(origin, a);
    if a.scroll.max <= 0.0 || !track.intersects(r) {
        return r;
    }
    match a.orientation {
        Orientation::Vertical => r.with_max_y(r.bottom().min(track.top())),
        Orientation::Horizontal => r.with_max_x(r.right().min(track.left())),
    }
}

/// The scroll bar along the lanes' far edge, thicker while hovered or dragged; a drag moves `scroll` so the thumb
/// follows the pointer.
fn scroll_bar(ui: &Ui, painter: &Painter, origin: Pos2, theme: &Theme, a: &Arrangement, scroll: &mut f32) {
    let c = &theme.colors;
    let body = rect(origin, a.body);
    let s = a.scroll;
    let (len, start) = match a.orientation {
        Orientation::Vertical => (body.width(), body.left()),
        Orientation::Horizontal => (body.height(), body.top()),
    };
    let thumb = (s.view / s.content * len).max(SCROLL_THUMB_MIN_PX).min(len);
    let at = start + s.offset / s.max * (len - thumb);
    let track = scroll_track(origin, a);
    let resp = ui.interact(track, ui.id().with("eventfull-window-scroll"), Sense::drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "lanes scroll bar"));
    let active = resp.hovered() || resp.dragged();
    let (thick, ink) = if active {
        (SCROLL_BAR_PX * 1.5, c.ink3)
    } else {
        (SCROLL_BAR_PX, c.ink4)
    };
    let (bar, d) = match a.orientation {
        Orientation::Vertical => (Rect::from_min_size(pos2(at, body.bottom() - thick - 2.0), vec2(thumb, thick)), resp.drag_delta().x),
        Orientation::Horizontal => (Rect::from_min_size(pos2(body.right() - thick - 2.0, at), vec2(thick, thumb)), resp.drag_delta().y),
    };
    painter.rect_filled(bar, thick / 2.0, ink);
    if resp.dragged_by(egui::PointerButton::Primary) && d != 0.0 && len > thumb {
        // the thumb's travel spans the whole scroll
        *scroll = a.clamp_scroll(*scroll + d * s.max / (len - thumb));
    }
}
