//! The lanes the bench draws: series lanes of frame 4's phase currents zoomed out (envelopes of min-max columns, one
//! a point), event lanes of frame 2's CAN samples (histograms, blocks, hatching, spans and diamonds, with labels), and
//! dense event lanes of a busy CAN bus at a set number of GPU shape instances a lane; laid out once and stacked down
//! the target, time across.

use egui::{Pos2, Rect, vec2};
use eventfull_core::{RunId, TrackId};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, busy_run, frame2_run, frame2_zooms, glyph_board, run,
    write_labels_of,
};
use eventfull_samples::series::frame4_phase_run;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::events;
use eventfull_timeline::surface::{Body, Layer, Surface};
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{
    CategoryBits, CountScale, EventLane, EventLaneInput, EventLayers, FlagMasks, FlagTable, Glyph, GroupGlyph, GroupShape,
};
use eventfull_view::filter::{FilteredItems, ItemMatchesBuilder, ItemPart, LaneFilter, LaneParts, LateVerdicts, Numbering, Shading};
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, SeriesTrack};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A lane's length along time, in points: a column a point.
pub(crate) const LANE_PX: f32 = 2000.0;
/// A series lane's thickness: frame 4's 72 points.
pub(crate) const SERIES_ACROSS_PX: f32 = 72.0;
/// An event lane's thickness: frame 2's 40 points.
pub(crate) const EVENTS_ACROSS_PX: f32 = 40.0;

/// Shape instances a dense event lane draws on the GPU, about: a thousand a track, the owner's baseline, and a lighter
/// lane. The layout merges marks closer than a few points, so a 2000 point lane holds at most about 200 marks; a mark
/// draws several instances (a histogram a bar per bin, a block its fill and outline).
pub(crate) const DENSE_SHAPES: [usize; 2] = [1000, 200];
/// How far a dense lane's shapes may be from its target, as a share of it.
const DENSE_TOLERANCE: f64 = 0.1;
/// Frames of the busy bus the dense lanes are cut from: about 1 000 s of it.
const DENSE_FRAMES: usize = 2_000_000;
/// Items judged at once.
const PIECE: usize = 1 << 16;
/// Window spans tried for a dense lane: from this, growing by [DENSE_SPAN_STEP], at most [DENSE_SPAN_STEPS_MAX] times.
const DENSE_SPAN_MIN: FloatSecs = FloatSecs::of(0.01);
const DENSE_SPAN_STEP: f64 = 1.25;
const DENSE_SPAN_STEPS_MAX: usize = 60;
/// Halvings of the span between the last two tried, to bring the marks within the tolerance.
const DENSE_BISECTIONS: usize = 16;

/// The kind of lane a case draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Series,
    Events,
    /// Dense event lanes of about this many shape instances each.
    Dense(usize),
    /// Those behind a filter that every other item passes.
    Filtered(usize),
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
    pub(crate) lanes: Vec<(Rect, Laid, Option<Shading>)>,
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
    /// The filter of the dense lanes' items.
    pub(crate) filter: HalfPass,
}

/// A filter over the dense lanes' run that every other item passes: the result with the most changes, so the dearest.
pub(crate) struct HalfPass {
    parts: LaneParts,
    filter: LaneFilter,
}

impl HalfPass {
    fn new() -> Res<Self> {
        let run = RunId { record: [0; 16], nonce: 1 };
        let items = DENSE_FRAMES as u64;
        let mut judge = ItemMatchesBuilder::new();
        for at in (0..items).step_by(PIECE) {
            let piece = at..items.min(at + PIECE as u64);
            judge.judge(piece.clone(), piece.filter(|o| o % 2 == 1))?;
        }
        let part = ItemPart {
            run,
            own: 0..items,
            late: None,
            lane: 0,
            numbering: Numbering::Kept,
            is_live: false,
        };
        Ok(Self {
            parts: LaneParts::Items(vec![part]),
            filter: LaneFilter::of(run, judge.snapshot()),
        })
    }

    /// What `lane` draws bright and dimmed.
    pub(crate) fn shade(&self, lane: &EventLane) -> Shading {
        let mut out = Shading::default();
        self.shade_into(lane, &mut out);
        out
    }

    /// As [Self::shade], into `out`, its room kept: what a frame with a new layout pays.
    pub(crate) fn shade_into(&self, lane: &EventLane, out: &mut Shading) {
        let by = FilteredItems {
            layers: EventLayers::Many(&[]),
            parts: &self.parts,
            filter: &self.filter,
            late: &LateVerdicts::default(),
        };
        out.events(by, lane, None);
    }
}

impl Layouts {
    /// Lays out the lanes with `painter`'s fonts for label widths.
    pub(crate) fn new(painter: &egui::Painter, theme: &Theme) -> Res<Self> {
        let dense = DENSE_SHAPES.iter().map(|&n| dense_lanes(painter, theme, n)).collect::<Res<_>>()?;
        Ok(Self {
            series: series_lanes()?,
            events: event_lanes(painter, theme)?,
            dense,
            filter: HalfPass::new()?,
        })
    }

