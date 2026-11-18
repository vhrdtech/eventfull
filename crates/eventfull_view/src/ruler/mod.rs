//! The time ruler's layout (frame 12, element E2): what a painter draws, in points along the [TimeAxis] and in
//! which scale, without egui.
//!
//! One ladder, tick life and label fit serve the three styles (S2, OQ13): [RulerStyle::Instrument] (the default:
//! wall-time labels, one comb, the spine, the offset comb and landmarks), [RulerStyle::Vernier] (a wall comb and an
//! offset comb facing across a hairline) and [RulerStyle::Compact] (wall labels over one comb of offsets). Offsets
//! count from the cursor, else from the window start (OQ14 (a)). The painter places each part across the ruler by
//! style and [Orientation]; the layout only answers along the axis, tick lengths and texts.
//!
//! Ticks, labels and offsets are exact: each clock's [Grid] holds its ticks and every ladder step down to its tick.
//! Above a day, wall time is a UTC calendar on clocks counting from the Unix epoch (days of 86 400 s, no leap
//! seconds; a time zone is a later setting). Texts of rounded values start with [APPROX].

mod clock;
mod ladder;
mod text;

pub use crate::exact::{DIGITS_MAX, Grid, Instant, civil_from_days, days_from_civil};
pub use clock::{ClockComb, DEVICE_TICK_SCALE, Jump, MapRate, mapped_comb, own_comb};
pub use ladder::{
    APPEAR_PX, DAY_S, FAINT_PX, Level, MAJOR_LEN, Rung, SPACING_MAX_PX, TICK_LEN_MAX, chain, ladder, levels, nests, tick_len,
};
pub use text::{
    APPROX, DateStyle, EXACT_DIGITS_MAX, GROUP_FROM_DIGITS, MINUS, RulerSize, SUFFIX_MIN_CHARS, THIN_SPACE, WallShape, YEAR_GROUP, delta,
    dmy_label, dmy_prefix, exact_digits, fmt_dur, fmt_dur_exact, fmt_hz, fmt_off, fmt_seconds, fmt_wall, fmt_wall_exact, split_prefix,
};

use eventfull_time::{Clock, ClockOrigin, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::axis::{IdleMode, Orientation, Piece, TimeAxis};
use crate::spans::{Spans, gallop, within};

/// Room a horizontal label needs beyond its width, in points.
pub const LABEL_GAP_H: f64 = 14.0;
/// The along extent of one line of a vertical label, in points.
pub const LINE_PX: f64 = 12.0;
/// Room a vertical label needs beyond its lines, in points.
pub const LABEL_GAP_V: f64 = 8.0;
/// The least gap between two placed labels or landmarks, in points.
pub const SLOT_GAP: f64 = 4.0;
/// The distance over which a label fades out as it nears a ruler end or a taken slot, in points: a label moved
/// slowly fades slowly, and nothing changes while the view is still.
pub const LABEL_FADE_PX: f64 = 24.0;

/// A label's opacity at `clear` points from the nearest ruler end or taken slot: 1 from `fade_px` on, falling
/// linearly to 0 at 0; 1 when `fade_px` is 0.
pub fn label_alpha(clear: f64, fade_px: f64) -> f64 {
    if fade_px <= 0.0 { 1.0 } else { (clear / fade_px).clamp(0.0, 1.0) }
}
/// Room around the cursor flag a vertical ruler's wall labels keep clear of, each way, in points.
pub const FLAG_HALF_V: f64 = 9.0;
/// Padding the cursor flag adds to its text width, in points.
pub const FLAG_PAD: f64 = 10.0;
/// Room a vertical cursor flag of several lines keeps beyond them each way, in points.
pub const FLAG_PAD_V: f64 = 3.0;
/// Room each label keeps from a selection edge, each way, in points.
pub const SEL_EDGE_PX: f64 = 2.0;
/// The longest ruler laid out, in points: ticks and labels past it are not made, whatever the viewport.
pub const RULER_LEN_PX_MAX: f64 = 16_384.0;

/// The three ruler styles of frame 12 (S2, OQ13); [RulerStyle::Instrument] is the default.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum RulerStyle {
    /// A, the instrument scale: wall-time labels, one comb, the spine, the offset comb and landmarks under it.
    #[default]
    Instrument,
    /// B, the vernier: a wall-time comb and an offset comb facing across a hairline.
    Vernier,
    /// C, compact: wall-time labels over one growing comb of offsets.
    Compact,
}

impl RulerStyle {
    /// The style itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> RulerStyle {
        match self {
            RulerStyle::Unknown(_) => RulerStyle::Instrument,
            s => s,
        }
    }

    /// Every style, in switch order.
    pub const ALL: [RulerStyle; 3] = [RulerStyle::Instrument, RulerStyle::Vernier, RulerStyle::Compact];

    /// Its letter on the switch: A, B or C.
    pub fn letter(self) -> &'static str {
        match self {
            RulerStyle::Instrument | RulerStyle::Unknown(_) => "A",
            RulerStyle::Vernier => "B",
            RulerStyle::Compact => "C",
        }
    }

    /// Points across a vertical ruler a label of `scale` may take; a wider one moves to a coarser level.
    pub fn label_room_v(self, scale: Scale) -> f64 {
        match (self, scale) {
            (RulerStyle::Instrument | RulerStyle::Unknown(_), Scale::Wall) => 58.0,
            (RulerStyle::Instrument | RulerStyle::Unknown(_), Scale::Offset) => 64.0,
            (RulerStyle::Vernier, Scale::Wall) | (RulerStyle::Compact, _) => 54.0,
            (RulerStyle::Vernier, Scale::Offset) => 56.0,
        }
    }

    /// Room across a vertical ruler the cursor flag may take.
    pub fn flag_room_v(self) -> f64 {
        match self {
            RulerStyle::Compact => 70.0,
            _ => 104.0,
        }
    }
}

/// Which of the ruler's two scales a tick or label belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scale {
    /// Wall time, from the clock's origin.
    Wall,
    /// Offsets from the reference: the cursor, else the window start.
    Offset,
}

/// What a view's offsets count from (S26, OQ14): the setting, kept in `ViewState` as session state; a view's saved
/// layout does not hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OffsetReference {
    /// The cursor when one is set, else the window start.
    #[default]
    CursorElseStart,
    /// Always the window start.
    WindowStart,
    /// A tick the user pinned.
    Pinned(Tick),
}

/// What the laid-out offsets count from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reference {
    /// The cursor.
    Cursor,
    /// The window's start.
    WindowStart,
    /// The pinned reference.
    Pinned,
}

/// A tick of one comb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerTick {
    /// Points along the axis.
    pub along: f64,
    /// Its length across the ruler, in points.
    pub len: f64,
    /// Drawn in `ink3` (true) or the faint `ink4`.
    pub major: bool,
    /// The comb it belongs to.
    pub scale: Scale,
    /// Its opacity, 0 to 1: below 1 inside a fold that is closing ([Fold::closed](crate::Fold::closed)).
    pub alpha: f64,
}

