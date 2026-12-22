//! A heat-map lane drawn with egui's painter (TL-223): its raster as a texture over the lane, nothing on the GPU, and the
//! fixed axis' ticks and the levels' range in the lane's head.
//!
//! The texture is [Kept] by the timeline that draws the lane while the lane's layout stands; a new layout uploads its
//! raster again.

use egui::{Align2, Color32, ColorImage, Painter, Pos2, Rect, Stroke, pos2, vec2};
use eventfull_store::LaneTrack;
use eventfull_view::Orientation;
use eventfull_view::heatmap::{ColourMap, HeatmapLane, HeatmapNote};

use crate::frame::{Frame, PixelGrid};
use crate::kept::Kept;
use crate::series::{PILL_INSET_PX, VALUE_TEXT_GAP_PX, VALUE_TICK_PX, edge_align};
use crate::theme::Theme;

/// Colours of the map a raster takes its levels' colours from: finer than a byte of each channel between two anchors.
const LUT_STEPS: usize = 4096;
/// How far in from the head's left edge the levels' range starts with time down, in points: where the name starts.
const RANGE_INSET_PX: f32 = 8.0;
/// How far down the head the levels' range starts with time down, in points: the line under the name's.
const RANGE_BELOW_NAME_PX: f32 = 24.0;
/// Room kept on each side of a note's text, in points.
const NOTE_INSET_PX: f32 = 4.0;

/// Draws `lane`'s raster over `body`, track `track`'s lane, time along `o`, in colour map `map`, and its note over its
/// span; `kept` holds its texture between frames.
///
/// A column per pixel, the picture moving by whole pixels as the view pans, the fixed axis running across as the lane's
/// direction says (TL-270).
pub fn paint(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    (theme, map): (&Theme, ColourMap),
    lane: &HeatmapLane,
    (kept, track): (&Kept, LaneTrack),
) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(body));
    paint_raster(&painter, (body, o), map, lane, (kept, track));
    if let Some(note) = &lane.note {
        paint_note(&painter, (body, o), theme, note);
    }
}

/// Draws `lane`'s raster in colour map `map` over `body`, time along `o`, its start on a whole pixel: every column moves
/// by the same whole pixels as the view pans. Nothing without a column or a row.
fn paint_raster(painter: &Painter, (body, o): (Rect, Orientation), map: ColourMap, lane: &HeatmapLane, (kept, track): (&Kept, LaneTrack)) {
    if lane.columns == 0 || lane.rows == 0 {
        return;
    }
    let ctx = painter.ctx();
    let side = ctx.input(|i| i.max_texture_side);
    let texture = kept.raster(ctx, track, (lane.version, map), || raster(lane, (o, map), side));
    let frame = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let along = lane.columns as f64 * lane.column_px;
    let rect = frame
        .on_pixels(ctx.pixels_per_point(), lane.start_px)
        .rect(lane.start_px, lane.start_px + along, 0.0, frame.thick());
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture, rect, uv, Color32::WHITE);
}

/// Draws a producer's `note` over its span of `body`, time along `o`: the span filled between two edges, its text
/// wrapped to the span and centred where it fits.
fn paint_note(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, note: &HeatmapNote) {
    #[expect(clippy::cast_possible_truncation, reason = "points of a lane")]
    let (from, to) = (note.along.0 as f32, note.along.1 as f32);
    let span = match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(body.min.x + from..=body.min.x + to, body.y_range()),
        Orientation::Vertical => Rect::from_x_y_ranges(body.x_range(), body.min.y + from..=body.min.y + to),
    };
    let c = &theme.colors;
    painter.rect(span, egui::CornerRadius::ZERO, c.stripe, Stroke::new(1.0, c.ink4), egui::StrokeKind::Inside);
    let room = span.intersect(body);
    let galley = painter.layout(note.text.clone(), theme.tick_font(), c.ink3, room.width() - 2.0 * NOTE_INSET_PX);
    if galley.size().x + 2.0 * NOTE_INSET_PX > room.width() || galley.size().y > room.height() {
        return;
    }
    painter.galley(room.center() - galley.size() / 2.0, galley, c.ink3);
}