    /// `n` lanes of `kind` stacked down, cycling through the distinct layouts.
    pub(crate) fn scene(&self, kind: Kind, n: usize) -> Scene {
        let across = match kind {
            Kind::Series => SERIES_ACROSS_PX,
            Kind::Events | Kind::Dense(_) | Kind::Filtered(_) => EVENTS_ACROSS_PX,
        };
        let dense: &[EventLane] = match kind {
            Kind::Dense(n) | Kind::Filtered(n) => self.dense.iter().find(|d| d.shapes == n).map_or(&[], |d| d.lanes.as_slice()),
            Kind::Series | Kind::Events => &[],
        };
        let shade = |lane: &EventLane| matches!(kind, Kind::Filtered(_)).then(|| self.filter.shade(lane));
        let lanes = (0..n)
            .map(|k| {
                let body = Rect::from_min_size(Pos2::new(0.0, k as f32 * across), vec2(LANE_PX, across));
                let (laid, filter) = match kind {
                    Kind::Series => (Laid::Series(Box::new(self.series[k % self.series.len()].clone())), None),
                    Kind::Events => (Laid::Events(self.events[k % self.events.len()].clone()), None),
                    Kind::Dense(_) | Kind::Filtered(_) => {
                        let lane = &dense[k % dense.len()];
                        (Laid::Events(lane.clone()), shade(lane))
                    }
                };
                (body, laid, filter)
            })
            .collect();
        Scene { lanes, w: LANE_PX as u32, h: (n as f32 * across).ceil() as u32 }
    }
}

fn axis(clock: &eventfull_time::Clock, (start_s, span_s): (f64, f64)) -> Res<TimeAxis> {
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))?;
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
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis: &axis,
            clock,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: f64::from(SERIES_ACROSS_PX),
            channels,
            unit: "A".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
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
        map: None,
        orientation: Orientation::Horizontal,
        across_px: f64::from(EVENTS_ACROSS_PX),
        flags: &flags,
        glyph,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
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
        out.push(lay(&board, (0.0, BOARD_SPAN.get()), glyph)?);
    }
    for z in [1, 2, 3] {
        let zoom = zooms.get(z).ok_or("frame 2's zooms")?;
        out.push(lay(&frame2, (zoom.start.get(), zoom.span.get()), GroupGlyph::Histogram)?);
    }
    Ok(out)
}

/// One dense target's lanes.
pub(crate) struct Dense {
    /// Shape instances a lane draws, about.
    pub(crate) shapes: usize,
    pub(crate) lanes: Vec<EventLane>,
    /// What the lanes paint, for the record.
    pub(crate) mix: String,
}

/// The shape instances `lane` draws on the GPU.
fn painted(theme: &Theme, lane: &EventLane) -> usize {
    let body = Rect::from_min_size(Pos2::ZERO, vec2(LANE_PX, EVENTS_ACROSS_PX));
    let surface = Surface {
        track: eventfull_store::LaneTrack::of(TrackId(0)),
        rect: body,
        clip: body,
        orientation: Orientation::Horizontal,
        body: Body::Events(lane),
        layer: Layer::default(),
        focus: None,
        highlight: None,
        filter: None,
        kept: &eventfull_timeline::kept::Kept::default(),
    };
    eventfull_gpu::instances(theme, &surface, 1.0)
}

/// A window from `start_s` whose lane, in `glyph`, draws `shapes` instances within [DENSE_TOLERANCE]: its span grown
/// until the instances cross the target, then bisected; `None` where no span gets there.
fn window(
    painter: &egui::Painter,
    theme: &Theme,
    run: &EventsRun,
    (start_s, glyph): (f64, GroupGlyph),
    shapes: usize,
) -> Res<Option<(EventLane, usize)>> {
    let target = shapes as f64;
    let within = |p: &usize| (*p as f64 - target).abs() <= DENSE_TOLERANCE * target;
    let below = |p: &usize| (*p as f64) < target;
    let at = |span_s: f64| -> Res<(EventLane, usize)> {
        let lane = lay(painter, theme, run, (start_s, span_s), glyph)?;
        let p = painted(theme, &lane);
        Ok((lane, p))
    };
    let mut a = DENSE_SPAN_MIN.get();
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

/// Six lanes of about `shapes` instances each from a busy CAN bus (bursts of about 12 frames every 2 ms): two windows
/// meant for each group glyph. A block or hatched group draws a few instances where a histogram draws a bar a bin, so
/// a glyph that cannot reach the target gives way to the histogram.
fn dense_lanes(painter: &egui::Painter, theme: &Theme, shapes: usize) -> Res<Dense> {
    let run = busy_run(10, (0.002, 12.0, 0.000_05), DENSE_FRAMES)?;
    let (mut lanes, mut sum, mut glyphs) = (Vec::new(), 0, Vec::new());
    for (k, glyph) in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched].into_iter().enumerate() {
        for start_s in [10.0 + 200.0 * k as f64, 110.0 + 200.0 * k as f64] {
            let (found, used) = match window(painter, theme, &run, (start_s, glyph), shapes)? {
                Some(f) => (Some(f), glyph),
                None => (window(painter, theme, &run, (start_s, GroupGlyph::Histogram), shapes)?, GroupGlyph::Histogram),
            };
            let (lane, p) = found.ok_or_else(|| format!("no window at {start_s} s draws {shapes} instances"))?;
            sum += p;
            glyphs.push(format!("{used:?}").to_lowercase());
            lanes.push(lane);
        }
    }
    let mix = format!("{} instances a lane; lanes in {}; {}", sum / lanes.len().max(1), glyphs.join(", "), marks(&lanes));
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
                // a state's band is a span drawn across the band
                Glyph::Span | Glyph::State { .. } => spans += 1,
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
