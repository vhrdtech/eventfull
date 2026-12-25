//! The grid under an XY view's path (TL-355): round values as lines or dots, a scope's graticule, rings and spokes about
//! the origin, or the decision grid of a modulation, laid out for a frame in points from the view's centre.
//!
//! What it costs follows from the view's size alone: every line is cut to the view and stands some points from the
//! next, whatever the zoom. A label's form follows from the grid's step and the decade of the values shown, so a pan
//! leaves it as it is.

mod constellation;
mod polar;

use shrink_wrap::prelude::*;

use super::XyTransform;
use crate::heatmap::round_step;
use crate::series::{DisplayUnit, LaneDigits};

pub use constellation::XyModulation;

/// The least width and height of a view with a grid, in points.
const VIEW_MIN_PX: f64 = 80.0;
/// The least width and height of a view whose grid has labels, in points: in a smaller one they cover the path.
const LABELS_MIN_PX: f64 = 120.0;
/// The least distance between two labelled lines, in points.
const MAJOR_PX: f64 = 64.0;
/// The least distance between two dots, in points.
const DOTS_PX: f64 = 24.0;
/// The most lines one way, whatever the view says its size is.
const LINES_MAX: f64 = 2048.0;
/// A scope's divisions across and up.
const DIVISIONS: [f64; 2] = [10.0, 8.0];
/// The fifths of a division the middle axes are ticked at, and a tick's length either way in points.
const FIFTHS: f64 = 5.0;
const TICK_PX: f64 = 3.0;
/// The room around a scope's graticule, in points.
const SCOPE_PAD_PX: f64 = 10.0;
/// A label's distance from its line and from the view's edge, in points.
const LABEL_GAP_PX: f64 = 3.0;
/// The view's top, bottom and right that hold no label of the other edge: the controls, the lower row, the right column.
const TOP_PX: f64 = 32.0;
const BOTTOM_PX: f64 = 18.0;
const RIGHT_PX: f64 = 64.0;

/// The grid under an XY view's path. Values may join; a build draws one it does not know as [XyGrid::None]
/// ([XyGrid::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum XyGrid {
    /// None.
    #[default]
    None,
    /// Lines on round values of both axes.
    Lines,
    /// Dots on round values of both axes.
    Dots,
    /// An oscilloscope's graticule: 10 by 8 divisions of a round value, the middle axes ticked in fifths.
    Scope,
    /// Rings and spokes about the origin.
    Polar,
    /// The decision grid of a modulation ([XyModulation]).
    Constellation,
}

impl XyGrid {
    /// Every grid, in a menu's order.
    pub const ALL: [Self; 6] = [Self::None, Self::Lines, Self::Dots, Self::Scope, Self::Polar, Self::Constellation];

    /// The grid itself, or none for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::None,
            g => g,
        }
    }

    /// Its name: "Scope".
    pub fn name(self) -> &'static str {
        match self {
            Self::None | Self::Unknown(_) => "None",
            Self::Lines => "Lines",
            Self::Dots => "Dots",
            Self::Scope => "Scope",
            Self::Polar => "Polar",
            Self::Constellation => "Constellation",
        }
    }

    /// What it shows, one line.
    pub fn about(self) -> &'static str {
        match self {
            Self::None | Self::Unknown(_) => "No grid under the path",
            Self::Lines => "Lines on round values of both axes",
            Self::Dots => "Dots on round values of both axes",
            Self::Scope => "An oscilloscope's graticule: 10 by 8 divisions, the value of one written in the corner",
            Self::Polar => {
                "Rings and spokes about the origin, for IQ data and sine and cosine pairs. Both axes have one scale: with two, a ring \
                 would be an ellipse and an angle on screen would not be the signal's"
            }
            Self::Constellation => {
                "The decision grid of a modulation. Both axes have one scale: with two, a rotated or unbalanced constellation would \
                 look like a good one"
            }
        }
    }
}