/// A label on one scale, centred on its tick along the axis.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerLabel {
    /// Points along the axis of its tick.
    pub along: f64,
    /// The text, past the shared prefix on the wall scale.
    pub text: String,
    /// Bold: its tick is on the level two steps coarser than the labelled one.
    pub bold: bool,
    /// The scale it reads.
    pub scale: Scale,
    /// No labelled tick fits in the window: this label names the tick containing the window's start and sits at the
    /// start edge, `along` being its middle.
    pub edge: bool,
    /// Its opacity, 0 to 1, from where it is ([label_alpha]): it fades out as it nears the ruler's ends or what
    /// takes its room (the cursor flag, a selection edge, a fold, a landmark), so panning never pops it. The edge
    /// label fades in as the last tick label fades out.
    pub alpha: f64,
}

/// What a stretch of the spine shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpineKind {
    /// Some track has data: solid.
    Data,
    /// The selection: accent.
    Selection,
}

/// A stretch of the spine; the rest of it is hollow (idle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpineRun {
    /// Points along the axis at its start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// What it shows.
    pub kind: SpineKind,
}

/// What a landmark marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LandmarkKind {
    /// The selection's extent, inside it, bold.
    Span,
    /// A selection edge's offset from the reference, just outside the edge.
    Edge,
    /// A numbered marker and its offset, with a leader from its tick when pushed aside.
    Marker,
}

/// A landmark under the spine: it wins over offset labels.
#[derive(Debug, Clone, PartialEq)]
pub struct Landmark {
    /// Points along the axis of the text's middle.
    pub along: f64,
    /// Points along the axis of what it marks: the leader runs from here to `along`.
    pub at: f64,
    /// The text; a second line follows a newline (the rate, vertical).
    pub text: String,
    /// What it marks.
    pub kind: LandmarkKind,
    /// Its opacity, 0 to 1: it fades out as it nears the ruler's ends ([label_alpha]).
    pub alpha: f64,
}

/// The cursor's flag on the ruler.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorFlag {
    /// Points along the axis of the cursor.
    pub along: f64,
    /// The cursor tick's wall time in full, down to the clock's tick where its decimal terminates ([APPROX] where it
    /// does not): horizontally without the date when the prefix holds it; vertically past the prefix, on more lines
    /// where one is too wide.
    pub text: String,
}

/// A folded idle stretch on the ruler.
#[derive(Debug, Clone, PartialEq)]
pub struct FoldMark {
    /// Points along the axis at the band's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// The whole idle stretch's length, "34.7 s", also where it runs past the window.
    pub text: String,
    /// The pill's opacity, 0 to 1: how closed the fold is ([Fold::closed](crate::Fold::closed)).
    pub alpha: f64,
}

/// The pill over an idle stretch shown in true time, which skips it.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipPill {
    /// Points along the axis at the stretch's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// "skip 34.7 s idle ›".
    pub text: String,
    /// The idle stretch it skips.
    pub span: TickSpan,
}

/// The selection on the ruler: a wash between its edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionMark {
    /// Points along the axis at its start, held to the axis.
    pub along0: f64,
    /// Points along the axis at its end, held to the axis.
    pub along1: f64,
}

/// Everything a ruler draws, along the axis.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerLayout {
    /// The style laid out.
    pub style: RulerStyle,
    /// The ruler size it was fitted at, [LabelFit::scale]; the painter draws across at it.
    pub scale: f64,
    /// The orientation the labels were fitted for.
    pub orientation: Orientation,
    /// Ticks of both combs.
    pub ticks: Vec<RulerTick>,
    /// Labels of both scales.
    pub labels: Vec<RulerLabel>,
    /// The wall-time prefix every wall label leaves out, shown once in the head ("18 Nov 2026 12:03:14.").
    pub prefix: String,
    /// The spine's data and selection stretches (instrument style).
    pub spine: Vec<SpineRun>,
    /// Landmarks: the selection's extent and edges, markers (instrument style; the extent alone in the vernier).
    pub landmarks: Vec<Landmark>,
    /// The cursor's flag, when the cursor is on the axis.
    pub cursor: Option<CursorFlag>,
    /// The selection, when it overlaps the axis.
    pub selection: Option<SelectionMark>,
    /// Folded idle stretches.
    pub folds: Vec<FoldMark>,
    /// Skip pills over idle stretches in true time.
    pub skips: Vec<SkipPill>,
    /// What offsets count from.
    pub reference: Reference,
    /// Points along the axis of the reference, when it is on the axis.
    pub reference_along: Option<f64>,
}

/// What the ruler shows besides its scales, on the axis' clock.
#[derive(Debug, Clone, Copy)]
pub struct RulerInput<'a> {
    /// The style to lay out.
    pub style: RulerStyle,
    /// The reference clock: its rate and origin.
    pub clock: &'a Clock,
    /// The cursor.
    pub cursor: Option<Tick>,
    /// The selected range.
    pub selection: Option<TickSpan>,
    /// Numbered point markers.
    pub markers: &'a [(Tick, u32)],
    /// Stretches where some track has data: solid on the spine.
    pub data: &'a Spans,
    /// Idle stretches: in [IdleMode::TrueTime] each gets a skip pill.
    pub idle: &'a Spans,
    /// What offsets count from (S26).
    pub reference: OffsetReference,
    /// How dates read (S29).
    pub date: DateStyle,
}

/// How labels fit: the painter's text width, and the orientation that decides their extent along the axis.
#[derive(Clone, Copy)]
pub struct LabelFit<'a> {
    /// Which way time runs.
    pub orientation: Orientation,
    /// The width of `text` in points, bold or not, in the ruler's tick font.
    pub width: &'a dyn Fn(&str, bool) -> f64,
    /// The distance over which labels fade near a ruler end or a taken slot, [LABEL_FADE_PX]; 0 never fades.
    pub fade_px: f64,
    /// The ruler's size as a factor of the design's ([RulerSize::factor]): line heights, gaps and the room across a
    /// vertical ruler grow with it; `width` measures in the font of that size.
    pub scale: f64,
}

