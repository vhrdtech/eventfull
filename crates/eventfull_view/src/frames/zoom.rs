//! The frame view's zoom and pan (TL-168): a view of the picture only.

/// The most the picture is zoomed in over fitting its view.
pub const PICTURE_ZOOM_MAX: f64 = 64.0;

/// Where a picture sits in its view: zoomed in over the fit, and the point of the picture at the view's middle.
///
/// The point is kept as fractions of the picture, so a view that changes size keeps showing the same part. Sizes and
/// places are points of the view from its top left corner. The picture never leaves a gap it could cover: along an
/// axis where it is smaller than the view it is centred, else its edges stay at or past the view's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureZoom {
    zoom: f64,
    focus: [f64; 2],
}

impl Default for PictureZoom {
    fn default() -> Self {
        Self { zoom: 1.0, focus: [0.5, 0.5] }
    }
}

impl PictureZoom {
    /// Times the fitted size; 1 fits.
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Whether the picture is fitted.
    pub fn is_fit(&self) -> bool {
        self.zoom <= 1.0
    }

    /// Fits the picture again.
    pub fn fit(&mut self) {
        *self = Self::default();
    }

    /// The picture's place in a view of `view` points, for a picture of `size` pixels: left, top, width, height. None
    /// for a view or a picture without an area.
    pub fn placed(&self, view: [f64; 2], size: [u32; 2]) -> Option<[f64; 4]> {
        let [w, h] = self.scaled(view, size)?;
        let [fx, fy] = kept(self.focus, view, [w, h]);
        let [vw, vh] = view;
        Some([vw / 2.0 - fx * w, vh / 2.0 - fy * h, w, h])
    }

    /// Zooms by `factor` (in above 1) about the view's point `at`, which keeps showing the same part of the picture
    /// where the picture's edges allow. Nothing for a factor that is not a positive number.
    pub fn zoom_about(&mut self, view: [f64; 2], size: [u32; 2], at: [f64; 2], factor: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        let Some([x, y, w, h]) = self.placed(view, size) else {
            return;
        };
        let ([ax, ay], [vw, vh]) = (at, view);
        let (under_x, under_y) = ((ax - x) / w, (ay - y) / h);
        self.zoom = (self.zoom * factor).clamp(1.0, PICTURE_ZOOM_MAX);
        let Some([w, h]) = self.scaled(view, size) else {
            return;
        };
        self.focus = kept([under_x + (vw / 2.0 - ax) / w, under_y + (vh / 2.0 - ay) / h], view, [w, h]);
    }

    /// Moves the picture by `by` points of the view, as far as its edges allow.
    pub fn pan(&mut self, view: [f64; 2], size: [u32; 2], by: [f64; 2]) {
        let Some([w, h]) = self.scaled(view, size) else {
            return;
        };
        let ([fx, fy], [dx, dy]) = (kept(self.focus, view, [w, h]), by);
        self.focus = kept([fx - dx / w, fy - dy / h], view, [w, h]);
    }

    /// The picture's size in points at this zoom.
    fn scaled(&self, view: [f64; 2], size: [u32; 2]) -> Option<[f64; 2]> {
        let ([vw, vh], [w, h]) = (view, size.map(f64::from));
        let k = (vw / w).min(vh / h) * self.zoom;
        (k.is_finite() && k > 0.0).then_some([w * k, h * k])
    }
}

/// `focus` moved as little as keeps the edges of a picture of `scaled` points where they may be in `view`.
fn kept(focus: [f64; 2], view: [f64; 2], scaled: [f64; 2]) -> [f64; 2] {
    let axis = |focus: f64, view: f64, scaled: f64| {
        let half = view / 2.0 / scaled;
        if half >= 0.5 { 0.5 } else { focus.clamp(half, 1.0 - half) }
    };
    let ([fx, fy], [vw, vh], [w, h]) = (focus, view, scaled);
    [axis(fx, vw, w), axis(fy, vh, h)]
}