/// `lane`'s raster in colour map `map` as an image laid as the lane is on screen, at most `side` pixels each way: a
/// larger raster is sampled, a cell in each pixel.
fn raster(lane: &HeatmapLane, (o, map): (Orientation, ColourMap), side: usize) -> ColorImage {
    let (along, across) = (lane.columns.min(side).max(1), lane.rows.min(side).max(1));
    // the map's colours at LUT_STEPS points along it: a level takes the nearest (TL-231)
    let lut: Vec<Color32> = (0..LUT_STEPS)
        .map(|k| {
            map.colour(k as f64 / (LUT_STEPS - 1) as f64)
                .map_or(Color32::TRANSPARENT, |[r, g, b]| Color32::from_rgb(r, g, b))
        })
        .collect();
    #[expect(clippy::cast_possible_truncation, reason = "levels are f32: the range's ends and span in theirs")]
    let (lo, steps) = (lane.range.lo as f32, (LUT_STEPS - 1) as f32 / (lane.range.hi - lane.range.lo) as f32);
    let colour = |l: f32| {
        // a NaN level, no colour, casts to step 0 and is told apart after
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a step of the table, held to it"
        )]
        let k = ((l - lo) * steps + 0.5).clamp(0.0, (LUT_STEPS - 1) as f32) as usize;
        if l.is_nan() {
            Color32::TRANSPARENT
        } else {
            lut.get(k).copied().unwrap_or(Color32::TRANSPARENT)
        }
    };
    let columns: Vec<usize> = (0..along).map(|x| x * lane.columns / along).collect();
    // row 0 is the low end: the image's first line or column where the lane starts with it, else its last
    let first = lane.direction.low_end_first(o);
    let row = |y: usize| (if first { y } else { across - 1 - y }) * lane.rows / across;
    let line = |r: usize| lane.levels.get(r * lane.columns..(r + 1) * lane.columns).unwrap_or_default();
    let mut pixels = Vec::with_capacity(along * across);
    let size = match o {
        Orientation::Horizontal => {
            for y in 0..across {
                let line = line(row(y));
                if along == lane.columns {
                    pixels.extend(line.iter().map(|l| colour(*l)));
                } else {
                    pixels.extend(columns.iter().map(|c| line.get(*c).copied().map_or(Color32::TRANSPARENT, colour)));
                }
            }
            [along, across]
        }
        Orientation::Vertical => {
            let lines: Vec<&[f32]> = (0..across).map(|y| line(row(y))).collect();
            for c in &columns {
                pixels.extend(lines.iter().map(|l| l.get(*c).copied().map_or(Color32::TRANSPARENT, colour)));
            }
            [across, along]
        }
    };
    ColorImage::new(size, pixels)
}

/// Draws `lane`'s fixed axis in `head`, the lane's head: a tick and a text per coordinate tick at the head's edge
/// toward the lane, and the levels' range in its corner.
pub fn paint_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, lane: &HeatmapLane) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    let (a0, a1) = match o {
        Orientation::Horizontal => (head.top(), head.bottom()),
        Orientation::Vertical => (head.left(), head.right()),
    };
    for t in &lane.ticks {
        #[expect(clippy::cast_possible_truncation, reason = "a share of the head")]
        let across = lane.direction.across(t.at, o) as f32;
        let (p, q, text, align, a) = match o {
            Orientation::Horizontal => {
                let y = (head.top() + across * head.height()).round() + 0.5;
                let x = head.right();
                let text = Pos2::new(x - VALUE_TICK_PX - VALUE_TEXT_GAP_PX, y);
                (Pos2::new(x - VALUE_TICK_PX, y), Pos2::new(x, y), text, Align2::RIGHT_CENTER, y)
            }
            Orientation::Vertical => {
                let x = (head.left() + across * head.width()).round() + 0.5;
                let y = head.bottom();
                let text = Pos2::new(x, y - VALUE_TICK_PX - VALUE_TEXT_GAP_PX);
                (Pos2::new(x, y - VALUE_TICK_PX), Pos2::new(x, y), text, Align2::CENTER_BOTTOM, x)
            }
        };
        painter.line_segment([p, q], stroke);
        // the end ticks' texts stay inside the head: the outer ones lean inwards
        let align = edge_align(o, align, a, (a0, a1));
        painter.text(text, align, &t.text, theme.tick_font(), theme.colors.ink3);
    }
    // in the head's free corner: below the name with time along, under the name's line with time down
    let (at, align) = match o {
        Orientation::Horizontal => (head.left_bottom() + vec2(PILL_INSET_PX, -PILL_INSET_PX), Align2::LEFT_BOTTOM),
        Orientation::Vertical => (head.left_top() + vec2(RANGE_INSET_PX, RANGE_BELOW_NAME_PX), Align2::LEFT_TOP),
    };
    painter.text(at, align, range_text(lane), theme.tick_font(), theme.colors.ink3);
}

/// The levels' range as the head writes it: "−95 to −20 dB".
fn range_text(lane: &HeatmapLane) -> String {
    let unit = lane.range.scale.unit(&lane.unit);
    let number = |v: f64| format!("{v:.0}").replace('-', "\u{2212}");
    let sep = if unit.is_empty() { "" } else { " " };
    format!("{} to {}{sep}{unit}", number(lane.range.lo), number(lane.range.hi))
}

/// How far in from the head's right edge the axis' texts reach with time across, tick and gap included: the room a
/// lane's name leaves free beside them. Zero without a tick.
pub fn axis_room(painter: &Painter, theme: &Theme, lane: &HeatmapLane) -> f32 {
    let widest = lane
        .ticks
        .iter()
        .map(|t| painter.layout_no_wrap(t.text.clone(), theme.tick_font(), theme.colors.ink3).size().x)
        .fold(0.0_f32, f32::max);
    if widest > 0.0 {
        widest + VALUE_TICK_PX + VALUE_TEXT_GAP_PX
    } else {
        0.0
    }
}
