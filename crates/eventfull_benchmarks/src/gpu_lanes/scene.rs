//! The lanes both paths draw: series lanes of frame 4's phase currents zoomed out (envelopes of min-max columns, one
//! a point), event lanes of frame 2's CAN samples (histograms, blocks, hatching, spans and diamonds, with labels), and
//! dense event lanes of a busy CAN bus at a set number of egui shapes a lane; laid out once and stacked down the target,
//! time across.

use egui::layers::ShapeIdx;
use egui::{Pos2, Rect, Shape, vec2};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN_S, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, busy_run, frame2_run, frame2_zooms, glyph_board,
    run, write_labels_of,
};
use eventfull_samples::series::frame4_phase_run;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::events;
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{CategoryBits, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, Glyph, GroupGlyph, GroupShape};
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, SeriesTrack};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A lane's length along time, in points: a column a point.
pub(crate) const LANE_PX: f32 = 2000.0;
/// A series lane's thickness: frame 4's 72 points.
pub(crate) const SERIES_ACROSS_PX: f32 = 72.0;
/// An event lane's thickness: frame 2's 40 points.
pub(crate) const EVENTS_ACROSS_PX: f32 = 40.0;

/// egui shapes a dense event lane paints, about: a thousand a track, the owner's baseline, and a lighter lane. The layout
/// merges marks closer than a few points, so a 2000 point lane holds at most about 200 marks; a mark paints several
/// shapes (a histogram a bar per bin, a label its text and backing).
pub(crate) const DENSE_SHAPES: [usize; 2] = [1000, 200];
/// How far a dense lane's shapes may be from its target, as a share of it.
const DENSE_TOLERANCE: f64 = 0.1;
/// Frames of the busy bus the dense lanes are cut from: about 1 000 s of it.
const DENSE_FRAMES: usize = 2_000_000;
/// Window spans tried for a dense lane: from this, growing by [DENSE_SPAN_STEP], at most [DENSE_SPAN_STEPS_MAX] times.
const DENSE_SPAN_MIN_S: f64 = 0.01;
const DENSE_SPAN_STEP: f64 = 1.25;
const DENSE_SPAN_STEPS_MAX: usize = 60;
/// Halvings of the span between the last two tried, to bring the marks within the tolerance.
const DENSE_BISECTIONS: usize = 16;

/// The kind of lane a case draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Series,
    Events,
    /// Dense event lanes of about this many shapes each.
    Dense(usize),
}

/// One laid-out lane.
#[derive(Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "a few lanes a scene, built once: their size costs nothing a frame"
)]
pub(crate) enum Laid {
    Series(Box<SeriesLane>),
    Events(EventLane),
}

/// The lanes of a frame, each with its body on the target.
pub(crate) struct Scene {
    pub(crate) lanes: Vec<(Rect, Laid)>,
    /// The target's size, in points (and pixels: one pixel a point).
    pub(crate) w: u32,
    pub(crate) h: u32,
}

/// The distinct lanes a scene cycles through.
pub(crate) struct Layouts {
    pub(crate) series: Vec<SeriesLane>,
    pub(crate) events: Vec<EventLane>,
    /// Per [DENSE_SHAPES] target, its lanes.
    pub(crate) dense: Vec<Dense>,
}

impl Layouts {
    /// Lays out the lanes with `painter`'s fonts for label widths.
    pub(crate) fn new(painter: &egui::Painter, theme: &Theme) -> Res<Self> {
        let dense = DENSE_SHAPES.iter().map(|&n| dense_lanes(painter, theme, n)).collect::<Res<_>>()?;
        Ok(Self {
            series: series_lanes()?,
            events: event_lanes(painter, theme)?,
            dense,
        })
    }