/// How much a line stands out: the fraction of the grid's strength it is drawn at is the painter's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridWeight {
    /// Between two labelled lines.
    Minor,
    /// A labelled line, a division, a ring.
    Major,
    /// A zero line, or a graticule's middle.
    Axis,
}

/// A straight line of a grid, in points from the view's centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLine {
    /// Its start.
    pub from: [f32; 2],
    /// Its end.
    pub to: [f32; 2],
    /// How much it stands out.
    pub weight: GridWeight,
}

/// Which point of a label stands at its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridAnchor {
    /// The lower left corner.
    LeftBottom,
    /// The lower right corner.
    RightBottom,
    /// The middle.
    Center,
}

/// A text of a grid.
#[derive(Debug, Clone, PartialEq)]
pub struct GridLabel {
    /// Its place, in points from the view's centre.
    pub at: [f32; 2],
    /// Which point of the text stands there.
    pub anchor: GridAnchor,
    /// The text.
    pub text: String,
}

/// What a grid is laid out for.
#[derive(Debug, Clone, Copy)]
pub struct GridInput<'a> {
    /// World to screen.
    pub transform: &'a XyTransform,
    /// The view's size in points.
    pub size_px: [f64; 2],
    /// The units of x and y as their series write them; empty for plain numbers.
    pub units: [&'a str; 2],
    /// Whose decision grid [XyGrid::Constellation] draws.
    pub modulation: XyModulation,
    /// The world x of the constellation's outermost points.
    pub level: f64,
}

/// A grid laid out for a frame, in points from the view's centre, x to the right and y down.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GridLayout {
    /// The straight lines, each cut to the view.
    pub lines: Vec<GridLine>,
    /// The rings, each a polyline.
    pub rings: Vec<Vec<[f32; 2]>>,
    /// The dots.
    pub dots: Vec<[f32; 2]>,
    /// A constellation's ideal points.
    pub points: Vec<[f32; 2]>,
    /// The texts.
    pub labels: Vec<GridLabel>,
    /// Where the handle that scales a constellation stands.
    pub handle: Option<[f32; 2]>,
    /// Labels stand along the view's lower edge.
    pub labels_below: bool,
}

impl GridLayout {
    /// Grid `kind` in the view of `input`; empty for a view without room.
    pub fn new(kind: XyGrid, input: &GridInput<'_>) -> Self {
        let mut out = Self::default();
        if !input.size_px.iter().all(|s| s.is_finite() && *s >= VIEW_MIN_PX) {
            return out;
        }
        match kind {
            XyGrid::None | XyGrid::Unknown(_) => {}
            XyGrid::Lines => out.values(input, false),
            XyGrid::Dots => out.values(input, true),
            XyGrid::Scope => out.scope(input),
            XyGrid::Polar => out.polar(input),
            XyGrid::Constellation => out.constellation(input),
        }
        if input.size_px.iter().any(|s| *s < LABELS_MIN_PX) {
            out.labels.clear();
        }
        out
    }

