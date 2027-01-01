//! An icon lane's icons drawn with egui's painter (TL-162): each icon's renderer through [EguiIcons], the icon at the
//! cursor on a wash in an outline of the accent, a dash where the track has no data.
//!
//! An event's icon that stands for items folded into it has a faint second frame behind it, and its room to the next
//! icon is the renderer's to draw beside it (TL-203).

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextFormat, pos2, vec2};
use eventfull_core::TrackId;
use eventfull_orientation::{Fault, Pose, Turn};
use eventfull_view::Orientation;
use eventfull_view::colour::{Axis, LaneColour};
use eventfull_view::icons::{IconLane, IconPainter, IconPoint, IconRect, IconStroke, IconStyle, Rgba, paint_axes, paint_pose};

use crate::models::{ModelAsk, ModelProvider};
use crate::series::layer_colour;
use crate::surface::Layer;
use crate::theme::Theme;

/// The width of an icon's main line, in points.
pub const ICON_LINE_PX: f32 = 1.5;

/// How far the cursor's outline lies outside its icon, in points.
const CURSOR_OUTSET_PX: f32 = 2.0;

/// How far the frame behind an icon that stands for folded items lies from it, along and against the axis, in
/// points (TL-203).
const FOLDED_OFFSET_PX: f32 = 2.0;

/// A colour of the view model in egui's.
fn colour(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// An egui colour in the view model's.
fn rgba(c: Color32) -> Rgba {
    Rgba(c.to_srgba_unmultiplied())
}

fn pos(p: IconPoint) -> Pos2 {
    pos2(p[0], p[1])
}

fn stroke(s: IconStroke) -> Stroke {
    Stroke::new(s.width, colour(s.colour))
}

/// An [IconPainter] over egui's painter: what a renderer draws goes to the painter, clipped as it is.
pub struct EguiIcons<'a> {
    painter: &'a Painter,
    /// What draws a turned model, and the track it is of; without it the axes are drawn.
    models: Option<(TrackId, &'a mut dyn ModelProvider)>,
}

impl<'a> EguiIcons<'a> {
    /// Draws with `painter`.
    pub fn new(painter: &'a Painter) -> Self {
        Self { painter, models: None }
    }
}

impl IconPainter for EguiIcons<'_> {
    fn line(&mut self, from: IconPoint, to: IconPoint, s: IconStroke) {
        self.painter.line_segment([pos(from), pos(to)], stroke(s));
    }

    fn polyline(&mut self, points: &[IconPoint], closed: bool, s: IconStroke) {
        let points = points.iter().copied().map(pos).collect();
        let shape = if closed {
            Shape::closed_line(points, stroke(s))
        } else {
            Shape::line(points, stroke(s))
        };
        self.painter.add(shape);
    }

    fn polygon(&mut self, points: &[IconPoint], fill: Rgba) {
        self.painter
            .add(Shape::convex_polygon(points.iter().copied().map(pos).collect(), colour(fill), Stroke::NONE));
    }

    fn circle(&mut self, centre: IconPoint, radius: f32, fill: Option<Rgba>, s: Option<IconStroke>) {
        let fill = fill.map_or(Color32::TRANSPARENT, colour);
        self.painter.circle(pos(centre), radius, fill, s.map_or(Stroke::NONE, stroke));
    }

    fn rect(&mut self, r: IconRect, corner: f32, fill: Option<Rgba>, s: Option<IconStroke>) {
        let rect = Rect::from_min_max(pos(r.min), pos(r.max));
        let fill = fill.map_or(Color32::TRANSPARENT, colour);
        self.painter.rect(rect, corner, fill, s.map_or(Stroke::NONE, stroke), StrokeKind::Inside);
    }

    fn text(&mut self, centre: IconPoint, (size, max_width): (f32, f32), text: &str, c: Rgba) {
        let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(FontId::proportional(size), colour(c)));
        job.wrap = TextWrapping {
            max_width: max_width.max(1.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = self.painter.layout_job(job);
        let at = pos(centre) - galley.size() / 2.0;
        self.painter.galley(at, galley, colour(c));
    }

    fn model(&mut self, name: &str, turn: Turn, r: IconRect, style: &IconStyle) {
        let rect = Rect::from_min_max(pos(r.min), pos(r.max));
        let shape = self.models.as_mut().and_then(|(track, m)| m.model(&ModelAsk { track: *track, name, turn, rect }));
        match shape {
            Some(shape) => {
                self.painter.add(shape);
            }
            None => paint_axes(self, turn, r, style),
        }
    }
}

/// The style of `lane`'s icons as `layer` colours it: its lane colour, else the category palette's.
fn style(theme: &Theme, layer: Layer) -> IconStyle {
    let c = theme.colors;
    let lane = layer_colour(theme, layer, 0, &[]);
    IconStyle {
        colour: rgba(lane),
        value: rgba(lane),
        ink: rgba(c.ink),
        faint: rgba(c.ink3),
        background: rgba(c.bg),
        axes: Axis::ALL.map(|a| rgba(c.lane(LaneColour::palette(a.hue())))),
        line_px: ICON_LINE_PX,
        hairline_px: theme.sizes.hairline_px,
        at_cursor: false,
        beside: None,
    }
}

/// The colour of a state of colour category `k` in a lane drawn as `layer` says: its category's hue (TL-161), else
/// the category palette's.
fn value_colour(theme: &Theme, layer: Layer, k: u8) -> Color32 {
    match layer.colour {
        Some(l) => theme.colors.lane(l.colour.value(k)),
        None => crate::series::channel_colour(theme, usize::from(k)),
    }
}

/// Paints the icons of `lane` over `body` in the colours `layer` gives it.
///
/// `body`'s length along the axis and thickness across are the layout's. Each icon is drawn by the lane's renderer,
/// the cursor's on a wash in an outline. A turned model shows as its axes; a provider's
/// [models](crate::surface::SurfaceProvider::models) draw through [paint_lane](crate::surface::paint_lane).
pub fn paint(painter: &Painter, at: (Rect, Orientation), theme: &Theme, lane: &IconLane, layer: Layer) {
    paint_with(painter, at, theme, (lane, layer), None);
}

/// [paint] with the turned models drawn by `models`, whose [draw](ModelProvider::draw) the caller calls after.
pub(crate) fn paint_with(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    theme: &Theme,
    (lane, layer): (&IconLane, Layer),
    mut models: Option<(TrackId, &mut dyn ModelProvider)>,
) {
    let Some(renderer) = lane.renderer.as_deref() else { return };
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(body));
    let base = style(theme, layer);
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let side = lane.side_px as f32;
    for icon in &lane.icons {
        #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
        let along = icon.along as f32;
        let centre = match o {
            Orientation::Horizontal => pos2(body.left() + along, body.center().y),
            Orientation::Vertical => pos2(body.center().x, body.top() + along),
        };
        let rect = Rect::from_center_size(centre, vec2(side, side));
        if !painter.clip_rect().intersects(rect) {
            continue;
        }
        if icon.folded > 0 {
            let behind = match o {
                Orientation::Horizontal => vec2(FOLDED_OFFSET_PX, -FOLDED_OFFSET_PX),
                Orientation::Vertical => vec2(-FOLDED_OFFSET_PX, FOLDED_OFFSET_PX),
            };
            let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink3);
            painter.rect_stroke(rect.translate(behind), theme.sizes.corner_px, stroke, StrokeKind::Inside);
        }
        if icon.at_cursor {
            let ring = rect.expand(CURSOR_OUTSET_PX);
            let wash = theme.colors.wash;
            painter.rect(
                ring,
                theme.sizes.corner_px,
                wash,
                Stroke::new(theme.sizes.selection_px, theme.colors.accent),
                StrokeKind::Outside,
            );
        }
        let Some(value) = lane.value(icon) else {
            let dash = vec2(side / 4.0, 0.0);
            painter.line_segment([centre - dash, centre + dash], Stroke::new(theme.sizes.hairline_px, theme.colors.ink4));
            continue;
        };
        let style = IconStyle {
            value: value.category.map_or(base.value, |k| rgba(value_colour(theme, layer, k))),
            at_cursor: icon.at_cursor,
            beside: beside(rect, icon.room_px, o),
            ..base
        };
        let place = IconRect { min: [rect.min.x, rect.min.y], max: [rect.max.x, rect.max.y] };
        let models = models.as_mut().map(|(track, m)| (*track, &mut **m as &mut dyn ModelProvider));
        renderer.paint(&lane.track, &value, (place, &style), &mut EguiIcons { painter: &painter, models });
    }
}