    /// `n` lanes of `kind` stacked down, cycling through the distinct layouts.
    pub(crate) fn scene(&self, kind: Kind, n: usize) -> Scene {
        let across = match kind {
            Kind::Series => SERIES_ACROSS_PX,
            Kind::Events | Kind::Dense(_) => EVENTS_ACROSS_PX,
        };
        let dense: &[EventLane] = match kind {
            Kind::Dense(n) => self.dense.iter().find(|d| d.shapes == n).map_or(&[], |d| d.lanes.as_slice()),
            _ => &[],
        };
        let lanes = (0..n)
            .map(|k| {
                let body = Rect::from_min_size(Pos2::new(0.0, k as f32 * across), vec2(LANE_PX, across));
                let laid = match kind {
                    Kind::Series => Laid::Series(Box::new(self.series[k % self.series.len()].clone())),
                    Kind::Events => Laid::Events(self.events[k % self.events.len()].clone()),
                    Kind::Dense(_) => Laid::Events(dense[k % dense.len()].clone()),
                };
                (body, laid)
            })
            .collect();
        Scene { lanes, w: LANE_PX as u32, h: (n as f32 * across).ceil() as u32 }
    }
}

fn axis(clock: &eventfull_time::Clock, (start_s, span_s): (f64, f64)) -> Res<TimeAxis> {
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s)?;
    let vp = Viewport::new(f64::from(LANE_PX)).ok_or("an empty viewport")?;
    Ok(TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?)
}

/// Frame 4's phase currents: the whole run overlaid (with its restart), in lanes, and the first load step overlaid.
fn series_lanes() -> Res<Vec<SeriesLane>> {
    let run = frame4_phase_run(4)?;
    let track = SeriesTrack::open(run.chain(), run.track())?;
    let clock = run.clock();
    let mut out = Vec::new();
    for (window, channels) in [
        ((0.0, 20.0), Channels::Overlay),
        ((0.0, 20.0), Channels::Lanes),
        ((2.0, 7.0), Channels::Overlay),
    ] {
        let axis = axis(clock, window)?;
        let input = SeriesLaneInput {
            axis: &axis,
            clock,
            orientation: Orientation::Horizontal,
            across_px: f64::from(SERIES_ACROSS_PX),
            channels,
            unit: "A",
            value: &Default::default(),
            cursor: None,
        };
        let lane = eventfull_view::series::layout(run.chain(), &track, &input)?;
        if lane.envelopes.is_empty() {
            return Err("a zoomed-out series lane without envelopes".into());
        }
        out.push(lane);
    }
    Ok(out)
}

/// The CAN samples' flag table.
fn flags() -> Res<FlagTable> {
    Ok(FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))?)
}

/// An event lane of `run` over `window`, labels on, as frame 2 lays it out.
fn lay(painter: &egui::Painter, theme: &Theme, run: &EventsRun, window: (f64, f64), glyph: GroupGlyph) -> Res<EventLane> {
    let flags = flags()?;
    let width = events::label_width(painter, theme);
    let reads = run.reads()?;
    let look = |o: u64, _: u32, out: &mut eventfull_view::Texts| {
        // an item whose payload does not read has no label
        write_labels_of(&reads, o, |t| out.list_fmt(t)).unwrap_or(());
    };
    let axis = axis(run.clock(), window)?;
    let input = EventLaneInput {
        axis: &axis,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: f64::from(EVENTS_ACROSS_PX),
        flags: &flags,
        glyph,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        explain: false,
    };
    Ok(eventfull_view::events::layout(&reads, &input)?)
}

/// Frame 2's glyph board in each group glyph, then its run's bursts as groups and single frames with labels.
fn event_lanes(painter: &egui::Painter, theme: &Theme) -> Res<Vec<EventLane>> {
    let board = run(&glyph_board())?;
    let frame2 = frame2_run(2)?;
    let zooms = frame2_zooms(2);
    let lay = |run: &EventsRun, window: (f64, f64), glyph: GroupGlyph| lay(painter, theme, run, window, glyph);
    let mut out = Vec::new();
    for glyph in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched] {
        out.push(lay(&board, (0.0, BOARD_SPAN_S), glyph)?);
    }
    for z in [1, 2, 3] {
        let zoom = zooms.get(z).ok_or("frame 2's zooms")?;
        out.push(lay(&frame2, (zoom.start_s, zoom.span_s), GroupGlyph::Histogram)?);
    }
    Ok(out)
}