    /// Lines or dots on round values, the values at the lower and the right edge.
    fn values(&mut self, input: &GridInput<'_>, dots: bool) {
        let t = input.transform;
        let half = input.size_px.map(|s| s / 2.0);
        // the step, and how many of them to a label
        let (step, split) = if dots {
            let step = round_step(DOTS_PX / t.px_per_unit());
            (step, if mantissa_of(step) == 5 { 4.0 } else { 5.0 })
        } else {
            let major = round_step(MAJOR_PX / t.px_per_unit());
            let split = if mantissa_of(major) == 2 { 4.0 } else { 5.0 };
            (major / split, split)
        };
        let ticks = Axis::BOTH.map(|axis| ticks(input, axis, step));
        if dots {
            let [xs, ys] = &ticks;
            for x in xs {
                self.dots.extend(ys.iter().map(|y| [x.px as f32, y.px as f32]));
            }
        } else {
            for (axis, ticks) in Axis::BOTH.into_iter().zip(&ticks) {
                let across = axis.other().of(half);
                for tick in ticks {
                    let ends = [-1.0, 1.0].map(|s| axis.point(tick.px, s * across).map(|v| v as f32));
                    let weight = if tick.index == 0.0 {
                        GridWeight::Axis
                    } else if tick.index.rem_euclid(split) == 0.0 {
                        GridWeight::Major
                    } else {
                        GridWeight::Minor
                    };
                    self.lines.push(GridLine { from: ends[0], to: ends[1], weight });
                }
            }
        }
        self.labels_below = true;
        for (axis, ticks) in Axis::BOTH.into_iter().zip(&ticks) {
            let unit = DisplayUnit::from(axis.of(input.units));
            let digits = digits_for(input, axis, step * split, unit);
            for tick in ticks.iter().filter(|t| t.index.rem_euclid(split) == 0.0) {
                let (at, anchor) = if axis == Axis::X {
                    ([tick.px + LABEL_GAP_PX, half[1] - LABEL_GAP_PX], GridAnchor::LeftBottom)
                } else {
                    ([half[0] - LABEL_GAP_PX, tick.px - LABEL_GAP_PX], GridAnchor::RightBottom)
                };
                let room = if axis == Axis::X {
                    at[0] < half[0] - RIGHT_PX
                } else {
                    at[1] > TOP_PX - half[1] && at[1] < half[1] - BOTTOM_PX
                };
                if room {
                    let text = digits.tick_shown(tick.value, unit).to_string();
                    self.labels.push(GridLabel { at: at.map(|v| v as f32), anchor, text });
                }
            }
        }
    }

    /// The graticule in the view's middle, whatever part of the world is under it: a division is the largest round value
    /// that leaves room for all of them.
    fn scope(&mut self, input: &GridInput<'_>) {
        let ppu = input.transform.px_per_unit();
        let room = Axis::BOTH.map(|a| (a.of(input.size_px) - 2.0 * SCOPE_PAD_PX) / a.of(DIVISIONS));
        let side = room[0].min(room[1]);
        if side <= 0.0 {
            return;
        }
        let division = round_step_down(side / ppu);
        let px = division * ppu;
        let half = DIVISIONS.map(|n| n / 2.0 * px);
        for axis in Axis::BOTH {
            let n = axis.of(DIVISIONS) as i32;
            for i in 0..=n {
                let at = f64::from(i) * px - axis.of(half);
                let weight = if i * 2 == n { GridWeight::Axis } else { GridWeight::Major };
                self.across(axis, at, axis.other().of(half), weight);
                let fifths = if i == n { 1 } else { FIFTHS as i32 };
                for k in 1..fifths {
                    let at = at + f64::from(k) * px / FIFTHS;
                    self.across(axis, at, TICK_PX, GridWeight::Major);
                }
            }
        }
        let texts = input.units.map(|u| {
            let unit = DisplayUnit::from(u);
            let digits = LaneDigits::of_span((0.0, division), Some(division), 1, unit);
            format!("{}/div", digits.tick_shown(division, unit))
        });
        let [x, y] = &texts;
        let text = if x == y { x.clone() } else { format!("X {x}  Y {y}") };
        self.corner(input, text);
    }

    /// A line across `axis` at `at` from the view's middle along it, `half` points long either way.
    fn across(&mut self, axis: Axis, at: f64, half: f64, weight: GridWeight) {
        let end = |s: f64| axis.point(at, s * half).map(|v| v as f32);
        self.lines.push(GridLine { from: end(-1.0), to: end(1.0), weight });
    }

    /// `text` in the lower right corner.
    fn corner(&mut self, input: &GridInput<'_>, text: String) {
        let at = input.size_px.map(|s| (s / 2.0 - 2.0 * LABEL_GAP_PX) as f32);
        self.labels.push(GridLabel { at, anchor: GridAnchor::RightBottom, text });
    }

