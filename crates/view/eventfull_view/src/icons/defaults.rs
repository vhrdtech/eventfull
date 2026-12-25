//! The default renderers: an angle, a point and a pose in a box, bits, a state and a gauge.

use std::sync::Arc;

use super::{IconKey, IconPainter, IconPoint, IconRect, IconRenderer, IconSource, IconStroke, IconStyle, IconTrack, IconValue};

/// Segments of a full circle drawn as a line: a gauge's arc.
const ARC_SEGMENTS: usize = 32;

/// Names a pose's third channel takes: its heading.
const HEADING_NAMES: [&str; 5] = ["heading", "yaw", "theta", "angle", "psi"];

/// The default renderer a track takes when none is registered for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultIcon {
    /// One angle as a needle ([AngleIcon]).
    Angle,
    /// Two channels, x and y, as a dot in a box ([PointIcon]).
    Point,
    /// Three channels, x, y and a heading, as a dot with a heading tick ([PointIcon::pose]).
    Pose,
    /// Bits as dots, filled when set ([FlagIcon]).
    Flags,
    /// A state, or an event of a track of no states, as a swatch of its colour with its label ([StateIcon]).
    State,
    /// Any other value as a gauge, several as bars ([GaugeIcon]).
    Gauge,
}

impl DefaultIcon {
    /// Every default, in order.
    pub const ALL: [Self; 6] = [Self::Angle, Self::Point, Self::Pose, Self::Flags, Self::State, Self::Gauge];

    /// The default of `track`: a state track a state, as an events track of no states; bits flags; one angle (by its unit or wrap) an angle; channels
    /// named x, y and a heading a pose; two channels named x and y, or unnamed, a point; anything else a gauge.
    pub fn of(track: &IconTrack) -> Self {
        let is = |c: usize, names: &[&str]| track.channel_is(c, names);
        match (track.source, track.channels()) {
            (IconSource::States | IconSource::Events, _) => Self::State,
            _ if track.bits() => Self::Flags,
            (_, 1) if track.radians_per().is_some() => Self::Angle,
            (_, 3) if is(0, &["x"]) && is(1, &["y"]) && is(2, &HEADING_NAMES) => Self::Pose,
            (_, 2) if track.names.is_empty() || (is(0, &["x"]) && is(1, &["y"])) => Self::Point,
            _ => Self::Gauge,
        }
    }

    /// Its place in [Self::ALL].
    pub fn index(self) -> usize {
        self as usize
    }

    /// Its renderer.
    pub fn renderer(self) -> Arc<dyn IconRenderer> {
        match self {
            Self::Angle => Arc::new(AngleIcon::default()),
            Self::Point => Arc::new(PointIcon::default()),
            Self::Pose => Arc::new(PointIcon::pose()),
            Self::Flags => Arc::new(FlagIcon),
            Self::State => Arc::new(StateIcon),
            Self::Gauge => Arc::new(GaugeIcon),
        }
    }
}

/// Draws a faint "?" where a value is not a finite number.
fn unknown(rect: IconRect, style: &IconStyle, p: &mut dyn IconPainter) {
    p.text(rect.centre(), (rect.side() * 0.6, rect.width()), "?", style.faint);
}

/// The point `r` points from `c` toward screen direction `(dx, dy)`.
fn toward(c: IconPoint, (dx, dy): (f32, f32), r: f32) -> IconPoint {
    [c[0] + dx * r, c[1] + dy * r]
}

/// An angle as a needle from the centre of a faint circle, a tick at zero (TL-162).
///
/// The value is read in its unit as exact_units names it ([IconTrack::radians_per]): radians, degrees or turns. By
/// default zero points right and angles turn counterclockwise, as a heading in a plane with y up; a compass points
/// zero up and turns clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AngleIcon {
    /// Zero up and clockwise, as a compass reads; else zero right and counterclockwise.
    pub compass: bool,
}

impl AngleIcon {
    /// The screen direction, x right and y down, of `radians`.
    pub fn direction(self, radians: f64) -> (f32, f32) {
        #[expect(clippy::cast_possible_truncation, reason = "a direction on screen")]
        let a = radians as f32;
        if self.compass { (a.sin(), -a.cos()) } else { (a.cos(), -a.sin()) }
    }
}

impl IconRenderer for AngleIcon {
    fn name(&self) -> &'static str {
        "angle"
    }

    fn paint(&self, track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        let rect = rect.square_in();
        let c = rect.centre();
        let r = (rect.side() / 2.0 - style.line_px).max(1.0);
        p.circle(c, r, None, Some(IconStroke::new(style.hairline_px, style.faint)));
        p.line(
            toward(c, self.direction(0.0), r * 0.75),
            toward(c, self.direction(0.0), r),
            IconStroke::new(style.hairline_px, style.faint),
        );
        let per = track.radians_per().unwrap_or(1.0);
        let Some(v) = value.values.first().map(|v| v * per).filter(|v| v.is_finite()) else {
            return unknown(rect, style, p);
        };
        let d = self.direction(v);
        let tip = toward(c, d, r);
        p.line(c, toward(c, d, r * 0.6), IconStroke::new(style.line_px, style.value));
        // an arrowhead from 60 % of the radius to the rim
        let (nx, ny) = (-d.1, d.0);
        let base = toward(c, d, r * 0.55);
        let w = r * 0.22;
        p.polygon(&[tip, [base[0] + nx * w, base[1] + ny * w], [base[0] - nx * w, base[1] - ny * w]], style.value);
        p.circle(c, style.line_px, Some(style.value), None);
    }
}