impl<'a> LabelFit<'a> {
    /// The fit of labels measured by `width`, fading over [LABEL_FADE_PX].
    pub fn new(orientation: Orientation, width: &'a dyn Fn(&str, bool) -> f64) -> LabelFit<'a> {
        LabelFit { orientation, width, fade_px: LABEL_FADE_PX, scale: 1.0 }
    }

    /// `px` design points at the ruler's size.
    pub fn px(&self, px: f64) -> f64 {
        px * self.scale
    }

    /// The label's extent along the axis without its gap: its width, or its lines' height.
    pub fn size(&self, text: &str, bold: bool) -> f64 {
        match self.orientation {
            Orientation::Horizontal => text.split('\n').map(|l| (self.width)(l, bold)).fold(0.0, f64::max),
            Orientation::Vertical => (text.split('\n').count()) as f64 * self.px(LINE_PX),
        }
    }

    /// The spacing a label of `lines` lines needs along the axis: text width + 14 horizontally, 12 per line + 8
    /// vertically.
    pub fn need(&self, text: &str, bold: bool, lines: usize) -> f64 {
        match self.orientation {
            Orientation::Horizontal => (self.width)(text, bold) + self.px(LABEL_GAP_H),
            Orientation::Vertical => lines as f64 * self.px(LINE_PX) + self.px(LABEL_GAP_V),
        }
    }

    /// Whether each line of `text` fits in `room` points across a vertical ruler; always true horizontally.
    pub fn fits_across(&self, text: &str, bold: bool, room: f64) -> bool {
        self.orientation == Orientation::Horizontal || text.split('\n').all(|l| (self.width)(l, bold) <= room)
    }
}

/// Spans already taken on one line of the ruler, to keep labels apart.
#[derive(Debug, Default)]
pub(crate) struct Slots(Vec<(f64, f64)>);

impl Slots {
    fn free(&self, a: f64, b: f64) -> bool {
        self.0.iter().all(|(x, y)| b + SLOT_GAP <= *x || a >= *y + SLOT_GAP)
    }

    fn take(&mut self, a: f64, b: f64) {
        self.0.push((a, b));
    }

    /// How many are taken.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether `a..b` keeps clear of the first `hard` slots.
    fn free_of(&self, a: f64, b: f64, hard: usize) -> bool {
        self.0.iter().take(hard).all(|(x, y)| b + SLOT_GAP <= *x || a >= *y + SLOT_GAP)
    }

    /// Points from `a..b` to the nearest of the first `hard` slots, past the gap kept from them.
    fn clearance(&self, a: f64, b: f64, hard: usize) -> f64 {
        self.0
            .iter()
            .take(hard)
            .map(|(x, y)| if b <= *x { *x - b - SLOT_GAP } else { a - *y - SLOT_GAP })
            .fold(f64::INFINITY, f64::min)
    }
}

/// A stretch of the axis on which instants of one clock map linearly to points.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    /// The first and last instant on it.
    pub lo: Instant,
    pub hi: Instant,
    /// An instant and its place, close to the run, so f64 keeps precision.
    pub base: Instant,
    pub base_along: f64,
    pub px_per_s: f64,
    /// The opacity of its ticks and labels: 1 on true time, `1 - closed` across a fold that is closing.
    pub fade: f64,
}

impl Run {
    fn along(&self, g: &Grid, t: Instant) -> f64 {
        self.base_along + g.seconds(t, self.base) * self.px_per_s
    }
}

/// The axis' pieces as runs of its clock's instants, up to [RULER_LEN_PX_MAX], and the folds still partly open as
/// runs on their own scale that fade as they close.
fn runs(axis: &TimeAxis) -> Vec<Run> {
    let max = axis.len_px().min(RULER_LEN_PX_MAX);
    let pieces = axis.pieces().iter().map(|p| (*p, 1.0));
    let open = axis.folds().iter().filter(|f| f.closed < 1.0).map(|f| {
        let p = Piece { t0_s: f.t0_s, t1_s: f.t1_s, along0: f.along0, along1: f.along1 };
        (p, 1.0 - f.closed)
    });
    let mut all: Vec<(Piece, f64)> = pieces.chain(open).filter(|(p, _)| p.along0 < max && p.t1_s > p.t0_s).collect();
    all.sort_by(|x, y| x.0.along0.total_cmp(&y.0.along0));
    all.into_iter()
        .map(|(p, fade)| {
            let t1 = if p.along1 > max { p.seconds(max) } else { p.t1_s };
            let lo = axis.instant_ceil(p.t0_s);
            Run {
                lo,
                hi: axis.instant_floor(t1),
                base: lo,
                base_along: p.along(axis.seconds_of_instant(lo)),
                px_per_s: (p.along1 - p.along0) / (p.t1_s - p.t0_s),
                fade,
            }
        })
        .collect()
}

/// One scale's steps: the clock's grid, its ladder, the levels drawn at this zoom, and the zero they count from.
#[derive(Clone, Copy)]
pub(crate) struct Steps<'a> {
    pub grid: &'a Grid,
    pub ladder: &'a [Rung],
    pub levels: &'a [Level],
    pub origin: Instant,
}

impl Steps<'_> {
    /// The first step of `rung` at or after `t`.
    fn first(&self, rung: Rung, t: Instant) -> Instant {
        let f = rung.floor(t, self.origin, self.grid);
        if f < t { rung.next(f, self.grid) } else { f }
    }
}

/// Ticks of a comb at the ladder's steps, each as long as its coarsest level, scaled by `k`.
pub(crate) fn comb(runs: &[Run], st: &Steps, k: f64, scale: Scale, out: &mut Vec<RulerTick>) {
    let Some(fine) = st.levels.first() else { return };
    let g = st.grid;
    // levels past the first at full length draw no longer ticks: leave them out
    let full = st
        .levels
        .iter()
        .position(|l| tick_len(l.spacing_px) >= TICK_LEN_MAX)
        .map_or(st.levels.len(), |i| i + 1);
    let st = &Steps { levels: st.levels.get(..full).unwrap_or(st.levels), ..*st };
    // fixed steps, each a whole number of the finest: a tick's coarsest level follows from its index
    let fixed = fine.rung.step_units(g).and_then(|sf| {
        let mut ratios = Vec::with_capacity(st.levels.len());
        for l in st.levels {
            let s = l.rung.step_units(g)?;
            ratios.push((u64::try_from(s / sf).ok().filter(|_| s % sf == 0)?, l.spacing_px));
        }
        Some((sf, ratios))
    });
    for r in runs {
        let t0 = st.first(fine.rung, r.lo);
        if t0 > r.hi {
            continue;
        }
        if let Some((sf, ratios)) = &fixed
            && let (Some(span), Some(from)) = (g.units(g.sub(r.hi, t0)), g.units(g.sub(t0, st.origin)))
            && let Ok(n) = u64::try_from(span / sf + 1)
        {
            let idx0 = from / sf;
            let phases: Vec<u64> = ratios.iter().map(|(q, _)| idx0.rem_euclid(i128::from(*q)) as u64).collect();
            let (a0, step_px) = (r.along(g, t0), *sf as f64 / g.per_s() as f64 * r.px_per_s);
            for i in 0..n {
                let spacing = ratios
                    .iter()
                    .zip(&phases)
                    .rev()
                    .find(|((q, _), p)| (*p + i) % q == 0)
                    .map_or(fine.spacing_px, |((_, sp), _)| *sp);
                let len = tick_len(spacing);
                out.push(RulerTick {
                    along: a0 + i as f64 * step_px,
                    len: len * k,
                    major: len >= MAJOR_LEN,
                    scale,
                    alpha: r.fade,
                });
            }
            continue;
        }
        let mut t = t0;
        while t <= r.hi {
            let spacing = st
                .levels
                .iter()
                .rev()
                .find(|l| l.rung.holds(t, st.origin, st.grid))
                .map_or(fine.spacing_px, |l| l.spacing_px);
            let len = tick_len(spacing);
            out.push(RulerTick {
                along: r.along(st.grid, t),
                len: len * k,
                major: len >= MAJOR_LEN,
                scale,
                alpha: r.fade,
            });
            t = fine.rung.next(t, st.grid);
        }
    }
}