/// One dense target's lanes.
pub(crate) struct Dense {
    /// egui shapes a lane paints, about.
    pub(crate) shapes: usize,
    pub(crate) lanes: Vec<EventLane>,
    /// What the lanes paint, for the record.
    pub(crate) mix: String,
}

/// egui shapes a lane paints, by kind.
#[derive(Clone, Copy, Default)]
struct Painted {
    rects: usize,
    lines: usize,
    /// Paths and polygons: diamonds, hatching, histogram outlines.
    paths: usize,
    texts: usize,
    other: usize,
}

impl Painted {
    fn total(&self) -> usize {
        self.rects + self.lines + self.paths + self.texts + self.other
    }

    fn count(&mut self, shape: &Shape) {
        match shape {
            Shape::Noop => {}
            Shape::Vec(v) => v.iter().for_each(|s| self.count(s)),
            Shape::Rect(_) => self.rects += 1,
            Shape::LineSegment { .. } => self.lines += 1,
            Shape::Path(_) | Shape::Circle(_) | Shape::Ellipse(_) | Shape::QuadraticBezier(_) | Shape::CubicBezier(_) => {
                self.paths += 1;
            }
            Shape::Text(_) => self.texts += 1,
            _ => self.other += 1,
        }
    }
}

/// The shapes `lane` paints with `painter`, counted and then cleared from its layer.
fn painted(painter: &egui::Painter, theme: &Theme, lane: &EventLane) -> Painted {
    let body = Rect::from_min_size(Pos2::ZERO, vec2(LANE_PX, EVENTS_ACROSS_PX));
    let layer = painter.layer_id();
    let from = painter.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
    events::paint(painter, body, Orientation::Horizontal, theme, lane);
    painter.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let mut p = Painted::default();
        list.all_entries().skip(from).for_each(|c| p.count(&c.shape));
        for i in from..list.next_idx().0 {
            list.reset_shape(ShapeIdx(i));
        }
        p
    })
}

/// A window from `start_s` whose lane, in `glyph`, paints `shapes` shapes within [DENSE_TOLERANCE]: its span grown
/// until the shapes cross the target, then bisected; `None` where no span gets there.
fn window(
    painter: &egui::Painter,
    theme: &Theme,
    run: &EventsRun,
    (start_s, glyph): (f64, GroupGlyph),
    shapes: usize,
) -> Res<Option<(EventLane, Painted)>> {
    let target = shapes as f64;
    let within = |p: &Painted| (p.total() as f64 - target).abs() <= DENSE_TOLERANCE * target;
    let below = |p: &Painted| (p.total() as f64) < target;
    let at = |span_s: f64| -> Res<(EventLane, Painted)> {
        let lane = lay(painter, theme, run, (start_s, span_s), glyph)?;
        let p = painted(painter, theme, &lane);
        Ok((lane, p))
    };
    let mut a = DENSE_SPAN_MIN_S;
    let mut prev = at(a)?;
    for _ in 0..DENSE_SPAN_STEPS_MAX {
        let b = a * DENSE_SPAN_STEP;
        let cur = at(b)?;
        if within(&cur.1) {
            return Ok(Some(cur));
        }
        if below(&prev.1) != below(&cur.1) {
            // the target lies between the two spans: halve towards it
            let (mut lo, mut hi, lo_below) = (a, b, below(&prev.1));
            for _ in 0..DENSE_BISECTIONS {
                let mid = at(f64::midpoint(lo, hi))?;
                if within(&mid.1) {
                    return Ok(Some(mid));
                }
                if below(&mid.1) == lo_below {
                    lo = f64::midpoint(lo, hi);
                } else {
                    hi = f64::midpoint(lo, hi);
                }
            }
        }
        (a, prev) = (b, cur);
    }
    Ok(None)
}