/// x and y as a dot in a box, and a pose's heading as a tick from the dot (TL-162).
///
/// The box spans the bounds given, else the lane's value range on both axes, so a square box keeps the plane's
/// aspect: the range of its x and y channels where they are named so, never widened by a heading. y grows up. A dot
/// past the bounds stays on the box's edge, hollow.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointIcon {
    /// The box's bounds, x low and high, then y low and high; none takes the lane's value range for both.
    pub bounds: Option<[f64; 4]>,
    /// The heading of a pose, the third value or the heading track's, in radians per its unit where the unit says
    /// none; none draws no heading.
    pub heading: Option<f64>,
    /// The track the heading is read from, where it is not the lane's third value: its one input.
    pub heading_from: Option<IconKey>,
}

impl PointIcon {
    /// A pose: x, y and a heading in radians.
    pub fn pose() -> Self {
        Self { heading: Some(1.0), ..Self::default() }
    }

    /// A pose of two tracks: the lane's x and y, its heading from the track `heading` names, an angle by its unit
    /// (radians where it has none). A robot's `physics.position` beside its `physics.heading`.
    pub fn pose_of(heading: IconKey) -> Self {
        Self {
            heading: Some(1.0),
            heading_from: Some(heading),
            ..Self::default()
        }
    }

    /// The same, in a box from `x0` to `x1` and `y0` to `y1`.
    #[must_use]
    pub fn with_bounds(self, [x0, x1, y0, y1]: [f64; 4]) -> Self {
        Self { bounds: Some([x0, x1, y0, y1]), ..self }
    }

    /// Where `(x, y)` lies in the bounds, 0 to 1 from the box's left and its top, and whether it lies inside.
    fn place(bounds: [f64; 4], x: f64, y: f64) -> (f32, f32, bool) {
        let [x0, x1, y0, y1] = bounds;
        let u = (x - x0) / (x1 - x0);
        let v = 1.0 - (y - y0) / (y1 - y0);
        let inside = (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);
        #[expect(clippy::cast_possible_truncation, reason = "a place on screen")]
        (u.clamp(0.0, 1.0) as f32, v.clamp(0.0, 1.0) as f32, inside)
    }
}

impl IconRenderer for PointIcon {
    fn name(&self) -> &'static str {
        if self.heading.is_some() { "pose" } else { "point" }
    }

    fn inputs(&self) -> &[IconKey] {
        self.heading_from.as_slice()
    }

    fn paint(&self, track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        let rect = rect.square_in().shrink(style.hairline_px);
        p.rect(rect, 1.0, None, Some(IconStroke::new(style.hairline_px, style.faint)));
        let bounds = self.bounds.or_else(|| track.range.map(|(lo, hi)| [lo, hi, lo, hi]));
        let bounds = bounds.filter(|[x0, x1, y0, y1]| x1 > x0 && y1 > y0 && [x0, x1, y0, y1].iter().all(|b| b.is_finite()));
        let (Some(bounds), [x, y, rest @ ..]) = (bounds, value.values) else {
            return unknown(rect, style, p);
        };
        if !(x.is_finite() && y.is_finite()) {
            return unknown(rect, style, p);
        }
        let (u, v, inside) = Self::place(bounds, *x, *y);
        let at = rect.at(u, v);
        let r = (rect.side() * 0.09).max(2.0);
        let (per, h) = if self.heading_from.is_some() {
            let per = track.inputs.first().and_then(IconTrack::radians_per).or(self.heading);
            (per, value.inputs.get(0).and_then(|v| v.values.first().copied()))
        } else {
            (self.heading, rest.first().copied())
        };
        if let (Some(per), Some(h)) = (per, h.filter(|h| h.is_finite())) {
            let d = AngleIcon::default().direction(h * per);
            p.line(at, toward(at, d, rect.side() * 0.35), IconStroke::new(style.line_px, style.value));
        }
        let fill = inside.then_some(style.value);
        p.circle(at, r, fill, Some(IconStroke::new(style.line_px, style.value)));
    }
}

/// Bits as dots, filled when set and outlined when clear, in rows (TL-162).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlagIcon;

