//! What egui painted, as shapes a picture can hold.
//!
//! Most shapes have an SVG element of their own. One that has none (a paint callback, a texture, shading between
//! colours, an icon of a private font) goes to the GPU and comes back as an embedded picture. All of those are drawn
//! into one transparent layer, and places that overlap become one picture, so they still lie right over each other.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::emath::Rot2;
use egui::epaint::text::{ByteRangeExt as _, FontDefinitions, Galley, LayoutSection};
use egui::epaint::{
    BandShape, CircleShape, ClippedShape, ColorMode, CornerRadius, CubicBezierShape, EllipseShape, Mesh, PathShape, PathStroke,
    QuadraticBezierShape, RectShape, TextShape, WHITE_UV,
};
use egui::{Color32, FontFamily, Pos2, Rect, Shape, Stroke, StrokeKind, TextureId, pos2, vec2};

use crate::{PictureError, PictureSize};

/// The most elements of an SVG; programs that show one get slow beyond it.
pub const SVG_SHAPES_MAX: usize = 100_000;

/// The most points of all curves of an SVG.
pub const SVG_POINTS_MAX: usize = 2_000_000;

/// The most pictures embedded in an SVG; beyond it, places are joined.
pub const PICTURE_REGIONS_MAX: usize = 256;

/// The most triangles of one colour that are written as a shape.
const MESH_TRIANGLES_MAX: usize = 4_096;

/// Points of a curve closer than this to the last one, in points of the view, are the same point.
const SAME_POINT: f32 = 0.005;

/// How far the text of a galley is searched for the character of the next glyph.
const TEXT_SKIP_MAX: usize = 8;

/// A part of a view that is a picture inside an SVG, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pictured {
    /// The GPU draws it: a waveform, a spectrogram, the light of an XY view.
    Drawn,
    /// It is an image.
    Texture,
    /// Its colours run into each other, or its edge is soft.
    Shading,
    /// It is a symbol of a font no other PC has.
    Icon,
}

impl std::fmt::Display for Pictured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Drawn => "what the GPU draws, such as waveforms",
            Self::Texture => "images",
            Self::Shading => "shaded areas",
            Self::Icon => "icons",
        })
    }
}

/// One colour, not premultiplied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Paint {
    pub(crate) rgb: [u8; 3],
    /// From 0 to 1.
    pub(crate) alpha: f32,
}

impl Paint {
    /// `None` where nothing is seen.
    pub(crate) fn of(color: Color32) -> Option<Self> {
        if color == Color32::TRANSPARENT {
            return None;
        }
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        if a > 0 {
            return Some(Self { rgb: [r, g, b], alpha: f32::from(a) / 255.0 });
        }
        // Light that is added to what lies below has no counterpart in SVG 1.1; the same colour laid over is closest.
        let [r, g, b, _] = color.to_array();
        let most = f32::from(r.max(g).max(b)).max(1.0);
        let full = |part: u8| (f32::from(part) * 255.0 / most).round() as u8;
        Some(Self { rgb: [full(r), full(g), full(b)], alpha: most / 255.0 })
    }
}

/// A stroke that is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) paint: Paint,
    pub(crate) width: f32,
}

impl Line {
    fn of(stroke: Stroke) -> Option<Self> {
        let paint = Paint::of(stroke.color).filter(|_| stroke.width > 0.0 && stroke.width.is_finite())?;
        Some(Self { paint, width: stroke.width })
    }

    /// The stroke of a path. It is drawn over the middle of the path, whichever side it was asked for.
    fn of_path(stroke: &PathStroke) -> Option<Self> {
        match &stroke.color {
            ColorMode::Solid(color) => Self::of(Stroke::new(stroke.width, *color)),
            ColorMode::UV(_) => None,
        }
    }
}

/// One step of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    Move(Pos2),
    Line(Pos2),
    Quadratic(Pos2, Pos2),
    Cubic(Pos2, Pos2, Pos2),
    /// A quarter of a circle, clockwise on the screen.
    Corner {
        radius: f32,
        to: Pos2,
    },
    Close,
}

/// A stretch of text in one format.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextRun {
    pub(crate) text: String,
    /// The start of the baseline.
    pub(crate) at: Pos2,
    pub(crate) width: f32,
    pub(crate) size: f32,
    /// The value of `font-family`.
    pub(crate) family: Arc<str>,
    pub(crate) paint: Paint,
    pub(crate) italics: bool,
    pub(crate) underline: bool,
    pub(crate) strikethrough: bool,
}