/// How one scale's labels read.
pub(crate) struct LabelSpec<'a> {
    /// The label of instant `t` at a level of `rung`; `None` where it cannot be written.
    pub text: &'a dyn Fn(Instant, Rung) -> Option<String>,
    /// The wall scale: labels leave out the prefix they share, and an edge label names the tick the window starts in.
    pub wall: Option<WallSpec<'a>>,
    /// Lines of a label, for the vertical fit.
    pub lines: usize,
    /// Room across a vertical ruler.
    pub room_v: f64,
}

/// What the wall scale adds to its labels.
#[derive(Clone, Copy)]
pub(crate) struct WallSpec<'a> {
    /// The full text of an instant, exact where its decimal terminates: the edge label's.
    pub exact: &'a dyn Fn(Instant) -> String,
    /// The window's start, rounded down to the grid's unit.
    pub start: Instant,
    /// Labels and texts are ISO; each label is written day, month, year past its prefix ([dmy_label]).
    pub dmy: bool,
}

impl WallSpec<'_> {
    /// `label`, ISO past the ISO `prefix`, as the scale writes it.
    fn style(&self, prefix: &str, label: &str) -> String {
        match self.dmy {
            true => dmy_label(prefix, label),
            false => label.to_owned(),
        }
    }
}

/// A label before placement.
#[derive(Debug, Clone)]
pub(crate) struct LabelAt {
    pub at: Instant,
    pub along: f64,
    pub text: String,
    pub bold: bool,
    /// Its run's fade.
    pub fade: f64,
}

/// The edge label: the tick the window starts in, past `prefix`, the ticks' prefix or one of its own.
#[derive(Debug, Clone)]
pub(crate) struct Edge {
    pub label: LabelAt,
    pub prefix: String,
}

/// Labels of the chosen level, before placement, and the edge label for when none of them is placed.
pub(crate) struct Labelled {
    pub ticks: Vec<LabelAt>,
    pub edge: Option<Edge>,
    pub prefix: String,
    /// The labelled level's rung.
    pub level: Option<Rung>,
}

/// `full` past the prefix it shares with nothing else, which keeps [SUFFIX_MIN_CHARS] characters.
fn own_split(full: &str) -> (String, String) {
    let (prefix, cut) = split_prefix(std::slice::from_ref(&full.to_owned()));
    (prefix, full.chars().skip(cut).collect())
}

/// Chooses the finest level whose labels fit and writes them: a wall label's sample is the window start past the
/// prefix it shares with the window end; an offset's is nine steps. A wall scale also gets an edge label naming the
/// clock tick the window starts in, in full, for when no labelled tick is placed: below the finest level, where no
/// level's labels fit across a vertical ruler, or where none of them finds room.
pub(crate) fn label_level(runs: &[Run], st: &Steps, spec: &LabelSpec, fit: &LabelFit) -> Option<Labelled> {
    let (first, last) = (runs.first()?.lo, runs.last()?.hi);
    let g = st.grid;
    let sample = |l: &Level| -> Option<String> {
        if let Some(w) = spec.wall {
            let a = (spec.text)(first, l.rung)?;
            let (p, cut) = split_prefix(&[a.clone(), (spec.text)(last, l.rung)?]);
            Some(w.style(&p, &a.chars().skip(cut).collect::<String>()))
        } else {
            // the longest of nine steps from the origin and the level's first and last steps in view: a device's
            // seconds since boot or an offset far from its reference write longer than the steps near zero
            let mut t = st.origin;
            for _ in 0..9 {
                t = l.rung.next(t, g);
            }
            let ends = [t, st.first(l.rung, first), l.rung.floor(last, st.origin, g)];
            ends.iter().filter_map(|t| (spec.text)(*t, l.rung)).max_by_key(|s| s.chars().count())
        }
    };
    let fits =
        |l: &Level| sample(l).is_some_and(|s| l.spacing_px >= fit.need(&s, false, spec.lines) && fit.fits_across(&s, false, spec.room_v));
    // only levels drawn with the finest can be labelled
    let finest = st.levels.first().map(|l| l.rung);
    let level = st.levels.iter().filter(|l| finest.is_none_or(|f| nests(f, l.rung))).find(|l| fits(l)).copied();
    let mut ticks = Vec::new();
    if let Some(level) = level {
        let bold = st.ladder.iter().skip(level.index + 1).filter(|r| nests(level.rung, **r)).nth(1).copied();
        for r in runs {
            let mut t = st.first(level.rung, r.lo);
            while t <= r.hi {
                if let Some(text) = (spec.text)(t, level.rung) {
                    let bold = bold.is_some_and(|b| b.holds(t, st.origin, g));
                    ticks.push(LabelAt { at: t, along: r.along(g, t), text, bold, fade: r.fade });
                }
                t = level.rung.next(t, g);
            }
        }
    }
    let rung = level.map(|l| l.rung);
    let Some(wall) = spec.wall else {
        return level.map(|_| Labelled { ticks, edge: None, prefix: String::new(), level: rung });
    };
    // a window starting outside the clock's ticks names its first or last tick
    let start = wall.start.clamp(g.tick(Tick(i64::MIN)), g.tick(Tick(i64::MAX)));
    let edge_at = g.tick_at(start).map(|k| g.tick(k));
    let edge_full = edge_at.map(|at| (at, (wall.exact)(at)));
    let own = |at: Instant, full: &str| {
        let (prefix, text) = own_split(full);
        let text = wall.style(&prefix, &text);
        Edge {
            label: LabelAt { at, along: 0.0, text, bold: false, fade: 1.0 },
            prefix,
        }
    };
    if ticks.is_empty() {
        let edge = edge_full.map(|(at, full)| own(at, &full));
        let prefix = edge.as_ref().map(|e| e.prefix.clone()).unwrap_or_default();
        return edge.is_some().then_some(Labelled { ticks, edge, prefix, level: rung });
    }
    let full: Vec<String> = ticks.iter().map(|t| t.text.clone()).collect();
    let (prefix, cut) = split_prefix(&full);
    for t in &mut ticks {
        t.text = wall.style(&prefix, &t.text.chars().skip(cut).collect::<String>());
    }
    let edge = edge_full.map(|(at, full)| match full.strip_prefix(prefix.as_str()).map(|r| wall.style(&prefix, r)) {
        Some(rest) if !prefix.is_empty() && fit.fits_across(&rest, false, spec.room_v) => Edge {
            label: LabelAt { at, along: 0.0, text: rest, bold: false, fade: 1.0 },
            prefix: prefix.clone(),
        },
        _ => own(at, &full),
    });
    Some(Labelled { ticks, edge, prefix, level: rung })
}

