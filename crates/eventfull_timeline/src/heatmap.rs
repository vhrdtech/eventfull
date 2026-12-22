//! A heat-map lane drawn with egui's painter (TL-223): its raster as a texture over the lane, nothing on the GPU, and the
//! fixed axis' ticks in the lane's head.
//!
//! The texture is kept in egui's memory per track and painter layer while the lane's layout stands; a new layout
//! uploads its raster again.

use egui::{Color32, ColorImage, Id, Painter, Rect, Stroke, TextureHandle, TextureOptions, pos2};
use eventfull_store::LaneTrack;
use eventfull_view::Orientation;
use eventfull_view::heatmap::{ColourMap, HeatmapLane, HeatmapNote};

use crate::cut::Cut;
use crate::frame::{Frame, PixelGrid};
use crate::head::scale::{self, ScaleMark, ScaleMarkKind};
use crate::theme::Theme;

/// Colours of the map a raster takes its levels' colours from: finer than a byte of each channel between two anchors.
const LUT_STEPS: usize = 4096;
/// Room kept on each side of a note's text, in points.
const NOTE_INSET_PX: f32 = 4.0;

/// A lane's texture as last uploaded: the layout it shows, by [HeatmapLane::version], in the colours of `map`.
#[derive(Clone)]
struct Uploaded {
    version: u64,
    map: ColourMap,
    texture: TextureHandle,
}

/// Draws `lane`'s raster over `body`, track `track`'s lane, time along `o`, in colour map `map`, and its note over its
/// span.
///
/// A column per pixel, the picture moving by whole pixels as the view pans, the fixed axis running across as the lane's
/// direction says (TL-270).
pub fn paint(painter: &Painter, (body, o): (Rect, Orientation), (theme, map): (&Theme, ColourMap), lane: &HeatmapLane, track: LaneTrack) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(body));
    paint_raster(&painter, (body, o), map, lane, track);
    if let Some(note) = &lane.note {
        paint_note(&painter, (body, o), theme, note);
    }
}

/// Draws `lane`'s raster in colour map `map` over `body`, time along `o`, its start on a whole pixel: every column moves
/// by the same whole pixels as the view pans. Nothing without a column or a row.
fn paint_raster(painter: &Painter, (body, o): (Rect, Orientation), map: ColourMap, lane: &HeatmapLane, track: LaneTrack) {
    if lane.columns == 0 || lane.rows == 0 {
        return;
    }
    let ctx = painter.ctx();
    let id = Id::new(("eventfull_heatmap", track, painter.layer_id()));
    let kept = ctx.data(|d| d.get_temp::<Uploaded>(id)).filter(|u| (u.version, u.map) == (lane.version, map));
    let texture = if let Some(u) = kept {
        u.texture
    } else {
        let side = ctx.input(|i| i.max_texture_side);
        let image = raster(lane, (o, map), side);
        let texture = if let Some(mut u) = ctx.data(|d| d.get_temp::<Uploaded>(id)) {
            u.texture.set(image, TextureOptions::NEAREST);
            u.texture
        } else {
            ctx.load_texture(format!("eventfull heat map {track:?}"), image, TextureOptions::NEAREST)
        };
        ctx.data_mut(|d| d.insert_temp(id, Uploaded { version: lane.version, map, texture: texture.clone() }));
        texture
    };
    let frame = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let along = lane.columns as f64 * lane.column_px;
    let rect = frame
        .on_pixels(ctx.pixels_per_point(), lane.start_px)
        .rect(lane.start_px, lane.start_px + along, 0.0, frame.thick());
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.id(), rect, uv, Color32::WHITE);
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
/// toward the lane. The texts it cut, for [crate::cut::show].
pub fn paint_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, lane: &HeatmapLane) -> Vec<Cut> {
    let thick = match o {
        Orientation::Horizontal => head.height(),
        Orientation::Vertical => head.width(),
    };
    let marks = lane.ticks.iter().map(|t| ScaleMark {
        #[expect(clippy::cast_possible_truncation, reason = "a share of the head")]
        across: lane.direction.across(t.at, o) as f32 * thick,
        text: &t.text,
        kind: ScaleMarkKind::Value { within: (0.0, thick) },
    });
    scale::cuts(scale::paint(painter, (head, o), theme, marks))
}

/// The lowest and the highest level `lane` colours, as its head's legend writes them: "−95", "−20 dB".
pub fn level_range(lane: &HeatmapLane) -> (String, String) {
    let unit = lane.range.scale.unit(&lane.unit);
    let number = |v: f64| format!("{v:.0}").replace('-', "\u{2212}");
    let sep = if unit.is_empty() { "" } else { " " };
    (number(lane.range.lo), format!("{}{sep}{unit}", number(lane.range.hi)))
}