/// What an element draws.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Mark {
    Line {
        points: [Pos2; 2],
        line: Line,
    },
    Path {
        steps: Vec<Step>,
        fill: Option<Paint>,
        line: Option<Line>,
    },
    Rect {
        rect: Rect,
        radius: f32,
        fill: Option<Paint>,
        line: Option<Line>,
    },
    Ellipse {
        center: Pos2,
        radius: egui::Vec2,
        fill: Option<Paint>,
        line: Option<Line>,
    },
    Text(TextRun),
    /// The embedded picture at this place of [Drawing::regions].
    Picture(usize),
}

/// A turn around a point, clockwise on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Turn {
    pub(crate) center: Pos2,
    pub(crate) radians: f32,
}

/// An element, in the order it is painted.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    /// What it is cut to, where that cuts anything.
    pub(crate) clip: Option<Rect>,
    pub(crate) turn: Option<Turn>,
    pub(crate) mark: Mark,
}

/// The shapes of one frame, ready to be written as an SVG.
#[derive(Debug)]
pub struct Drawing {
    pub(crate) size: PictureSize,
    pub(crate) ground: Option<Paint>,
    pub(crate) items: Vec<Item>,
    /// The places of the embedded pictures; one that was joined to another is gone.
    pub(crate) regions: Vec<Option<Rect>>,
    pictured: BTreeSet<Pictured>,
    raster: Vec<ClippedShape>,
    points: usize,
    families: BTreeMap<FontFamily, Arc<str>>,
}

impl Drawing {
    /// Turns `shapes`, painted over `ground`, into elements. `fonts` names the fonts of the text.
    ///
    /// # Errors
    ///
    /// When there are more shapes than [SVG_SHAPES_MAX] or more points than [SVG_POINTS_MAX].
    pub fn new(shapes: Vec<ClippedShape>, size: PictureSize, ground: Color32, fonts: &FontDefinitions) -> Result<Self, PictureError> {
        let families = fonts.families.iter().map(|(family, names)| (family.clone(), css(family, names.first())));
        let mut drawing = Self {
            size,
            ground: Paint::of(ground),
            items: Vec::new(),
            regions: Vec::new(),
            pictured: BTreeSet::new(),
            raster: Vec::new(),
            points: 0,
            families: families.collect(),
        };
        for ClippedShape { clip_rect, mut shape, transform_after_tessellation } in shapes {
            shape.transform(transform_after_tessellation);
            drawing.add(clip_rect, shape)?;
        }
        Ok(drawing)
    }