/// Where labels may go: inside `0..len`, clear of `slots`, within `room_v` across a vertical ruler.
pub(crate) struct Room<'a> {
    pub len: f64,
    pub room_v: f64,
    pub lines: usize,
    pub slots: &'a mut Slots,
    /// The slots taken before any label of this line: labels fade as they near them.
    pub hard: usize,
    /// [LABEL_FADE_PX] or the input's.
    pub fade_px: f64,
}

/// Places labels where they fit, taking their room. Returns the instants and places of those placed.
pub(crate) fn place(labelled: &Labelled, scale: Scale, fit: &LabelFit, room: &mut Room, out: &mut Vec<RulerLabel>) -> Vec<(Instant, f64)> {
    let mut placed = Vec::new();
    for l in &labelled.ticks {
        put(l, l.along, false, scale, fit, room, out, &mut placed);
    }
    placed
}

/// Places the edge label at the start edge if it fits; the prefix it reads past when placed.
fn place_edge(e: &Edge, fit: &LabelFit, room: &mut Room, out: &mut Vec<RulerLabel>, placed: &mut Vec<(Instant, f64)>) -> Option<String> {
    let along = 1.0 + half_along(&e.label.text, false, fit, room.lines);
    let before = placed.len();
    put(&e.label, along, true, Scale::Wall, fit, room, out, placed);
    (placed.len() > before).then(|| e.prefix.clone())
}

/// No labelled tick placed: the edge label at the start edge. Where it reads past a prefix of its own, the head
/// shows that prefix and the cursor flag is written again past it; the edge label then keeps clear of the new flag.
/// Returns the span along the new flag takes, which may be longer than the old one's.
fn edge_label(
    e: &Edge,
    flag_at: Option<(Instant, f64)>,
    fc: &FlagCtx,
    room: &mut Room,
    out: &mut RulerLayout,
    placed: &mut Vec<(Instant, f64)>,
) -> Option<(f64, f64)> {
    let flag = flag_at.filter(|_| e.prefix != out.prefix).map(|(t, x)| cursor_flag(x, t, fc, &e.prefix));
    let end = 1.0 + 2.0 * half_along(&e.label.text, false, fc.fit, room.lines);
    if flag.as_ref().is_some_and(|f| end + SLOT_GAP > f.1) {
        return None;
    }
    if place_edge(e, fc.fit, room, &mut out.labels, placed).is_some() && e.prefix != out.prefix {
        out.prefix.clone_from(&e.prefix);
        if let Some(f) = flag {
            out.cursor = Some(f.0);
            return Some((f.1, f.2));
        }
    }
    None
}

/// Half a label's extent along the axis.
fn half_along(text: &str, bold: bool, fit: &LabelFit, lines: usize) -> f64 {
    match fit.orientation {
        Orientation::Horizontal => fit.size(text, bold) / 2.0,
        Orientation::Vertical => lines as f64 * fit.px(LINE_PX) / 2.0,
    }
}

/// Places `l` at `along` if it fits.
#[expect(clippy::too_many_arguments, reason = "the parts of one placement")]
fn put(
    l: &LabelAt,
    along: f64,
    edge: bool,
    scale: Scale,
    fit: &LabelFit,
    room: &mut Room,
    out: &mut Vec<RulerLabel>,
    placed: &mut Vec<(Instant, f64)>,
) {
    let h = half_along(&l.text, l.bold, fit, room.lines);
    let (a, b) = (along - h, along + h);
    // the edge label shares its room with tick labels fading out there
    let free = if edge {
        room.slots.free_of(a, b, room.hard)
    } else {
        room.slots.free(a, b)
    };
    if a < 1.0 || b > room.len - 1.0 || !free || !fit.fits_across(&l.text, l.bold, room.room_v) {
        return;
    }
    room.slots.take(a, b);
    let clear = (a - 1.0).min(room.len - 1.0 - b).min(room.slots.clearance(a, b, room.hard));
    let alpha = l.fade * if edge { 1.0 } else { label_alpha(clear, room.fade_px) };
    out.push(RulerLabel { along, text: l.text.clone(), bold: l.bold, scale, edge, alpha });
    placed.push((l.at, along));
}

/// The selection on the axis: its edges held to the axis and its ends exactly.
#[derive(Clone, Copy)]
struct Sel {
    along0: f64,
    along1: f64,
    start: Instant,
    end: Instant,
    /// Its length in units of the grid, `None` past `i128`.
    units: Option<i128>,
    per_s: i128,
}