/// Six lanes of about `shapes` egui shapes each from a busy CAN bus (bursts of about 12 frames every 2 ms): two
/// windows meant for each group glyph. A block or hatched group paints one shape where a histogram paints a bar a
/// bin, so a glyph that cannot reach the target gives way to the histogram.
fn dense_lanes(painter: &egui::Painter, theme: &Theme, shapes: usize) -> Res<Dense> {
    let run = busy_run(10, (0.002, 12.0, 0.000_05), DENSE_FRAMES)?;
    let (mut lanes, mut sum, mut glyphs) = (Vec::new(), Painted::default(), Vec::new());
    for (k, glyph) in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched].into_iter().enumerate() {
        for start_s in [10.0 + 200.0 * k as f64, 110.0 + 200.0 * k as f64] {
            let (found, used) = match window(painter, theme, &run, (start_s, glyph), shapes)? {
                Some(f) => (Some(f), glyph),
                None => (window(painter, theme, &run, (start_s, GroupGlyph::Histogram), shapes)?, GroupGlyph::Histogram),
            };
            let (lane, p) = found.ok_or_else(|| format!("no window at {start_s} s paints {shapes} shapes"))?;
            sum = Painted {
                rects: sum.rects + p.rects,
                lines: sum.lines + p.lines,
                paths: sum.paths + p.paths,
                texts: sum.texts + p.texts,
                other: sum.other + p.other,
            };
            glyphs.push(format!("{used:?}").to_lowercase());
            lanes.push(lane);
        }
    }
    let pc = |n: usize| 100.0 * n as f64 / sum.total().max(1) as f64;
    let mix = format!(
        "{} shapes a lane: rects {:.0} %, line segments {:.0} %, paths {:.0} %, texts {:.0} %, other {:.0} %; lanes in {}; {}",
        sum.total() / lanes.len().max(1),
        pc(sum.rects),
        pc(sum.lines),
        pc(sum.paths),
        pc(sum.texts),
        pc(sum.other),
        glyphs.join(", "),
        marks(&lanes)
    );
    Ok(Dense { shapes, lanes, mix })
}

/// The marks `lanes` hold, by glyph, and their labels, as shares of the marks.
fn marks(lanes: &[EventLane]) -> String {
    let (mut instants, mut spans, mut solid, mut histogram, mut block, mut hatched, mut errors) = (0, 0, 0, 0, 0, 0, 0);
    let (mut marks, mut labels) = (0usize, 0usize);
    for r in lanes {
        marks += r.marks.len();
        labels += r.labels.len();
        errors += r.marks.len().saturating_sub(r.errors_from);
        for m in &r.marks {
            match &m.glyph {
                Glyph::Instant { .. } => instants += 1,
                Glyph::Span => spans += 1,
                Glyph::Group(g) => match g.shape {
                    GroupShape::Solid => solid += 1,
                    GroupShape::Histogram => histogram += 1,
                    GroupShape::Block => block += 1,
                    GroupShape::Hatched => hatched += 1,
                },
            }
        }
    }
    let pc = |n: usize| 100.0 * n as f64 / marks.max(1) as f64;
    format!(
        "{} marks a lane: diamonds {:.0} %, spans {:.0} %, group bars {:.0} %, histograms {:.0} %, blocks {:.0} %, hatched {:.0} %, errors {:.1} %; labels {:.0} % of marks",
        marks / lanes.len().max(1),
        pc(instants),
        pc(spans),
        pc(solid),
        pc(histogram),
        pc(block),
        pc(hatched),
        pc(errors),
        pc(labels)
    )
}