impl IconRenderer for FlagIcon {
    fn name(&self) -> &'static str {
        "flags"
    }

    fn paint(&self, _track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        let n = value.values.len();
        if n == 0 {
            return unknown(rect, style, p);
        }
        let rect = rect.square_in();
        let cols = n.isqrt() + usize::from(n.isqrt() * n.isqrt() < n);
        let rows = n.div_ceil(cols);
        #[expect(clippy::cast_precision_loss, reason = "a few rows and columns of dots")]
        let (cols_f, rows_f) = (cols as f32, rows as f32);
        let cell = rect.width() / cols_f.max(rows_f);
        let r = (cell * 0.36).max(1.5);
        for (i, v) in value.values.iter().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "a few rows and columns of dots")]
            let (col, row) = ((i % cols) as f32, (i / cols) as f32);
            let x = rect.centre()[0] + (col - (cols_f - 1.0) / 2.0) * cell;
            let y = rect.centre()[1] + (row - (rows_f - 1.0) / 2.0) * cell;
            if *v != 0.0 && !v.is_nan() {
                p.circle([x, y], r, Some(style.value), None);
            } else {
                p.circle([x, y], r, None, Some(IconStroke::new(style.hairline_px.max(1.0), style.faint)));
            }
        }
    }
}

/// A state as a rounded swatch in its value's colour, its shortest label over it (TL-162).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateIcon;

impl IconRenderer for StateIcon {
    fn name(&self) -> &'static str {
        "state"
    }

    fn paint(&self, _track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        let swatch = rect.shrink(style.hairline_px);
        p.rect(swatch, 3.0, Some(style.value), None);
        if let Some(label) = value.label.filter(|l| !l.is_empty()) {
            let size = (swatch.height() * 0.45).clamp(6.0, 13.0);
            p.text(swatch.centre(), (size, swatch.width() - 2.0), label, style.background);
        }
    }
}

/// A value as an arc from the low end of the lane's range to it, several values as bars (TL-162).
///
/// The arc opens at the bottom and sweeps 270° clockwise from the range's low end to its high; a bar rises from zero
/// where the range holds it, else from its low end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GaugeIcon;

/// The gauge's arc: where it starts, radians counterclockwise from right, and how far it sweeps clockwise.
const GAUGE_START: f32 = 1.25 * core::f32::consts::PI;
const GAUGE_SWEEP: f32 = 1.5 * core::f32::consts::PI;

impl GaugeIcon {
    /// `v`'s share of the range `lo` to `hi`, 0 to 1.
    fn share((lo, hi): (f64, f64), v: f64) -> f32 {
        #[expect(clippy::cast_possible_truncation, reason = "a share drawn")]
        let s = ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        s
    }

    /// The arc about `c` of radius `r` from the start to `share` of the sweep.
    fn arc(c: IconPoint, r: f32, share: f32) -> Vec<IconPoint> {
        #[expect(clippy::cast_precision_loss, reason = "a few segments")]
        let n = ((ARC_SEGMENTS as f32 * share * 0.75).ceil() as usize).max(1);
        (0..=n)
            .map(|k| {
                #[expect(clippy::cast_precision_loss, reason = "a few segments")]
                let a = GAUGE_START - GAUGE_SWEEP * share * (k as f32 / n as f32);
                [c[0] + r * a.cos(), c[1] - r * a.sin()]
            })
            .collect()
    }
}

impl IconRenderer for GaugeIcon {
    fn name(&self) -> &'static str {
        "gauge"
    }

    fn paint(&self, track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        let rect = rect.square_in();
        let range = track.range.filter(|(lo, hi)| hi > lo && lo.is_finite() && hi.is_finite()).unwrap_or((-1.0, 1.0));
        match value.values {
            [] => unknown(rect, style, p),
            [v] if !v.is_finite() => unknown(rect, style, p),
            [v] => {
                let c = rect.centre();
                let r = (rect.side() / 2.0 - style.line_px).max(1.0);
                p.polyline(&Self::arc(c, r, 1.0), false, IconStroke::new(style.hairline_px, style.faint));
                let share = Self::share(range, *v);
                let arc = Self::arc(c, r, share);
                p.polyline(&arc, false, IconStroke::new(style.line_px * 1.5, style.value));
                if let Some(end) = arc.last() {
                    p.line(c, *end, IconStroke::new(style.hairline_px, style.value));
                }
            }
            values => {
                let rect = rect.shrink(style.hairline_px);
                p.rect(rect, 1.0, None, Some(IconStroke::new(style.hairline_px, style.faint)));
                let zero = Self::share(range, 0.0);
                #[expect(clippy::cast_precision_loss, reason = "a few bars")]
                let w = rect.width() / values.len() as f32;
                for (i, v) in values.iter().enumerate().filter(|(_, v)| v.is_finite()) {
                    let share = Self::share(range, *v);
                    #[expect(clippy::cast_precision_loss, reason = "a few bars")]
                    let x0 = rect.min[0] + w * i as f32 + w * 0.15;
                    let (a, b) = (1.0 - zero.max(share), 1.0 - zero.min(share));
                    let bar = IconRect {
                        min: [x0, rect.at(0.0, a)[1]],
                        max: [x0 + w * 0.7, rect.at(0.0, b)[1].max(rect.at(0.0, a)[1] + 1.0)],
                    };
                    p.rect(bar, 0.0, Some(style.value), None);
                }
            }
        }
    }
}