/// The ruler over `axis`, its labels fitted by `fit`.
pub fn layout(axis: &TimeAxis, input: &RulerInput, fit: &LabelFit) -> RulerLayout {
    let clock = input.clock;
    let g = axis.grid();
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    let calendar = clock.origin() == ClockOrigin::UnixEpoch;
    let vertical = fit.orientation == Orientation::Vertical;
    let style = input.style.known();
    let runs = runs(axis);
    let (wall_ladder, off_ladder) = (ladder(g, calendar), ladder(g, false));
    let (wall_lv, off_lv) = (levels(&wall_ladder, axis.s_per_px()), levels(&off_ladder, axis.s_per_px()));

    let Anchors { cursor, reference, ref_at, reference_along, sel } = anchors(axis, input);
    let off = move |t: Instant| g.units(g.sub(t, ref_at)).map(|u| fmt_off(u, g.per_s()));

    let mut out = RulerLayout {
        style,
        scale: fit.scale,
        orientation: fit.orientation,
        ticks: Vec::new(),
        labels: Vec::new(),
        prefix: String::new(),
        spine: Vec::new(),
        landmarks: Vec::new(),
        cursor: None,
        selection: sel.map(|s| SelectionMark { along0: s.along0, along1: s.along1 }),
        folds: Vec::new(),
        skips: Vec::new(),
        reference,
        reference_along,
    };

    let mut wall_slots = Slots::default();
    let mut off_slots = Slots::default();
    for f in axis.folds() {
        out.folds.push(FoldMark {
            along0: f.along0,
            along1: f.along1,
            text: span_text(g, f.span),
            alpha: f.closed,
        });
        wall_slots.take(f.along0 - 1.0, f.along1 + 1.0);
        off_slots.take(f.along0 - 1.0, f.along1 + 1.0);
    }

    // the wall scale: labels first, so the cursor flag knows the prefix
    let wall_text = move |t: Instant, r: Rung| Some(fmt_wall(t, g, WallShape::of(r, calendar), calendar));
    let compact_v = style == RulerStyle::Compact && vertical;
    let wall_lines = if compact_v { 2 } else { 1 };
    let wall_exact = move |t: Instant| fmt_wall_exact(t, g, calendar);
    let dmy = calendar && input.date == DateStyle::DayMonthYear;
    let wall_spec = LabelSpec {
        text: &wall_text,
        wall: Some(WallSpec {
            exact: &wall_exact,
            start: axis.instant_floor(axis.start_s()),
            dmy,
        }),
        lines: wall_lines,
        room_v: fit.px(style.label_room_v(Scale::Wall)),
    };
    let wall_steps = Steps {
        grid: g,
        ladder: &wall_ladder,
        levels: &wall_lv,
        origin: Instant { sec: 0, sub: 0 },
    };
    let wall = label_level(&runs, &wall_steps, &wall_spec, fit);
    if let Some(w) = &wall {
        out.prefix = w.prefix.clone();
    }

    let fc = FlagCtx { g, calendar, dmy, style, fit, len };
    let flag_at = cursor.and_then(|(t, s)| Some((t, axis.along_at(s).filter(|x| *x <= len)?)));
    if let Some((t, x)) = flag_at {
        let flag = cursor_flag(x, t, &fc, &out.prefix);
        wall_slots.take(flag.1, flag.2);
        if vertical {
            // a vertical flag reaches across into the landmarks' column
            off_slots.take(flag.1, flag.2);
        }
        out.cursor = Some(flag.0);
    }
    if let Some(s) = sel {
        for x in [s.along0, s.along1] {
            wall_slots.take(x - SEL_EDGE_PX, x + SEL_EDGE_PX);
        }
    }

    let (wall_k, off_k) = match style {
        RulerStyle::Instrument | RulerStyle::Unknown(_) => (Some(1.0), 0.4),
        RulerStyle::Vernier => (Some(0.9), 0.9),
        RulerStyle::Compact => (None, 0.75),
    };
    let off_steps = Steps { grid: g, ladder: &off_ladder, levels: &off_lv, origin: ref_at };
    if let Some(k) = wall_k {
        let drawn = chain(&wall_lv, wall.as_ref().and_then(|w| w.level));
        comb(&runs, &Steps { levels: &drawn, ..wall_steps }, k, Scale::Wall, &mut out.ticks);
    }
    comb(&runs, &off_steps, off_k, Scale::Offset, &mut out.ticks);

    let hard = wall_slots.len();
    let mut wall_room = Room {
        len,
        room_v: fit.px(style.label_room_v(Scale::Wall)),
        lines: wall_lines,
        slots: &mut wall_slots,
        hard,
        fade_px: fit.fade_px,
    };
    let mut placed = wall
        .as_ref()
        .map(|w| place(w, Scale::Wall, fit, &mut wall_room, &mut out.labels))
        .unwrap_or_default();
    // the edge label fades in as the tick labels fade out, reading past their prefix while any is shown
    let shown = out.labels.iter().map(|l| l.alpha).fold(0.0, f64::max);
    if shown < 1.0
        && let Some(e) = wall.as_ref().and_then(|w| w.edge.as_ref())
        && (placed.is_empty() || e.prefix == out.prefix)
    {
        let n = out.labels.len();
        let rewritten = edge_label(e, flag_at, &fc, &mut wall_room, &mut out, &mut placed);
        if let Some((a, b)) = rewritten.filter(|_| vertical) {
            off_slots.take(a, b);
        }
        if let Some(l) = out.labels.get_mut(n) {
            l.alpha = 1.0 - shown;
        }
    }
    if compact_v {
        // two lines per label: under each wall time, that tick's offset from the reference, as opaque as it
        let walls: Vec<f64> = out.labels.iter().map(|l| l.alpha).collect();
        for ((t, along), alpha) in placed.into_iter().zip(walls) {
            let Some(text) = off(t) else { continue };
            if fit.fits_across(&text, false, fit.px(style.label_room_v(Scale::Offset))) {
                out.labels.push(RulerLabel {
                    along,
                    text,
                    bold: false,
                    scale: Scale::Offset,
                    edge: false,
                    alpha,
                });
            }
        }
    }

    let off_room_v = fit.px(style.label_room_v(Scale::Offset));
    let lm = Lm { fit, len, room_v: off_room_v };
    match style {
        RulerStyle::Instrument | RulerStyle::Unknown(_) => {
            spine(axis, clock, input.data, sel, &mut out.spine);
            if let Some(s) = sel {
                selection_landmarks(&lm, s, &off, &mut off_slots, &mut out.landmarks);
            }
        }
        RulerStyle::Vernier => {
            if let Some(s) = sel {
                span_landmark(&lm, s, 8.0, &mut off_slots, &mut out.landmarks);
            }
        }
        RulerStyle::Compact => {}
    }
    if let Some(s) = sel {
        for x in [s.along0, s.along1] {
            off_slots.take(x - SEL_EDGE_PX, x + SEL_EDGE_PX);
        }
    }
    if matches!(style, RulerStyle::Instrument | RulerStyle::Unknown(_)) {
        marker_landmarks(&lm, axis, input, &off, &mut off_slots, &mut out.landmarks);
    }
    if !compact_v {
        let off_text = move |t: Instant, _: Rung| off(t);
        let off_spec = LabelSpec { text: &off_text, wall: None, lines: 1, room_v: off_room_v };
        if let Some(o) = label_level(&runs, &off_steps, &off_spec, fit) {
            let hard = off_slots.len();
            let mut room = Room {
                len,
                room_v: off_room_v,
                lines: 1,
                slots: &mut off_slots,
                hard,
                fade_px: fit.fade_px,
            };
            place(&o, Scale::Offset, fit, &mut room, &mut out.labels);
        }
    }

    if axis.mode() == IdleMode::TrueTime {
        skip_pills(axis, clock, input.idle, fit, &mut out.skips);
    }
    if dmy {
        out.prefix = dmy_prefix(&out.prefix);
    }
    for l in &mut out.landmarks {
        let h = fit.size(&l.text, false) / 2.0;
        l.alpha = label_alpha((l.along - h - 1.0).min(len - 1.0 - l.along - h), fit.fade_px);
    }
    out
}

/// Where the cursor, the offsets' reference and the selection sit on the axis.
struct Anchors {
    /// The cursor's instant and its seconds from the axis start.
    cursor: Option<(Instant, f64)>,
    reference: Reference,
    /// The instant offsets count from.
    ref_at: Instant,
    reference_along: Option<f64>,
    sel: Option<Sel>,
}

/// The cursor, the offsets' reference and the selection of `input` on `axis`.
fn anchors(axis: &TimeAxis, input: &RulerInput) -> Anchors {
    let (clock, g) = (input.clock, axis.grid());
    let cursor = input.cursor.and_then(|t| Some((g.tick(t), axis.seconds_of(clock, t)?)));
    let pinned = match input.reference {
        OffsetReference::Pinned(t) => axis.seconds_of(clock, t).map(|s| (g.tick(t), s)),
        _ => None,
    };
    let (reference, ref_at, reference_along) = match (input.reference, cursor, pinned) {
        (OffsetReference::Pinned(_), _, Some((t, s))) => (Reference::Pinned, t, axis.along_at(s)),
        (OffsetReference::CursorElseStart, Some((t, s)), _) => (Reference::Cursor, t, axis.along_at(s)),
        _ => (Reference::WindowStart, axis.instant_ceil(axis.start_s()), Some(0.0)),
    };
    let sel = input.selection.and_then(|s| {
        let (a, b) = (axis.seconds_of(clock, s.start())?, axis.seconds_of(clock, s.end())?);
        let (along0, along1) = (axis.along_clamped(a), axis.along_clamped(b));
        let (start, end) = (g.tick(s.start()), g.tick(s.end()));
        let units = g.units(g.sub(end, start));
        (along1 > along0).then_some(Sel { along0, along1, start, end, units, per_s: g.per_s() })
    });
    Anchors { cursor, reference, ref_at, reference_along, sel }
}