    /// The part of the line from `from` to `to` that the view shows, if any.
    fn cut(&mut self, input: &GridInput<'_>, (from, to): ([f64; 2], [f64; 2]), weight: GridWeight) -> Option<[f64; 2]> {
        let (from, to) = clipped(from, to, input.size_px.map(|s| s / 2.0))?;
        self.lines.push(GridLine { from: from.map(|v| v as f32), to: to.map(|v| v as f32), weight });
        Some(to)
    }
}

/// One of the two axes of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

impl Axis {
    const BOTH: [Self; 2] = [Self::X, Self::Y];

    fn other(self) -> Self {
        match self {
            Self::X => Self::Y,
            Self::Y => Self::X,
        }
    }

    /// What a pair in the order x, y holds of this axis.
    fn of<T>(self, [x, y]: [T; 2]) -> T {
        match self {
            Self::X => x,
            Self::Y => y,
        }
    }

    /// The point at `along` on this axis and `across` on the other.
    fn point(self, along: f64, across: f64) -> [f64; 2] {
        match self {
            Self::X => [along, across],
            Self::Y => [across, along],
        }
    }
}

/// A round value of an axis on screen.
struct Tick {
    /// How many steps from zero.
    index: f64,
    value: f64,
    /// Its place along the axis from the view's centre.
    px: f64,
}

/// The multiples of `step` that the view shows on `axis`.
fn ticks(input: &GridInput<'_>, axis: Axis, step: f64) -> Vec<Tick> {
    let shown = input.transform.visible(input.size_px);
    let (first, last) = ((axis.of(shown.min) / step).ceil(), (axis.of(shown.max) / step).floor());
    let count = (last - first + 1.0).clamp(0.0, LINES_MAX) as u32;
    let tick = |k| {
        // a negative zero would write its sign
        let index = first + f64::from(k) + 0.0;
        let value = index * step;
        Tick { index, value, px: axis.of(input.transform.to_screen([value; 2])) }
    };
    (0..count).map(tick).collect()
}

/// The digits of `axis`' labels a `step` apart: over the decade of the largest value shown, so that a pan within it
/// leaves their form.
fn digits_for(input: &GridInput<'_>, axis: Axis, step: f64, unit: DisplayUnit<'_>) -> LaneDigits {
    /// A value just short of a decade, so that it takes the prefix of the values under it.
    const SHORT_OF: f64 = 0.999;
    let shown = input.transform.visible(input.size_px);
    let most = axis.of(shown.min).abs().max(axis.of(shown.max).abs()).max(step);
    let decade = 10f64.powf(most.log10().floor() + 1.0) * SHORT_OF;
    LaneDigits::of_span((0.0, decade), Some(step), 1, unit)
}

/// The 1, 2 or 5 of a round step.
fn mantissa_of(step: f64) -> u32 {
    (step / 10f64.powf((step.log10() + 1e-9).floor())).round() as u32
}

/// The largest of 1, 2 and 5 times a power of ten at most `max`, which is above zero.
fn round_step_down(max: f64) -> f64 {
    let p = 10f64.powf(max.log10().floor());
    [5.0, 2.0, 1.0].into_iter().map(|k| k * p).find(|s| *s <= max).unwrap_or(p)
}

/// The part of the line from `from` to `to` within `half` either way of the middle; None when it misses.
fn clipped(from: [f64; 2], to: [f64; 2], half: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
    let d = [to[0] - from[0], to[1] - from[1]];
    let (mut start, mut end) = (0.0_f64, 1.0_f64);
    for ((d, from), half) in d.into_iter().zip(from).zip(half) {
        if d == 0.0 {
            if from.abs() > half {
                return None;
            }
            continue;
        }
        let (a, b) = ((-half - from) / d, (half - from) / d);
        start = start.max(a.min(b));
        end = end.min(a.max(b));
    }
    let at = |k: f64| [from[0] + d[0] * k, from[1] + d[1] * k];
    (start < end).then(|| (at(start), at(end)))
}