    /// The parts that are pictures inside the SVG, each named once.
    pub fn pictured(&self) -> impl Iterator<Item = Pictured> + '_ {
        self.pictured.iter().copied()
    }

    /// Takes the shapes that must be rendered for [write_svg](crate::write_svg), on a transparent ground; none where
    /// every shape is an element.
    pub fn take_raster(&mut self) -> Vec<ClippedShape> {
        std::mem::take(&mut self.raster)
    }

    /// Whether [write_svg](crate::write_svg) needs the rendered shapes.
    pub fn needs_pixels(&self) -> bool {
        self.regions.iter().any(Option::is_some)
    }

    fn page(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.size.points())
    }

    fn add(&mut self, clip: Rect, shape: Shape) -> Result<(), PictureError> {
        if let Shape::Vec(shapes) = shape {
            return shapes.into_iter().try_for_each(|shape| self.add(clip, shape));
        }
        let bounds = shape.visual_bounding_rect();
        let clip = clip.intersect(self.page());
        if !(clip.is_positive() && bounds.is_finite() && bounds.intersects(clip)) {
            return Ok(());
        }
        if let Some(why) = why_pictured(&shape) {
            self.picture(clip, bounds, shape, why);
            return self.within_limits();
        }
        let cut = (!clip.contains_rect(bounds)).then_some(clip);
        match shape {
            // A list was taken apart above, and a callback is a picture.
            Shape::Noop | Shape::Vec(_) | Shape::Callback(_) => {}
            Shape::Circle(CircleShape { center, radius, fill, stroke }) => {
                self.filled(cut, None, Paint::of(fill), Line::of(stroke), |fill, line| Mark::Ellipse {
                    center,
                    radius: vec2(radius, radius),
                    fill,
                    line,
                });
            }
            Shape::Ellipse(EllipseShape { center, radius, fill, stroke, angle }) => {
                let turn = turned(center, angle);
                self.filled(cut, turn, Paint::of(fill), Line::of(stroke), |fill, line| Mark::Ellipse {
                    center,
                    radius,
                    fill,
                    line,
                });
            }
            Shape::LineSegment { points, stroke } => {
                if let Some(line) = Line::of(stroke) {
                    self.push(cut, None, Mark::Line { points, line });
                }
            }
            Shape::Path(path) => self.path(cut, &path),
            Shape::Band(band) => self.path(cut, &outline(&band)),
            Shape::Rect(rect) => self.rect(cut, &rect),
            Shape::Text(text) => self.text(clip, cut, &text),
            Shape::Mesh(mesh) => self.mesh(cut, &mesh),
            Shape::QuadraticBezier(QuadraticBezierShape { points: [from, by, to], closed, fill, stroke }) => {
                self.curve(cut, [Step::Move(from), Step::Quadratic(by, to)], closed, (fill, &stroke));
            }
            Shape::CubicBezier(CubicBezierShape { points: [from, by, and, to], closed, fill, stroke }) => {
                self.curve(cut, [Step::Move(from), Step::Cubic(by, and, to)], closed, (fill, &stroke));
            }
            // An SVG takes nothing away that is drawn: the ground over it looks the same.
            Shape::Clear(rect) => {
                let ground = self.ground;
                self.filled(cut, None, ground, None, |fill, line| Mark::Rect { rect, radius: 0.0, fill, line });
            }
        }
        self.within_limits()
    }

    fn within_limits(&self) -> Result<(), PictureError> {
        if self.items.len() > SVG_SHAPES_MAX {
            return Err(PictureError::TooManyShapes);
        }
        if self.points > SVG_POINTS_MAX {
            return Err(PictureError::TooManyPoints);
        }
        Ok(())
    }

    fn push(&mut self, clip: Option<Rect>, turn: Option<Turn>, mark: Mark) {
        self.items.push(Item { clip, turn, mark });
    }

    /// Adds what `mark` makes of `fill` and `line`, where either is seen.
    fn filled(
        &mut self,
        clip: Option<Rect>,
        turn: Option<Turn>,
        fill: Option<Paint>,
        line: Option<Line>,
        mark: impl FnOnce(Option<Paint>, Option<Line>) -> Mark,
    ) {
        if fill.is_some() || line.is_some() {
            self.push(clip, turn, mark(fill, line));
        }
    }

    /// Adds a path, without the points that lie on the one before.
    fn path(&mut self, clip: Option<Rect>, path: &PathShape) {
        let mut steps: Vec<Step> = Vec::new();
        let mut last: Option<Pos2> = None;
        for point in path.points.iter().copied().filter(|point| point.is_finite()) {
            let same = |last: Pos2| (last.x - point.x).abs() < SAME_POINT && (last.y - point.y).abs() < SAME_POINT;
            if last.is_some_and(same) {
                continue;
            }
            steps.push(if last.is_none() { Step::Move(point) } else { Step::Line(point) });
            last = Some(point);
        }
        self.points += steps.len();
        if path.closed {
            steps.push(Step::Close);
        }
        if steps.len() > 1 {
            self.filled(clip, None, Paint::of(path.fill), Line::of_path(&path.stroke), |fill, line| Mark::Path {
                steps,
                fill,
                line,
            });
        }
    }

    fn curve(&mut self, clip: Option<Rect>, steps: [Step; 2], closed: bool, (fill, stroke): (Color32, &PathStroke)) {
        let steps = steps.into_iter().chain(closed.then_some(Step::Close)).collect();
        self.points += 2;
        self.filled(clip, None, Paint::of(fill), Line::of_path(stroke), |fill, line| Mark::Path { steps, fill, line });
    }

    fn rect(&mut self, clip: Option<Rect>, shape: &RectShape) {
        let turn = turned(shape.rect.center(), shape.angle);
        let (fill, line) = (Paint::of(shape.fill), Line::of(shape.stroke));
        // An SVG stroke lies over the middle of the edge, so one inside or outside of it is a rectangle of its own.
        let grow = match (shape.stroke_kind, line) {
            (StrokeKind::Inside, Some(line)) => -line.width / 2.0,
            (StrokeKind::Outside, Some(line)) => line.width / 2.0,
            (StrokeKind::Middle, _) | (_, None) => {
                self.filled(clip, turn, fill, line, |fill, line| rounded(shape.rect, shape.corner_radius, 0.0, (fill, line)));
                return;
            }
        };
        if fill.is_some() {
            self.push(clip, turn, rounded(shape.rect, shape.corner_radius, 0.0, (fill, None)));
        }
        self.push(clip, turn, rounded(shape.rect, shape.corner_radius, grow, (None, line)));
    }

    /// Adds a mesh of one colour as one path of all its triangles, so no seam shows between them.
    fn mesh(&mut self, clip: Option<Rect>, mesh: &Mesh) {
        let Some(paint) = mesh.vertices.first().and_then(|vertex| Paint::of(vertex.color)) else {
            return;
        };
        let at = |index: &u32| mesh.vertices.get(*index as usize).map(|vertex| vertex.pos).filter(|pos| pos.is_finite());
        let mut steps = Vec::new();
        for [a, b, c] in mesh.indices.as_chunks::<3>().0 {
            let (Some(a), Some(b), Some(c)) = (at(a), at(b), at(c)) else {
                continue;
            };
            // All run the same way round: where two that run against each other overlap, SVG would leave a hole.
            let (ab, ac) = (b - a, c - a);
            let (b, c) = if ab.x * ac.y < ab.y * ac.x { (c, b) } else { (b, c) };
            steps.extend([Step::Move(a), Step::Line(b), Step::Line(c), Step::Close]);
            self.points += 3;
        }
        if !steps.is_empty() {
            self.push(clip, None, Mark::Path { steps, fill: Some(paint), line: None });
        }
    }

    /// Adds the text run by run. Its icons are pictures: their font is on no other PC.
    fn text(&mut self, clip: Rect, cut: Option<Rect>, shape: &TextShape) {
        let galley = &shape.galley;
        let (runs, icons) = runs(galley);
        if !icons.is_empty() && shape.angle != 0.0 {
            let whole = Shape::Text(shape.clone());
            let bounds = whole.visual_bounding_rect();
            self.picture(clip, bounds, whole, Pictured::Icon);
            return;
        }
        for icon in icons {
            let bounds = icon.translate(shape.pos.to_vec2());
            self.picture(clip.intersect(bounds), bounds, Shape::Text(shape.clone()), Pictured::Icon);
        }
        let turn = turned(shape.pos, shape.angle);
        let seen = |color: Color32| {
            let color = if color == Color32::PLACEHOLDER {
                shape.fallback_color
            } else {
                color
            };
            Paint::of(if shape.opacity_factor < 1.0 {
                color.gamma_multiply(shape.opacity_factor)
            } else {
                color
            })
        };
        for run in runs {
            let Some(LayoutSection { format, .. }) = galley.job.sections.get(run.section) else {
                continue;
            };
            let at = shape.pos + run.start.to_vec2();
            if let Some(ground) = Paint::of(format.background) {
                let min = pos2(at.x, shape.pos.y + run.rows.min);
                let rect = Rect::from_min_max(min, pos2(shape.pos.x + run.end, shape.pos.y + run.rows.max));
                self.push(cut, turn, Mark::Rect { rect, radius: 0.0, fill: Some(ground), line: None });
            }
            let underline = !(format.underline.is_empty() && shape.underline.is_empty());
            let strikethrough = !format.strikethrough.is_empty();
            if run.text.trim().is_empty() && !underline && !strikethrough {
                continue;
            }
            let Some(paint) = seen(shape.override_text_color.unwrap_or(format.color)) else {
                continue;
            };
            let family = self.families.get(&format.font_id.family).cloned();
            self.push(
                cut,
                turn,
                Mark::Text(TextRun {
                    text: run.text,
                    at,
                    width: run.end - run.start.x,
                    size: format.font_id.size,
                    family: family.unwrap_or_else(|| css(&format.font_id.family, None)),
                    paint,
                    italics: format.italics,
                    underline,
                    strikethrough,
                }),
            );
        }
    }

    /// Adds `shape` to those the GPU renders, and its place to the embedded pictures.
    fn picture(&mut self, clip: Rect, bounds: Rect, shape: Shape, why: Pictured) {
        let seen = bounds.intersect(clip);
        if !seen.is_positive() {
            return;
        }
        self.raster.push(ClippedShape::new(clip, shape));
        self.pictured.insert(why);
        // Whole pixels, with one more around it for a smoothed edge.
        let scale = self.size.scale();
        let min = (seen.min.to_vec2() * scale).floor() - vec2(1.0, 1.0);
        let max = (seen.max.to_vec2() * scale).ceil() + vec2(1.0, 1.0);
        let [width, height] = self.size.pixels();
        let most = vec2(width as f32, height as f32);
        let (min, max) = (min.max(egui::Vec2::ZERO) / scale, max.min(most) / scale);
        self.claim(Rect::from_min_max(min.to_pos2(), max.to_pos2()));
    }

    /// Joins `rect` with the places it touches, at the earliest of them; else it gets a place of its own.
    fn claim(&mut self, mut rect: Rect) {
        let mut home: Option<usize> = None;
        loop {
            let full = home.is_none() && self.regions.len() >= PICTURE_REGIONS_MAX;
            let touched = self.regions.iter().enumerate().find_map(|(at, region)| {
                let region = region.filter(|region| Some(at) != home && (full || region.intersects(rect)))?;
                Some((at, region))
            });
            let Some((at, region)) = touched else { break };
            rect = rect.union(region);
            let first = home.map_or(at, |home| home.min(at));
            for (place, region) in self.regions.iter_mut().enumerate() {
                if place == first {
                    *region = Some(rect);
                } else if place == at || Some(place) == home {
                    *region = None;
                }
            }
            home = Some(first);
        }
        if home.is_none() {
            self.push(None, None, Mark::Picture(self.regions.len()));
            self.regions.push(Some(rect));
        }
    }
}