/// The length of `span` on the clock of `g`, "34.7 s".
fn span_text(g: &Grid, span: TickSpan) -> String {
    let (num, den) = g.rate();
    let ticks = i128::from(span.end().0) - i128::from(span.start().0);
    match ticks.checked_mul(den) {
        Some(units) => fmt_dur(units, num),
        None => fmt_dur(ticks, num / den.max(1)),
    }
}

/// What the cursor flag is laid out with.
struct FlagCtx<'a> {
    g: &'a Grid,
    calendar: bool,
    dmy: bool,
    style: RulerStyle,
    fit: &'a LabelFit<'a>,
    len: f64,
}

/// `text` without the prefix `lead` (its own [APPROX] aside), keeping a leading [APPROX]; `None` where it does not
/// start with it.
fn past_lead(text: &str, lead: &str) -> Option<String> {
    let lead = lead.strip_prefix(APPROX).unwrap_or(lead);
    let (mark, rest) = match text.strip_prefix(APPROX) {
        Some(r) => ("~", r),
        None => ("", text),
    };
    Some(format!("{mark}{}", rest.strip_prefix(lead)?))
}

/// Joins a number and its unit where [wrap] must not break.
const NBSP: char = '\u{a0}';

/// `text` on lines each of which `fits`, broken at spaces and thin spaces (dropped there) and, with `points`, after
/// a point; a piece too wide for any line stands on its own.
fn wrap(text: &str, fits: &dyn Fn(&str) -> bool, points: bool) -> String {
    let mut pieces: Vec<(String, Option<char>)> = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        match c {
            ' ' | THIN_SPACE => pieces.push((std::mem::take(&mut word), Some(c))),
            '.' if points => {
                word.push(c);
                pieces.push((std::mem::take(&mut word), None));
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        pieces.push((word, None));
    }
    let (mut lines, mut line, mut sep): (Vec<String>, String, Option<char>) = (Vec::new(), String::new(), None);
    for (w, after) in pieces {
        let mut joined = line.clone();
        if let (false, Some(c)) = (joined.is_empty(), sep) {
            joined.push(c);
        }
        joined.push_str(&w);
        if line.is_empty() || fits(&joined) {
            line = joined;
        } else {
            lines.push(std::mem::replace(&mut line, w));
        }
        sep = after;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines.join("\n")
}

/// The flag's text for instant `t`: its full wall time, exact where the decimal terminates. Horizontally without the
/// date where the prefix holds it; vertically past the prefix, on two lines (more only where two do not fit) where
/// one is too wide.
fn flag_text(t: Instant, c: &FlagCtx, prefix: &str) -> String {
    let full = fmt_wall_exact(t, c.g, c.calendar);
    let dmy = |p: &str, l: &str| if c.dmy { dmy_label(p, l) } else { l.to_owned() };
    if c.fit.orientation == Orientation::Vertical {
        let text = past_lead(&full, prefix).map_or_else(|| dmy("", &full), |rest| dmy(prefix, &rest));
        let room = c.fit.px(c.style.flag_room_v() - FLAG_PAD);
        return wrap(&text, &|l| (c.fit.width)(l, true) <= room, true);
    }
    let date = format!("{} ", fmt_wall(t, c.g, WallShape::Day, c.calendar));
    match prefix.trim_start_matches(APPROX).starts_with(&date) && c.calendar {
        true => past_lead(&full, &date).unwrap_or(full),
        false => dmy("", &full),
    }
}

/// The cursor's flag at `x`, instant `t`, and the span along it the wall labels keep clear of.
fn cursor_flag(x: f64, t: Instant, c: &FlagCtx, prefix: &str) -> (CursorFlag, f64, f64) {
    let text = flag_text(t, c, prefix);
    if c.fit.orientation == Orientation::Vertical {
        let half = c.fit.px(FLAG_HALF_V).max(c.fit.size(&text, true) / 2.0 + c.fit.px(FLAG_PAD_V));
        return (CursorFlag { along: x, text }, x - half, x + half);
    }
    let half = (c.fit.size(&text, true) + c.fit.px(FLAG_PAD)) / 2.0;
    let m = x.clamp(half, (c.len - half).max(half));
    (CursorFlag { along: x, text }, m - half, m + half)
}

/// The stretches of `spans` that reach into the axis, found by bisection on ticks.
fn in_window<'s>(axis: &TimeAxis, clock: &Clock, spans: &'s Spans) -> &'s [TickSpan] {
    let anchor = axis.anchor();
    match (
        anchor.tick_at(clock, axis.start_s(), Rounding::Floor),
        anchor.tick_at(clock, axis.end_s(), Rounding::Ceil),
    ) {
        (Some(lo), Some(hi)) => within(spans.as_slice(), lo, hi),
        _ => &[],
    }
}

/// A skip pill over each idle stretch shown in true time, where its text fits. A stretch long enough holds one of
/// the points sampled every half pill along the axis, so only the stretches under those points are looked at.
fn skip_pills(axis: &TimeAxis, clock: &Clock, idle: &Spans, fit: &LabelFit, out: &mut Vec<SkipPill>) {
    let vertical = fit.orientation == Orientation::Vertical;
    let least = if vertical {
        2.0 * fit.px(LINE_PX)
    } else {
        fit.size("skip 0 s idle ›", true) + fit.px(LABEL_GAP_H)
    };
    let spans = in_window(axis, clock, idle);
    let (mut i, mut x) = (0, 0.0);
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    while x <= len {
        let sample = axis.anchor().tick_at(clock, axis.seconds_at(x), Rounding::Floor);
        x += least / 2.0;
        let Some(t) = sample else { continue };
        i = gallop(spans, i, |s| s.end() < t);
        let Some(s) = spans.get(i).filter(|s| s.start() <= t) else {
            continue;
        };
        if out.last().is_some_and(|p| p.span == *s) {
            continue;
        }
        let (Some(a), Some(b)) = (axis.seconds_of(clock, s.start()), axis.seconds_of(clock, s.end())) else {
            continue;
        };
        let (xa, xb) = (axis.along_clamped(a), axis.along_clamped(b));
        if xb - xa < least {
            continue;
        }
        let d = span_text(axis.grid(), *s);
        let text = if vertical {
            format!("skip {d} ›")
        } else {
            format!("skip {d} idle ›")
        };
        let room = if vertical {
            least
        } else {
            fit.size(&text, true) + fit.px(LABEL_GAP_H)
        };
        if xb - xa >= room {
            out.push(SkipPill { along0: xa, along1: xb, text, span: *s });
        }
    }
}

