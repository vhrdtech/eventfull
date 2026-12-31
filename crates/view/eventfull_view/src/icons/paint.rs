//! What an icon is drawn with: a rect, colours, strokes and the few shapes an [IconPainter] draws.
//!
//! The view model has no egui: a renderer draws through [IconPainter], which the timeline implements over egui's
//! painter and a test implements by recording the shapes. Points are screen points, x to the right and y down.

use eventfull_orientation::Turn;

/// A point on screen, in points: x to the right, y down.
pub type IconPoint = [f32; 2];

/// The rect an icon is drawn in, in screen points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconRect {
    /// The top left corner.
    pub min: IconPoint,
    /// The bottom right corner.
    pub max: IconPoint,
}

impl IconRect {
    /// The square of side `side` centred on `centre`.
    pub fn square(centre: IconPoint, side: f32) -> Self {
        let h = side / 2.0;
        let [x, y] = centre;
        Self { min: [x - h, y - h], max: [x + h, y + h] }
    }

    /// Its centre.
    pub fn centre(&self) -> IconPoint {
        let ([x0, y0], [x1, y1]) = (self.min, self.max);
        [f32::midpoint(x0, x1), f32::midpoint(y0, y1)]
    }

    /// Its width.
    pub fn width(&self) -> f32 {
        self.max[0] - self.min[0]
    }

    /// Its height.
    pub fn height(&self) -> f32 {
        self.max[1] - self.min[1]
    }

    /// Its shorter side: the side of the largest square in it.
    pub fn side(&self) -> f32 {
        self.width().min(self.height())
    }

    /// The rect `by` points in from each edge, never past its centre.
    #[must_use]
    pub fn shrink(&self, by: f32) -> Self {
        let by = by.min(self.side() / 2.0);
        Self {
            min: [self.min[0] + by, self.min[1] + by],
            max: [self.max[0] - by, self.max[1] - by],
        }
    }

    /// The largest square in it, centred.
    #[must_use]
    pub fn square_in(&self) -> Self {
        Self::square(self.centre(), self.side())
    }

    /// The point at `u`, `v` of its width and height from its top left corner, 0 to 1.
    pub fn at(&self, u: f32, v: f32) -> IconPoint {
        [self.min[0] + self.width() * u, self.min[1] + self.height() * v]
    }
}

/// A colour in sRGB with straight (not premultiplied) alpha, red first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    /// An opaque colour from its sRGB channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    /// The same colour at `alpha`, 0 clear to 255 opaque.
    #[must_use]
    pub const fn with_alpha(self, alpha: u8) -> Self {
        let [r, g, b, _] = self.0;
        Self([r, g, b, alpha])
    }
}

/// A line's width in points and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconStroke {
    /// Its width in points.
    pub width: f32,
    /// Its colour.
    pub colour: Rgba,
}

impl IconStroke {
    /// A line `width` points wide in `colour`.
    pub const fn new(width: f32, colour: Rgba) -> Self {
        Self { width, colour }
    }
}

/// The colours an icon is drawn in, from the theme and the lane's colour (TL-161).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconStyle {
    /// The lane's colour: its person's or producer's colour, else the theme's first category.
    pub colour: Rgba,
    /// The colour of the value shown, where the lane colours values apart: a state's, by its category in the lane's
    /// family or the theme's palette. The lane's colour elsewhere.
    pub value: Rgba,
    /// Text and strong lines.
    pub ink: Rgba,
    /// Frames, scales and empty glyphs.
    pub faint: Rgba,
    /// The lane's background.
    pub background: Rgba,
    /// A model's nose, left side and top: X red, Y green, Z blue (TL-389).
    pub axes: [Rgba; 3],
    /// The width of an icon's main line, in points.
    pub line_px: f32,
    /// The width of its frames and scales, in points.
    pub hairline_px: f32,
    /// Whether the icon is the one at the cursor: drawn highlighted.
    pub at_cursor: bool,
    /// The room after the icon along the lane that it may draw into, as thick across as the icon: a text beside an
    /// event's icon, an amount beside a coin (TL-203). None for a series' or a state's icons, and where the next
    /// icon leaves none.
    pub beside: Option<IconRect>,
}