/// The value of `font-family` for a family: its first font, then what every PC has.
fn css(family: &FontFamily, font: Option<&String>) -> Arc<str> {
    let mono = *family == FontFamily::Monospace || font.is_some_and(|font| font.contains("Mono"));
    let generic = if mono { "monospace" } else { "sans-serif" };
    let name: String = font
        .into_iter()
        .flat_map(|font| font.chars())
        .filter(|c| !(c.is_control() || matches!(c, '\'' | '"' | '\\')))
        .collect();
    if name.is_empty() {
        generic.into()
    } else {
        format!("'{name}', {generic}").into()
    }
}

/// Why `shape` is no element, where it is none.
fn why_pictured(shape: &Shape) -> Option<Pictured> {
    let shaded = |stroke: &PathStroke| matches!(stroke.color, ColorMode::UV(_)).then_some(Pictured::Shading);
    match shape {
        Shape::Callback(_) => Some(Pictured::Drawn),
        Shape::Mesh(mesh) => mesh_pictured(mesh),
        Shape::Rect(rect) if rect.brush.is_some() => Some(Pictured::Texture),
        Shape::Rect(rect) if rect.blur_width > 0.0 => Some(Pictured::Shading),
        Shape::Path(path) => shaded(&path.stroke),
        Shape::QuadraticBezier(curve) => shaded(&curve.stroke),
        Shape::CubicBezier(curve) => shaded(&curve.stroke),
        _ => None,
    }
}