/// The spine's data stretches, at least a point long, those closer than a point merged, and the selection over them.
/// Stretches that end within a point of the spine drawn so far are passed over: the spine is exact to a point.
fn spine(axis: &TimeAxis, clock: &Clock, data: &Spans, sel: Option<Sel>, out: &mut Vec<SpineRun>) {
    let spans = in_window(axis, clock, data);
    let mut i = 0;
    while let Some(d) = spans.get(i) {
        i += 1;
        let (Some(a), Some(b)) = (axis.seconds_of(clock, d.start()), axis.seconds_of(clock, d.end())) else {
            continue;
        };
        for p in axis.pieces() {
            let (a, b) = (a.max(p.t0_s), b.min(p.t1_s));
            if b < a || p.along(a) >= RULER_LEN_PX_MAX {
                continue;
            }
            let (xa, xb) = (p.along(a), p.along(b));
            let xb = xb.max(xa + 1.0);
            match out.last_mut() {
                Some(last) if xa - last.along1 < 1.0 => last.along1 = last.along1.max(xb),
                _ => out.push(SpineRun { along0: xa, along1: xb, kind: SpineKind::Data }),
            }
        }
        if let Some(last) = out.last()
            && let Some(t) = axis.anchor().tick_at(clock, axis.seconds_at(last.along1 + 1.0), Rounding::Floor)
        {
            i = gallop(spans, i, |s| s.end() <= t);
        }
    }
    if let Some(s) = sel {
        out.push(SpineRun { along0: s.along0, along1: s.along1, kind: SpineKind::Selection });
    }
}

/// What landmarks are placed in: the fit, the axis' length and the room across a vertical ruler.
struct Lm<'a> {
    fit: &'a LabelFit<'a>,
    len: f64,
    room_v: f64,
}

/// The selection's extent inside it, with its rate when that fits too (on a second line vertically), keeping
/// `pad` points spare; false when neither fits.
fn span_landmark(lm: &Lm, s: Sel, pad: f64, taken: &mut Slots, out: &mut Vec<Landmark>) -> bool {
    let Some((short, rate)) = extent(s) else { return false };
    let vertical = lm.fit.orientation == Orientation::Vertical;
    // vertically the extent breaks where it is too wide across, never between a number and its unit
    let short = match (vertical, short.rsplit_once(' ')) {
        (true, Some((num, unit))) => {
            let fits = |l: &str| (lm.fit.width)(l, true) <= lm.room_v;
            wrap(&format!("{num}{NBSP}{unit}"), &fits, false).replace(NBSP, " ")
        }
        _ => short,
    };
    let long = rate.map(|r| {
        if vertical {
            format!("{short}\n{r}")
        } else {
            format!("{short} · {r}")
        }
    });
    for text in long.into_iter().chain([short]) {
        let w = lm.fit.size(&text, true);
        if w + pad >= s.along1 - s.along0 || !lm.fit.fits_across(&text, true, lm.room_v) {
            continue;
        }
        // the middle, else as near either end as the room taken allows
        let (lo, hi) = (s.along0 + pad / 2.0 + w / 2.0, s.along1 - pad / 2.0 - w / 2.0);
        if let Some(c) = [(s.along0 + s.along1) / 2.0, lo, hi].into_iter().find(|c| taken.free(c - w / 2.0, c + w / 2.0)) {
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: c, text, kind: LandmarkKind::Span, alpha: 1.0 });
            return true;
        }
    }
    false
}

/// The selection's extent and rate texts.
fn extent(s: Sel) -> Option<(String, Option<String>)> {
    s.units.map(|u| delta(u, s.per_s))
}

/// Points a pushed-aside marker label may move from its tick, in steps of this many points each way.
const MARKER_STEP_PX: f64 = 6.0;
/// Steps a marker label may move each way.
const MARKER_STEPS: usize = 6;
/// Points between a selection edge and its offset label.
const EDGE_GAP_PX: f64 = 5.0;

/// The instrument style's selection landmarks: its extent inside it (with its rate when it fits), its edges' offsets
/// just outside.
fn selection_landmarks(lm: &Lm, s: Sel, off: &dyn Fn(Instant) -> Option<String>, taken: &mut Slots, out: &mut Vec<Landmark>) {
    let placed = span_landmark(lm, s, 10.0, taken, out);
    let (Some(left), Some(right)) = (off(s.start), off(s.end)) else {
        return;
    };
    // too narrow for the extent: it follows the right edge's offset
    let right = match (placed, extent(s)) {
        (false, Some((short, _))) => format!("{right}  {short}"),
        _ => right,
    };
    let fit = lm.fit;
    let wl = fit.size(&left, false);
    let (a, b) = (s.along0 - EDGE_GAP_PX - wl, s.along0 - EDGE_GAP_PX);
    if a >= 1.0 && taken.free(a, b) && fit.fits_across(&left, false, lm.room_v) {
        taken.take(a, b);
        out.push(Landmark {
            along: (a + b) / 2.0,
            at: s.along0,
            text: left,
            kind: LandmarkKind::Edge,
            alpha: 1.0,
        });
    }
    let wr = fit.size(&right, false);
    let (a, b) = (s.along1 + EDGE_GAP_PX, s.along1 + EDGE_GAP_PX + wr);
    if b <= lm.len - 1.0 && taken.free(a, b) && fit.fits_across(&right, false, lm.room_v) {
        taken.take(a, b);
        out.push(Landmark {
            along: (a + b) / 2.0,
            at: s.along1,
            text: right,
            kind: LandmarkKind::Edge,
            alpha: 1.0,
        });
    }
}

/// Markers on their tick or pushed aside, "M1 −59.4 ms"; where that is too wide across, "M1"; else none.
fn marker_landmarks(
    lm: &Lm,
    axis: &TimeAxis,
    input: &RulerInput,
    off: &dyn Fn(Instant) -> Option<String>,
    taken: &mut Slots,
    out: &mut Vec<Landmark>,
) {
    let g = axis.grid();
    for &(t, num) in input.markers {
        let Some(x) = axis.seconds_of(input.clock, t).and_then(|s| axis.along_at(s)) else {
            continue;
        };
        let short = format!("M{num}");
        let long = off(g.tick(t)).map(|o| format!("{short} {o}"));
        let Some(text) = long.into_iter().chain([short]).find(|t| lm.fit.fits_across(t, false, lm.room_v)) else {
            continue;
        };
        let w = lm.fit.size(&text, false);
        let spot = (0..MARKER_STEPS)
            .flat_map(|k| [1.0, -1.0].map(|dir| x + dir * k as f64 * MARKER_STEP_PX))
            .find(|c| c - w / 2.0 >= 1.0 && c + w / 2.0 <= lm.len - 1.0 && taken.free(c - w / 2.0, c + w / 2.0));
        if let Some(c) = spot {
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: x, text, kind: LandmarkKind::Marker, alpha: 1.0 });
        }
    }
}