/// The width of the axes' lines where a card shows them large, in points.
const LARGE_LINE_PX: f32 = 2.5;

/// Paints the thing called `name` as `pose` says it stands over `rect`, large in a card, through `models` or as its axes.
pub(crate) fn paint_turned(
    painter: &Painter,
    theme: &Theme,
    rect: Rect,
    (track, name, pose): (TrackId, &str, Result<Pose, Fault>),
    models: Option<&mut dyn ModelProvider>,
) {
    let models = models.map(|m| (track, m as &mut dyn ModelProvider));
    let style = IconStyle { line_px: LARGE_LINE_PX, ..style(theme, Layer::default()) };
    let place = IconRect { min: [rect.min.x, rect.min.y], max: [rect.max.x, rect.max.y] };
    paint_pose((name, pose), (place, &style), &mut EguiIcons { painter, models });
}

/// The room after `icon`, a square, `room_px` long along the axis of `o` and as thick across; none without room.
fn beside(icon: Rect, room_px: f64, o: Orientation) -> Option<IconRect> {
    #[expect(clippy::cast_possible_truncation, reason = "a length on screen")]
    let room = room_px as f32;
    if room < 1.0 {
        return None;
    }
    let r = match o {
        Orientation::Horizontal => Rect::from_min_size(icon.right_top(), vec2(room, icon.height())),
        Orientation::Vertical => Rect::from_min_size(icon.left_bottom(), vec2(icon.width(), room)),
    };
    Some(IconRect { min: [r.min.x, r.min.y], max: [r.max.x, r.max.y] })
}