fn mesh_pictured(mesh: &Mesh) -> Option<Pictured> {
    // The texture of the fonts has a white spot, which plain colours are drawn with.
    if mesh.texture_id != TextureId::default() || mesh.vertices.iter().any(|vertex| vertex.uv != WHITE_UV) {
        return Some(Pictured::Texture);
    }
    let color = mesh.vertices.first().map(|vertex| vertex.color);
    let shaded = mesh.vertices.iter().any(|vertex| Some(vertex.color) != color);
    (shaded || mesh.indices.len() / 3 > MESH_TRIANGLES_MAX).then_some(Pictured::Shading)
}

fn turned(center: Pos2, radians: f32) -> Option<Turn> {
    (radians != 0.0 && radians.is_finite()).then_some(Turn { center, radians })
}

/// The edge of `band` as a closed path: along its upper side, then back along its lower one.
fn outline(band: &BandShape) -> PathShape {
    let turn = Rot2::from_angle(band.angle);
    let upper = band.points.iter().map(|point| vec2(point.x, point.y.min));
    let lower = band.points.iter().rev().map(|point| vec2(point.x, point.y.max));
    PathShape {
        points: upper.chain(lower).map(|at| (turn * at).to_pos2()).collect(),
        closed: true,
        fill: band.fill,
        stroke: band.stroke.into(),
    }
}