/// What a renderer draws with: the timeline's egui painter, or a recorder in a test.
pub trait IconPainter {
    /// A straight line from `from` to `to`.
    fn line(&mut self, from: IconPoint, to: IconPoint, stroke: IconStroke);

    /// Lines through `points` in order, back to the first when `closed`.
    fn polyline(&mut self, points: &[IconPoint], closed: bool, stroke: IconStroke);

    /// The convex polygon through `points`, filled.
    fn polygon(&mut self, points: &[IconPoint], fill: Rgba);

    /// A circle of `radius` points about `centre`, filled and outlined as given.
    fn circle(&mut self, centre: IconPoint, radius: f32, fill: Option<Rgba>, stroke: Option<IconStroke>);

    /// `rect` with corners rounded by `corner` points, filled and outlined as given.
    fn rect(&mut self, rect: IconRect, corner: f32, fill: Option<Rgba>, stroke: Option<IconStroke>);

    /// `text` centred on `centre`, its size and the most width it takes in points, in `colour`; cut where it is wider.
    fn text(&mut self, centre: IconPoint, size_and_width: (f32, f32), text: &str, colour: Rgba);

    /// The model called `name` turned by `turn` in the square within `rect`, seen from the front right and above (TL-389).
    ///
    /// `turn` takes the model's axes, X its nose, Y its left side and Z its top, to the world's, whose Z is up. `name` is
    /// the track's label, with the orientation's name after a dot where the track says several. A painter without models
    /// draws the three axes with a nose ([paint_axes](super::paint_axes)), as this does by default.
    fn model(&mut self, name: &str, turn: Turn, rect: IconRect, style: &IconStyle) {
        let _ = name;
        super::paint_axes(self, turn, rect, style);
    }
}

/// One shape an [IconRecorder] took.
#[derive(Debug, Clone, PartialEq)]
pub enum IconShape {
    /// [IconPainter::line].
    Line(IconPoint, IconPoint, IconStroke),
    /// [IconPainter::polyline].
    Polyline(Vec<IconPoint>, bool, IconStroke),
    /// [IconPainter::polygon].
    Polygon(Vec<IconPoint>, Rgba),
    /// [IconPainter::circle].
    Circle(IconPoint, f32, Option<Rgba>, Option<IconStroke>),
    /// [IconPainter::rect].
    Rect(IconRect, f32, Option<Rgba>, Option<IconStroke>),
    /// [IconPainter::text].
    Text(IconPoint, f32, String, Rgba),
    /// [IconPainter::model].
    Model(String, Turn, IconRect),
}

/// An [IconPainter] that keeps what it is asked to draw: a renderer's shapes, to test or to count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IconRecorder {
    /// The shapes in the order drawn.
    pub shapes: Vec<IconShape>,
}

impl IconPainter for IconRecorder {
    fn line(&mut self, from: IconPoint, to: IconPoint, stroke: IconStroke) {
        self.shapes.push(IconShape::Line(from, to, stroke));
    }

    fn polyline(&mut self, points: &[IconPoint], closed: bool, stroke: IconStroke) {
        self.shapes.push(IconShape::Polyline(points.to_vec(), closed, stroke));
    }

    fn polygon(&mut self, points: &[IconPoint], fill: Rgba) {
        self.shapes.push(IconShape::Polygon(points.to_vec(), fill));
    }

    fn circle(&mut self, centre: IconPoint, radius: f32, fill: Option<Rgba>, stroke: Option<IconStroke>) {
        self.shapes.push(IconShape::Circle(centre, radius, fill, stroke));
    }

    fn rect(&mut self, rect: IconRect, corner: f32, fill: Option<Rgba>, stroke: Option<IconStroke>) {
        self.shapes.push(IconShape::Rect(rect, corner, fill, stroke));
    }

    fn text(&mut self, centre: IconPoint, (size, _): (f32, f32), text: &str, colour: Rgba) {
        self.shapes.push(IconShape::Text(centre, size, text.to_owned(), colour));
    }

    fn model(&mut self, name: &str, turn: Turn, rect: IconRect, _style: &IconStyle) {
        self.shapes.push(IconShape::Model(name.to_owned(), turn, rect));
    }
}
