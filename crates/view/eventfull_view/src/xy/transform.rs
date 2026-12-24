//! World to screen of the XY view: a centre, points per world unit and the way y runs, one scale for both axes.

use super::Bounds;

/// The fewest points per world unit a transform takes: a path a million units wide fits a point.
pub const PX_PER_UNIT_MIN: f64 = 1e-6;
/// The most points per world unit a transform takes: a micrometre is a hundred points wide at a unit of a metre.
pub const PX_PER_UNIT_MAX: f64 = 1e8;
/// The share of the view a fit leaves free around the path, on each side.
pub const FIT_MARGIN: f64 = 0.06;

/// Which way world y runs on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum YAxis {
    /// Up, as on a map or a plot: the default.
    #[default]
    Up,
    /// Down, as in an image or a grid counted from the top.
    Down,
}

/// World to screen of the XY view: the world point at the view's centre, points per world unit, and the way y runs.
///
/// Screen points count from the view's centre, x to the right and y down, so a transform does not change when the view
/// moves on screen. Both axes share the scale: a circle stays round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XyTransform {
    center: [f64; 2],
    px_per_unit: f64,
    y: YAxis,
}

impl XyTransform {
    /// A transform showing world point `center` at the view's centre, `px_per_unit` points per world unit, held
    /// between [PX_PER_UNIT_MIN] and [PX_PER_UNIT_MAX]; None when a number is not finite.
    pub fn new(center: [f64; 2], px_per_unit: f64, y: YAxis) -> Option<Self> {
        let finite = center.iter().all(|c| c.is_finite()) && px_per_unit.is_finite();
        finite.then(|| Self {
            center,
            px_per_unit: px_per_unit.clamp(PX_PER_UNIT_MIN, PX_PER_UNIT_MAX),
            y,
        })
    }

    /// The transform showing all of `bounds` in a view `size_px` points large, [FIT_MARGIN] free on each side and
    /// centred; a single point at one point per unit. None for a view without room or bounds that are not finite.
    pub fn fit(bounds: Bounds, size_px: [f64; 2], y: YAxis) -> Option<Self> {
        let [w, h] = size_px.map(|s| s * (1.0 - 2.0 * FIT_MARGIN));
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let (bw, bh) = (bounds.width(), bounds.height());
        let scale = match (bw > 0.0, bh > 0.0) {
            (true, true) => (w / bw).min(h / bh),
            (true, false) => w / bw,
            (false, true) => h / bh,
            (false, false) => 1.0,
        };
        Self::new(bounds.center(), scale, y)
    }

    /// The world point at the view's centre.
    pub fn center(&self) -> [f64; 2] {
        self.center
    }

    /// Points per world unit.
    pub fn px_per_unit(&self) -> f64 {
        self.px_per_unit
    }

    /// The way world y runs on screen.
    pub fn y_axis(&self) -> YAxis {
        self.y
    }

    /// The screen point of world point `p`, from the view's centre.
    pub fn to_screen(&self, p: [f64; 2]) -> [f64; 2] {
        let [dx, dy] = [p[0] - self.center[0], p[1] - self.center[1]];
        [dx * self.px_per_unit, self.flip(dy) * self.px_per_unit]
    }

    /// The world point at screen point `s`, from the view's centre.
    pub fn to_world(&self, s: [f64; 2]) -> [f64; 2] {
        [
            self.center[0] + s[0] / self.px_per_unit,
            self.center[1] + self.flip(s[1] / self.px_per_unit),
        ]
    }

    /// The screen direction, a unit vector, of `heading_rad` counted from world +x towards world +y.
    pub fn direction(&self, heading_rad: f64) -> [f64; 2] {
        let (sin, cos) = heading_rad.sin_cos();
        [cos, self.flip(sin)]
    }

    /// The world bounds a view `size_px` points large shows.
    pub fn visible(&self, size_px: [f64; 2]) -> Bounds {
        let [hw, hh] = size_px.map(|s| s / 2.0 / self.px_per_unit);
        Bounds::new([self.center[0] - hw, self.center[1] - hh], [self.center[0] + hw, self.center[1] + hh])
    }

    /// The transform after a drag of `d_px` screen points: the world moves with the pointer.
    pub fn panned_px(&self, d_px: [f64; 2]) -> Self {
        let center = [
            self.center[0] - d_px[0] / self.px_per_unit,
            self.center[1] - self.flip(d_px[1] / self.px_per_unit),
        ];
        Self::new(center, self.px_per_unit, self.y).unwrap_or(*self)
    }

    /// The transform zoomed in by `factor` (out below 1) about screen point `about_px`, whose world point stays under
    /// it; the scale held to its limits. Unchanged for a factor that is not finite and positive.
    pub fn zoomed_about(&self, about_px: [f64; 2], factor: f64) -> Self {
        if !(factor.is_finite() && factor > 0.0) {
            return *self;
        }
        let at = self.to_world(about_px);
        let scale = (self.px_per_unit * factor).clamp(PX_PER_UNIT_MIN, PX_PER_UNIT_MAX);
        let center = [at[0] - about_px[0] / scale, at[1] - self.flip(about_px[1] / scale)];
        Self::new(center, scale, self.y).unwrap_or(*self)
    }

    /// `d` on screen's y for world's y, or back: the same number when y runs down.
    fn flip(&self, d: f64) -> f64 {
        match self.y {
            YAxis::Up => -d,
            YAxis::Down => d,
        }
    }
}