/// `rect` grown by `grow` on each side, with its corners rounded.
fn rounded(rect: Rect, corners: CornerRadius, grow: f32, (fill, line): (Option<Paint>, Option<Line>)) -> Mark {
    let rect = rect.expand(grow);
    let most = (rect.width().min(rect.height()) / 2.0).max(0.0);
    // A sharp corner stays sharp, however the rectangle grows.
    let radius = |corner: u8| {
        if corner == 0 {
            0.0
        } else {
            (f32::from(corner) + grow).clamp(0.0, most)
        }
    };
    if corners.is_same() {
        return Mark::Rect { rect, radius: radius(corners.nw), fill, line };
    }
    let (nw, ne, se, sw) = (radius(corners.nw), radius(corners.ne), radius(corners.se), radius(corners.sw));
    let Rect { min, max } = rect;
    let sides = [
        (pos2(max.x - ne, min.y), ne, pos2(max.x, min.y + ne)),
        (pos2(max.x, max.y - se), se, pos2(max.x - se, max.y)),
        (pos2(min.x + sw, max.y), sw, pos2(min.x, max.y - sw)),
        (pos2(min.x, min.y + nw), nw, pos2(min.x + nw, min.y)),
    ];
    let mut steps = vec![Step::Move(pos2(min.x + nw, min.y))];
    for (side, radius, to) in sides {
        steps.push(Step::Line(side));
        if radius > 0.0 {
            steps.push(Step::Corner { radius, to });
        }
    }
    steps.push(Step::Close);
    Mark::Path { steps, fill, line }
}

/// A stretch of one row in one section, measured from the corner of the galley.
struct Run {
    section: usize,
    text: String,
    start: Pos2,
    end: f32,
    /// The top and the bottom of the row.
    rows: egui::Rangef,
}

/// The runs of `galley`, and the places of its icons.
fn runs(galley: &Galley) -> (Vec<Run>, Vec<Rect>) {
    let (mut runs, mut icons) = (Vec::new(), Vec::new());
    let mut reader = Reader {
        text: &galley.job.text,
        sections: &galley.job.sections,
        next: 0,
        section: 0,
    };
    for row in &galley.rows {
        let mut open: Option<Run> = None;
        let rows = egui::Rangef::new(row.pos.y, row.pos.y + row.size.y);
        for glyph in &row.glyphs {
            let (skipped, section) = reader.find(glyph.chr);
            if let Some(run) = &mut open {
                // A mark that shares the glyph of its letter has none of its own.
                run.text.extend(skipped.chars().filter(|c| !c.is_control()));
            }
            let (start, end) = (row.pos + glyph.pos.to_vec2(), row.pos.x + glyph.max_x());
            let icon = private(glyph.chr);
            // A tab is a gap, and a symbol in a private font is a picture: neither is part of a text element.
            let apart = icon || glyph.chr == '\t';
            if apart || open.as_ref().is_some_and(|run| run.section != section) {
                runs.extend(open.take());
            }
            if icon {
                icons.push(Rect::from_min_max(pos2(start.x, rows.min), pos2(end, rows.max)));
            }
            if !apart {
                let run = open.get_or_insert_with(|| Run { section, text: String::new(), start, end, rows });
                run.text.push(glyph.chr);
                run.end = end;
            }
        }
        runs.extend(open);
    }
    (runs, icons)
}

/// Whether `c` has no meaning outside the font it is drawn in (Unicode, section 23.5).
fn private(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}')
}

/// Follows the glyphs of a galley in its text: a glyph does not say which section it is from.
struct Reader<'a> {
    text: &'a str,
    sections: &'a [LayoutSection],
    next: usize,
    section: usize,
}

impl<'a> Reader<'a> {
    /// The text passed over before `c`, and the section `c` is in. A character that is not in the text, such as the
    /// one that ends a shortened line, belongs to the section before.
    fn find(&mut self, c: char) -> (&'a str, usize) {
        let rest = self.text.get(self.next..).unwrap_or_default();
        let Some((offset, _)) = rest.char_indices().take(TEXT_SKIP_MAX).find(|(_, next)| *next == c) else {
            return ("", self.section);
        };
        let at = self.next + offset;
        self.next = at + c.len_utf8();
        while self.sections.get(self.section).is_some_and(|section| section.byte_range.as_usize().end <= at) {
            self.section += 1;
        }
        (rest.get(..offset).unwrap_or_default(), self.section)
    }
}
