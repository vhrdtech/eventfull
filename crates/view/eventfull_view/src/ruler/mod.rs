//! The time ruler's layout (frame 12, element E2): what a painter draws, in points along the [TimeAxis] and in
//! which scale, without egui.
//!
//! One ladder, tick life and label fit serve the three styles (S2, OQ13): [RulerStyle::Instrument] (the default:
//! wall-time labels, one comb, the spine, the offset comb and landmarks), [RulerStyle::Vernier] (a wall comb and an
//! offset comb facing across a hairline) and [RulerStyle::Compact] (wall labels over one comb of offsets). Offsets
//! count from the cursor, else from the window start (OQ14 (a)). The painter places each part across the ruler by
//! style and [Orientation]; the layout only answers along the axis, tick lengths and texts. Offsets count from whichever
//! stands still on screen while the transport plays: the playhead while follow holds it at its place and the page
//! scrolls under it, else where play began, so the offset comb holds still under a playhead that crosses the page.
//!
//! Ticks, labels and offsets are exact: each clock's [Grid] holds its ticks and every ladder step down to its tick.
//! Above a day, wall time is a UTC calendar on clocks counting from the Unix epoch, or on any clock whose tick 0 has
//! a known UTC ([RulerInput::wall_zero], TL-262): days of 86 400 s, no leap seconds; a time zone is a later setting.
//! Texts of rounded values start with [APPROX].

mod clock;
mod ladder;
mod landmarks;
mod offsets;
mod pointer;
mod text;

use landmarks::{Lm, marker_landmarks, selection_landmarks, span_landmark, spine};
use offsets::Offsets;

pub use crate::exact::{DIGITS_MAX, Grid, Instant, civil_from_days, days_from_civil};
pub use clock::{ClockComb, DEVICE_TICK_SCALE, Jump, MapRate, mapped_comb, own_comb};
pub use ladder::{
    APPEAR_PX, DAY_S, FAINT_PX, Level, MAJOR_LEN, Rung, SPACING_MAX_PX, TICK_LEN_MAX, chain, ladder, levels, nests, tick_len,
};
pub use pointer::{BESIDE_GAP, ClockTag, Pointed, PointerTag};
pub use text::{
    APPROX, DateStyle, EXACT_DIGITS_MAX, GROUP_FROM_DIGITS, MINUS, RulerSize, SUFFIX_MIN_CHARS, THIN_SPACE, WallShape, YEAR_GROUP,
    dmy_label, dmy_prefix, exact_digits, fmt_seconds, fmt_wall, fmt_wall_exact, split_prefix,
};
pub(crate) use text::{fmt_wall_moment, scaled_round};

use eventfull_time::{Clock, ClockOrigin, FloatSecs, Moment, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::axis::{IdleMode, Orientation, Piece, TimeAxis};
use crate::moments::MomentSpan;
use crate::spans::{Spans, gallop, within};
use crate::time_text::{Extent, HeldExtent, duration_of, duration_on};

/// Room a horizontal label needs beyond its width, in points.
pub const LABEL_GAP_HORIZONTAL: f64 = 14.0;
/// The along extent of one line of a vertical label, in points.
pub const LINE_PX: f64 = 12.0;
/// Room a vertical label needs beyond its lines, in points.
pub const LABEL_GAP_V: f64 = 8.0;
/// The least gap between two placed labels or landmarks, in points.
pub const SLOT_GAP: f64 = 4.0;
/// Wall labels are fitted for windows across the boundary of every rung up to this many window spans long, so the level
/// holds where a window crosses one.
///
/// A window crosses a longer one in fewer than one place in this many, and labels grown longer there drop for room
/// while the level holds.
pub const CROSSING_SPANS_MAX: f64 = 20.0;
/// Steps of a rung tried to find one of its boundaries that is no longer rung's: every ladder rung nests at most
/// this many times in the next one that is not its multiple.
const CROSSING_STEPS_MAX: usize = 64;
/// The distance over which a label fades out as it nears a ruler end or a taken slot, in points: a label moved
/// slowly fades slowly, and nothing changes while the view is still.
pub const LABEL_FADE_PX: f64 = 24.0;

/// A label's opacity at `clear` points from the nearest ruler end or taken slot: 1 from `fade_px` on, falling
/// linearly to 0 at 0; 1 when `fade_px` is 0.
pub fn label_alpha(clear: f64, fade_px: f64) -> f64 {
    if fade_px <= 0.0 { 1.0 } else { (clear / fade_px).clamp(0.0, 1.0) }
}
/// Room the loop mark takes in the cursor flag while a loop play loops (TL-212), in points.
pub const FLAG_LOOP: f64 = 12.0;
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
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Instrument,
            s => s,
        }
    }

    /// Every style, in switch order.
    pub const ALL: [Self; 3] = [Self::Instrument, Self::Vernier, Self::Compact];

    /// Its letter on the switch: A, B or C.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Instrument | Self::Unknown(_) => "A",
            Self::Vernier => "B",
            Self::Compact => "C",
        }
    }

    /// Points across a vertical ruler a label of `scale` may take; a wider one moves to a coarser level.
    pub fn label_room_v(self, scale: Scale) -> f64 {
        match (self, scale) {
            (Self::Instrument | Self::Unknown(_), Scale::Wall) => 58.0,
            (Self::Instrument | Self::Unknown(_), Scale::Offset) => 64.0,
            (Self::Vernier, Scale::Wall) | (Self::Compact, _) => 54.0,
            (Self::Vernier, Scale::Offset) => 56.0,
        }
    }

    /// Room across a vertical ruler the cursor flag may take.
    pub fn flag_room_v(self) -> f64 {
        match self {
            Self::Compact => 70.0,
            _ => 104.0,
        }
    }
}

/// Which of the ruler's two scales a tick or label belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scale {
    /// Wall time, from the clock's origin.
    Wall,
    /// Offsets from the reference: the cursor (where play began while playing), else the window start.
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
    /// Where play began: the cursor's place while the transport plays and the playhead crosses the page.
    PlayStart,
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
    /// A loop play loops (TL-212): the flag holds the loop mark, [FLAG_LOOP] points, before its text.
    pub looping: bool,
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
    /// The whole idle stretch: a click on the band opens it (TL-50).
    pub span: TickSpan,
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
    /// A loop play loops it (TL-212): its edges drawn solid, a bar along the ruler between them.
    pub looping: bool,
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
    /// The first wall label in full, its prefix and its text, exact where the decimal terminates; with no wall label,
    /// the tick the window starts in: what the head's prefix stands for, for its tooltip ("18 Nov 2026 12:03:14.452").
    pub prefix_full: String,
    /// The unit of the wall labels' last digits, "ns", where they are fractions of a second past a prefix that holds the
    /// decimal point: [Self::prefix_full] then has as many decimals as the labels.
    pub wall_unit: Option<&'static str>,
    /// The part of the offsets that every offset label leaves out, shown once in the head, "+8.750 s"; empty near what
    /// they count from.
    pub offset_shared: String,
    /// The rung the wall labels step by; none where no level fits. It follows from the scale and the room alone.
    pub wall_level: Option<Rung>,
    /// The spine's data and selection stretches (instrument style).
    pub spine: Vec<SpineRun>,
    /// Landmarks: the selection's extent and edges, markers (instrument style; the extent alone in the vernier).
    pub landmarks: Vec<Landmark>,
    /// The cursor's flag, when the cursor is on the axis.
    pub cursor: Option<CursorFlag>,
    /// The pointer's time, once [RulerLayout::point_at] put it there.
    pub pointer: Option<PointerTag>,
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
    /// [TimeAxis::pan_anchor]: the painter rounds ticks relative to it, so a pan moves the combs as one.
    pub pan_anchor: f64,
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
    /// While the transport plays and the playhead crosses the page, where play began
    /// ([ViewState::played_from](crate::ViewState::played_from)): offsets that would count from the moving cursor
    /// count from it.
    pub played_from: Option<Tick>,
    /// A loop play loops the selection (TL-212, [ViewState::loop_span](crate::ViewState::loop_span)): the selection and
    /// the cursor's flag show it.
    pub looping: bool,
    /// How dates read (S29).
    pub date: DateStyle,
    /// The UTC of the clock's tick 0, as nanoseconds since the Unix epoch (TL-262): with it, wall labels, the cursor
    /// flag and the prefix read as a calendar on any clock, shifted by it; offsets are unchanged. Rounded down to a
    /// unit of the clock's [Grid]; exact on clocks with a whole number of nanoseconds per unit.
    pub wall_zero: Option<Tick>,
    /// What the selection's extent and rate kept while an end was dragged
    /// ([ViewState::held_extent](crate::ViewState::held_extent)); the default for a selection that stands still.
    pub extent: HeldExtent,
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
    pub fn new(orientation: Orientation, width: &'a dyn Fn(&str, bool) -> f64) -> Self {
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
            Orientation::Horizontal => (self.width)(text, bold) + self.px(LABEL_GAP_HORIZONTAL),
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
        self.base_along + g.between(t, self.base).get() * self.px_per_s
    }
}

/// The axis' pieces as runs of its clock's instants, up to [RULER_LEN_PX_MAX], and the folds still partly open as
/// runs on their own scale that fade as they close.
fn runs(axis: &TimeAxis) -> Vec<Run> {
    let max = axis.len_px().min(RULER_LEN_PX_MAX);
    let pieces = axis.pieces().iter().map(|p| (*p, 1.0));
    let open = axis.folds().iter().filter(|f| f.closed < 1.0).map(|f| {
        let p = Piece { t0: f.t0, t1: f.t1, along0: f.along0, along1: f.along1 };
        (p, 1.0 - f.closed)
    });
    let mut all: Vec<(Piece, f64)> = pieces.chain(open).filter(|(p, _)| p.along0 < max && p.t1.get() > p.t0.get()).collect();
    all.sort_by(|x, y| x.0.along0.total_cmp(&y.0.along0));
    all.into_iter()
        .map(|(p, fade)| {
            let t1 = if p.along1 > max { p.offset_at(max) } else { p.t1 };
            let lo = axis.instant_ceil(p.t0);
            Run {
                lo,
                hi: axis.instant_floor(t1),
                base: lo,
                base_along: p.along(axis.offset_of_instant(lo)),
                px_per_s: (p.along1 - p.along0) / (p.t1 - p.t0).get(),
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
    /// The longest label of a rung, for a scale that is not the wall's and knows it.
    pub longest: Option<&'a dyn Fn(Rung) -> Option<String>>,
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
    /// Instants before the clock's zero read with a sign, as on a clock without a calendar.
    pub signed: bool,
    /// The wall instant of the clock's tick 0: the scale's instants are the clock's shifted by it.
    pub zero: Instant,
}

impl WallSpec<'_> {
    /// `label`, ISO past the ISO `prefix`, as the scale writes it.
    fn style(&self, prefix: &str, label: &str) -> String {
        if self.dmy { dmy_label(prefix, label) } else { label.to_owned() }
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

/// `span` to six significant digits: as a window follows an edge, rounding to the clock's ticks moves its length by a
/// tick from one frame to the next, and a round length (20 spans of 3 s are a minute) must not cross a rung by it.
fn steady_span(span: FloatSecs) -> FloatSecs {
    let s = span.get();
    if !(s.is_finite() && s > 0.0) {
        return span;
    }
    #[expect(clippy::cast_possible_truncation, reason = "the decimal exponent of an f64")]
    let digits = 5 - s.log10().floor() as i32;
    // a power of ten of a positive exponent is exact up to 10^22, so round lengths come out as they are written
    FloatSecs::of(if digits >= 0 {
        let ten = 10f64.powi(digits);
        (s * ten).round() / ten
    } else {
        let ten = 10f64.powi(-digits);
        (s / ten).round() * ten
    })
}

/// Chooses the finest level whose labels fit and writes them: a wall label's sample is the window start past the
/// prefix it shares with the window end; an offset's is [Offsets::longest]. A wall scale also gets an edge label naming the
/// clock tick the window starts in, in full, for when no labelled tick is placed: below the finest level, where no
/// level's labels fit across a vertical ruler, or where none of them finds room.
pub(crate) fn label_level(runs: &[Run], st: &Steps, spec: &LabelSpec, fit: &LabelFit) -> Option<Labelled> {
    let (first, last) = (runs.first()?.lo, runs.last()?.hi);
    let g = st.grid;
    // the wall sample: windows of this span across the boundary of each rung whose period holds at most
    // CROSSING_SPANS_MAX spans, near both ends of the clock's ticks, where counts that grow (hours since a free
    // origin, years) are widest; the longest label of their steps past the prefix they share. What the fit measures
    // depends on the scale, the room and the clock, never on where the window sits (TL-64)
    let span = steady_span(g.between(last, first));
    let zero = Instant { sec: 0, sub: 0 };
    let half = g.offset(zero, span / 2.0, false);
    let whole = g.offset(zero, span, false);
    let beyond = st.ladder.iter().find(|r| r.nominal().get() > span.get() * CROSSING_SPANS_MAX);
    let wall_zero = spec.wall.map_or(zero, |w| w.zero);
    let (clock_lo, clock_hi) = (g.add(g.tick(Tick(i64::MIN)), wall_zero), g.add(g.tick(Tick(i64::MAX)), wall_zero));
    #[expect(clippy::cast_precision_loss, reason = "a small count of steps")]
    let steps = CROSSING_STEPS_MAX as f64 + 2.0;
    let windows: Vec<(Instant, Instant)> = st
        .ladder
        .iter()
        .filter(|r| r.nominal().get() > span.get() && r.nominal().get() <= span.get() * CROSSING_SPANS_MAX)
        .flat_map(|r| {
            let back = g.offset(zero, r.nominal() * steps + span, false);
            [g.add(clock_lo, back), g.sub(clock_hi, back)].map(|a| (*r, a))
        })
        .map(|(r, a)| {
            // a boundary of this rung that is none of the first rung past the range: a longer one is crossed in
            // so few places that sampling it would hang on where it is
            let mut b = r.floor(a, st.origin, g);
            for _ in 0..CROSSING_STEPS_MAX {
                if beyond.is_none_or(|x| x.floor(b, st.origin, g) != b) {
                    break;
                }
                b = r.next(b, g);
            }
            let from = g.sub(b, half);
            (from, g.add(from, whole))
        })
        .collect();
    let sample = |l: &Level| -> Option<String> {
        if let Some(w) = spec.wall {
            let mut longest: Option<String> = None;
            for (from, to) in windows.iter().copied().chain(
                [(clock_lo, g.add(clock_lo, whole)), (g.sub(clock_hi, whole), clock_hi)]
                    .into_iter()
                    .filter(|_| windows.is_empty()),
            ) {
                let s0 = st.first(l.rung, from);
                let s1 = l.rung.floor(to, st.origin, g).max(s0);
                let ends = [(spec.text)(s0, l.rung)?, (spec.text)(s1, l.rung)?];
                let (p, cut) = split_prefix(&ends);
                for e in &ends {
                    let s = w.style(&p, &e.chars().skip(cut).collect::<String>());
                    if longest.as_ref().is_none_or(|x| (fit.width)(x, false) < (fit.width)(&s, false)) {
                        longest = Some(s);
                    }
                }
            }
            longest
        } else if let Some(longest) = spec.longest {
            longest(l.rung)
        } else {
            // the longest of nine steps from the origin and the level's first and last steps in view: a device's
            // seconds since boot write longer than the steps near zero
            let mut t = st.origin;
            for _ in 0..9 {
                t = l.rung.next(t, g);
            }
            let ends = [t, st.first(l.rung, first), l.rung.floor(last, st.origin, g)];
            ends.iter().filter_map(|t| (spec.text)(*t, l.rung)).max_by_key(|s| s.chars().count())
        }
    };
    // a window across zero, where the sign changes: its two sides share no prefix, so its labels read whole. Left
    // out, a level fit only for the shorter labels elsewhere overlapped there and lost every other label, in a phase
    // that flipped as the window slid (TL-234). Only such a window weighs, and on the spacing alone: a window away
    // from zero keeps its finer level, a vertical ruler too narrow for them its labels elsewhere
    let across_zero = spec
        .wall
        .filter(|w| w.signed)
        .map(|_| (first, last))
        .filter(|(from, to)| *from < zero && zero < *to);
    let zero_fits = |l: &Level| {
        across_zero.is_none_or(|(from, to)| {
            let ends = [st.first(l.rung, from), l.rung.floor(to, st.origin, g)];
            ends.iter()
                .filter_map(|t| (spec.text)(*t, l.rung))
                .all(|s| l.spacing_px >= fit.need(&s, false, spec.lines))
        })
    };
    let fits = |l: &Level| {
        sample(l).is_some_and(|s| l.spacing_px >= fit.need(&s, false, spec.lines) && fit.fits_across(&s, false, spec.room_v))
            && zero_fits(l)
    };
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
    let start = wall.start.clamp(clock_lo, clock_hi);
    let edge_at = g.tick_at(g.sub(start, wall.zero)).map(|k| g.add(g.tick(k), wall.zero));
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
    start: Moment,
    end: Moment,
    /// Its length in `per_s` parts of a second, `None` past `i128`.
    units: Option<i128>,
    per_s: i128,
    held: HeldExtent,
}

/// The cursor's flag at `(t, x)`, its place taken from the wall slots and, vertical, from the offset slots: the
/// landmarks' column it reaches into.
fn take_flag((t, x): (Instant, f64), fc: &FlagCtx, prefix: &str, (wall_slots, off_slots): (&mut Slots, &mut Slots)) -> CursorFlag {
    let flag = cursor_flag(x, t, fc, prefix);
    wall_slots.take(flag.1, flag.2);
    if fc.fit.orientation == Orientation::Vertical {
        off_slots.take(flag.1, flag.2);
    }
    flag.0
}

/// Vertical compact, two lines per label: under each wall time of `placed`, that tick's offset from the reference,
/// as opaque as the wall label. Where any found room, the part they leave out is the head's.
fn compact_offsets(placed: impl Iterator<Item = (Instant, f64)>, offsets: &Offsets, fit: &LabelFit, out: &mut RulerLayout) {
    let before = out.labels.len();
    let walls: Vec<f64> = out.labels.iter().map(|l| l.alpha).collect();
    for ((t, along), alpha) in placed.zip(walls) {
        let Some(text) = offsets.past(t, out.wall_level) else { continue };
        if fit.fits_across(&text, false, fit.px(out.style.label_room_v(Scale::Offset))) {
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
    if out.labels.len() > before {
        out.offset_shared = out.wall_level.map(|r| offsets.shared_text(r)).unwrap_or_default();
    }
}

/// The exact places of what a [RulerInput] gives in whole ticks (TL-396).
///
/// They say where the cursor's flag, the selection and the reference are drawn; the ruler's texts and the combs that count
/// from them go by the whole ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RulerMoments {
    /// The cursor.
    pub cursor: Option<Moment>,
    /// The selected range.
    pub selection: Option<MomentSpan>,
    /// Where play began, while offsets count from it.
    pub played_from: Option<Moment>,
}

impl RulerMoments {
    /// The whole ticks of `input`.
    fn of(input: &RulerInput) -> Self {
        Self {
            cursor: input.cursor.map(Moment::at),
            selection: input.selection.map(MomentSpan::from),
            played_from: input.played_from.map(Moment::at),
        }
    }
}

/// The ruler over `axis`, its labels fitted by `fit`.
pub fn layout(axis: &TimeAxis, input: &RulerInput, fit: &LabelFit) -> RulerLayout {
    layout_at(axis, (input, &RulerMoments::of(input)), fit)
}

/// As [layout], its marks at the exact places `at`, one for each of `input`'s it holds.
pub fn layout_at(axis: &TimeAxis, (input, at): (&RulerInput, &RulerMoments), fit: &LabelFit) -> RulerLayout {
    let clock = input.clock;
    let g = axis.grid();
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    let utc = input.wall_zero.map(|ns| utc_instant(g, ns));
    let calendar = utc.is_some() || clock.origin() == ClockOrigin::UnixEpoch;
    // the wall scale's instants: the clock's shifted by the UTC of its tick 0
    let zero = utc.unwrap_or(Instant { sec: 0, sub: 0 });
    let to_wall = move |t: Instant| g.add(t, zero);
    let vertical = fit.orientation == Orientation::Vertical;
    let style = input.style.known();
    let runs = runs(axis);
    let wall_runs: Vec<Run> = runs
        .iter()
        .map(|r| Run {
            lo: to_wall(r.lo),
            hi: to_wall(r.hi),
            base: to_wall(r.base),
            ..*r
        })
        .collect();
    let (wall_ladder, off_ladder) = (ladder(g, calendar), ladder(g, false));
    let (wall_lv, off_lv) = (levels(&wall_ladder, axis.s_per_px()), levels(&off_ladder, axis.s_per_px()));

    let Anchors { cursor, reference, ref_at, ref_exact, reference_along, sel } = anchors(axis, (input, at));
    let offsets = Offsets::new(g, ref_at, &runs, input.style);

    let dmy = calendar && input.date == DateStyle::DayMonthYear;
    let full = move |t: Instant| {
        let text = fmt_wall_exact(t, g, calendar);
        if dmy { dmy_label("", &text) } else { text }
    };
    let mut out = RulerLayout {
        style,
        scale: fit.scale,
        orientation: fit.orientation,
        ticks: Vec::new(),
        labels: Vec::new(),
        prefix: String::new(),
        prefix_full: full(to_wall(axis.instant_floor(axis.start()))),
        wall_unit: None,
        offset_shared: String::new(),
        wall_level: None,
        spine: Vec::new(),
        landmarks: Vec::new(),
        cursor: None,
        pointer: None,
        selection: sel.map(|s| SelectionMark { along0: s.along0, along1: s.along1, looping: input.looping }),
        folds: Vec::new(),
        skips: Vec::new(),
        reference,
        reference_along,
        pan_anchor: axis.pan_anchor(),
    };

    let mut wall_slots = Slots::default();
    let mut off_slots = Slots::default();
    fold_marks((axis, clock), &mut wall_slots, &mut off_slots, &mut out.folds);

    // the wall scale: labels first, so the cursor flag knows the prefix
    let wall_text = move |t: Instant, r: Rung| Some(fmt_wall(t, g, WallShape::of(r, calendar), calendar));
    let compact_v = style == RulerStyle::Compact && vertical;
    let wall_lines = if compact_v { 2 } else { 1 };
    let wall_exact = move |t: Instant| fmt_wall_exact(t, g, calendar);
    let wall_spec = LabelSpec {
        text: &wall_text,
        wall: Some(WallSpec {
            exact: &wall_exact,
            start: to_wall(axis.instant_floor(axis.start())),
            dmy,
            signed: !calendar,
            zero,
        }),
        longest: None,
        lines: wall_lines,
        room_v: fit.px(style.label_room_v(Scale::Wall)),
    };
    let wall_steps = Steps {
        grid: g,
        ladder: &wall_ladder,
        levels: &wall_lv,
        origin: Instant { sec: 0, sub: 0 },
    };
    let wall = label_level(&wall_runs, &wall_steps, &wall_spec, fit);
    if let Some(w) = &wall {
        out.prefix = w.prefix.clone();
        out.wall_level = w.level;
    }

    let between = at.cursor.filter(|m| m.tick().is_none());
    let exact = between.map(|m| fmt_wall_moment(m, g, calendar, (zero, Some(axis.s_per_px()))));
    let fc = FlagCtx { g, calendar, dmy, style, fit, len, looping: input.looping, exact };
    let flag_at = cursor.and_then(|(t, s)| Some((to_wall(t), axis.along_at(s).filter(|x| *x <= len)?)));
    out.cursor = flag_at.map(|at| take_flag(at, &fc, &out.prefix, (&mut wall_slots, &mut off_slots)));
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
        comb(&wall_runs, &Steps { levels: &drawn, ..wall_steps }, k, Scale::Wall, &mut out.ticks);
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
        // below the clock's tick the labels stand close and are read in finer units than the edge label's tick
        && let Some(e) = wall.as_ref().and_then(|w| w.edge.as_ref()).filter(|_| placed.is_empty() || g.digits() == g.tick_digits())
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
    if let Some((t, _)) = placed.iter().min_by(|a, b| a.1.total_cmp(&b.1)) {
        out.prefix_full = full(*t);
    }
    name_fraction(&mut out, dmy);
    if let Some(o) = offsets {
        if compact_v {
            compact_offsets(placed.into_iter().map(|(t, along)| (g.sub(t, zero), along)), &o, fit, &mut out);
        }
        offset_side(axis, input, (sel, ref_exact), &o, &runs, &off_steps, fit, &mut off_slots, &mut out);
    }

    if axis.mode() == IdleMode::TrueTime {
        skip_pills(axis, clock, input.idle, fit, &mut out.skips);
    }
    if dmy {
        out.prefix = dmy_prefix(&out.prefix);
    }
    fade_landmarks(fit, len, &mut out.landmarks);
    out
}

/// Names in `out`'s head the unit of its wall labels' last digits, and writes the head's time to those digits, where the
/// labels hold no decimal point.
fn name_fraction(out: &mut RulerLayout, dmy: bool) {
    if let Some((unit, whole)) = fraction_unit(out, dmy) {
        (out.wall_unit, out.prefix_full) = (Some(unit), whole);
    }
}

/// The unit of the last digits of `out`'s wall labels where they hold no decimal point, and the first label in full to
/// those digits; None where a label reads as a time by itself.
fn fraction_unit(out: &RulerLayout, dmy: bool) -> Option<(&'static str, String)> {
    let first = out.labels.iter().filter(|l| l.scale == Scale::Wall).min_by(|a, b| a.along.total_cmp(&b.along))?;
    let (_, decimals) = out.prefix.rsplit_once('.')?;
    let digits = decimals.chars().chain(first.text.chars()).filter(char::is_ascii_digit).count();
    let unit = ["s", "ms", "µs", "ns", "ps", "fs", "as"].get(digits.div_ceil(3))?;
    let prefix = if dmy { dmy_prefix(&out.prefix) } else { out.prefix.clone() };
    Some((unit, format!("{prefix}{}", first.text)))
}

/// The UTC `ns` nanoseconds after the Unix epoch as an instant of `g`, rounded down to its unit.
fn utc_instant(g: &Grid, ns: Tick) -> Instant {
    const NS_PER_S: i128 = 1_000_000_000;
    let ns = i128::from(ns.0);
    let rest = ns.rem_euclid(NS_PER_S);
    // a grid of 9 digits or more holds every nanosecond; one of fewer has `U` below a u64 times 10^6, so
    // `rest · U` stays far inside i128
    let sub = if g.per_s() % NS_PER_S == 0 {
        rest * (g.per_s() / NS_PER_S)
    } else {
        rest * g.per_s() / NS_PER_S
    };
    Instant { sec: ns.div_euclid(NS_PER_S), sub }
}

/// The offsets' side of the ruler: the spine and landmarks its style draws, then the offset labels clear of them.
#[expect(clippy::too_many_arguments, reason = "the parts of one scale")]
fn offset_side(
    axis: &TimeAxis,
    input: &RulerInput,
    (sel, ref_exact): (Option<Sel>, Option<Instant>),
    offsets: &Offsets,
    runs: &[Run],
    off_steps: &Steps,
    fit: &LabelFit,
    off_slots: &mut Slots,
    out: &mut RulerLayout,
) {
    let style = out.style;
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    let compact_v = style == RulerStyle::Compact && fit.orientation == Orientation::Vertical;
    let off_room_v = fit.px(style.label_room_v(Scale::Offset));
    let lm = Lm { fit, len, room_v: off_room_v };
    // the level first: the landmarks count from the part its labels share
    let labelled = if compact_v {
        None
    } else {
        let text = |t: Instant, r: Rung| offsets.label(t, r);
        let longest = |r: Rung| offsets.longest(r);
        let spec = LabelSpec {
            text: &text,
            wall: None,
            longest: Some(&longest),
            lines: 1,
            room_v: off_room_v,
        };
        label_level(runs, off_steps, &spec, fit)
    };
    let level = labelled.as_ref().and_then(|o| o.level);
    if let Some(r) = level {
        out.offset_shared = offsets.shared_text(r);
    }
    let off = |t: Moment| offsets.past_at(ref_exact, t, level, axis.s_per_px());
    match style {
        RulerStyle::Instrument | RulerStyle::Unknown(_) => {
            spine(axis, input.clock, input.data, sel, &mut out.spine);
            if let Some(s) = sel {
                selection_landmarks(&lm, s, &off, off_slots, &mut out.landmarks);
            }
        }
        RulerStyle::Vernier => {
            if let Some(s) = sel {
                span_landmark(&lm, s, 8.0, off_slots, &mut out.landmarks);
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
        marker_landmarks(&lm, axis, input, &off, off_slots, &mut out.landmarks);
    }
    if let Some(o) = &labelled {
        let hard = off_slots.len();
        let mut room = Room {
            len,
            room_v: off_room_v,
            lines: 1,
            slots: off_slots,
            hard,
            fade_px: fit.fade_px,
        };
        place(o, Scale::Offset, fit, &mut room, &mut out.labels);
    }
}

/// The folds' bands, each taking its room from both scales' labels.
fn fold_marks((axis, clock): (&TimeAxis, &Clock), wall_slots: &mut Slots, off_slots: &mut Slots, out: &mut Vec<FoldMark>) {
    for f in axis.folds() {
        out.push(FoldMark {
            along0: f.along0,
            along1: f.along1,
            text: span_text(clock, f.span),
            alpha: f.closed,
            span: f.span,
        });
        wall_slots.take(f.along0 - 1.0, f.along1 + 1.0);
        off_slots.take(f.along0 - 1.0, f.along1 + 1.0);
    }
}

/// Each landmark as opaque as its distance from the ruler's ends allows ([label_alpha]).
fn fade_landmarks(fit: &LabelFit, len: f64, landmarks: &mut [Landmark]) {
    for l in landmarks {
        let h = fit.size(&l.text, false) / 2.0;
        l.alpha = label_alpha((l.along - h - 1.0).min(len - 1.0 - l.along - h), fit.fade_px);
    }
}

/// Where the cursor, the offsets' reference and the selection sit on the axis.
struct Anchors {
    /// The cursor's instant and its time from the axis' anchor.
    cursor: Option<(Instant, FloatSecs)>,
    reference: Reference,
    /// The instant offsets count from.
    ref_at: Instant,
    /// The reference on [Grid::refined], where it lies between two ticks.
    ref_exact: Option<Instant>,
    reference_along: Option<f64>,
    sel: Option<Sel>,
}

/// The cursor, the offsets' reference and the selection of `input` on `axis`, at the exact places `exact`.
fn anchors(axis: &TimeAxis, (input, exact): (&RulerInput, &RulerMoments)) -> Anchors {
    let (clock, g) = (input.clock, axis.grid());
    let place = |t: Option<Tick>, m: Option<Moment>| Some((g.tick(t?), axis.offset_of_moment(clock, m?)?));
    let cursor = place(input.cursor, exact.cursor);
    let at = |t: Tick| axis.offset_of(clock, t).map(|s| (g.tick(t), s));
    let pinned = match input.reference {
        OffsetReference::Pinned(t) => at(t),
        _ => None,
    };
    let played = place(input.played_from, exact.played_from);
    let (reference, ref_at, reference_along) = match (input.reference, cursor, pinned) {
        (OffsetReference::Pinned(_), _, Some((t, s))) => (Reference::Pinned, t, axis.along_at(s)),
        (OffsetReference::CursorElseStart, _, _) if let Some((t, s)) = played => (Reference::PlayStart, t, axis.along_at(s)),
        (OffsetReference::CursorElseStart, Some((t, s)), _) => (Reference::Cursor, t, axis.along_at(s)),
        _ => (Reference::WindowStart, axis.instant_ceil(axis.start()), Some(0.0)),
    };
    let sel = input.selection.and_then(|s| {
        let at = exact.selection?;
        let (a, b) = (axis.offset_of_moment(clock, at.start())?, axis.offset_of_moment(clock, at.end())?);
        let (along0, along1) = (axis.along_clamped(a), axis.along_clamped(b));
        let (units, per_s) = if at.whole().is_some() {
            (g.units(g.sub(g.tick(s.end()), g.tick(s.start()))), g.per_s())
        } else {
            let e = at.length().ok().and_then(|d| Extent::of(g, d, Some(axis.s_per_px())));
            (e.map(|e| e.units), e.map_or(g.per_s(), |e| e.per_s))
        };
        (along1 > along0).then_some(Sel {
            along0,
            along1,
            start: at.start(),
            end: at.end(),
            units,
            per_s,
            held: input.extent,
        })
    });
    let from = match reference {
        Reference::Cursor => exact.cursor,
        Reference::PlayStart => exact.played_from,
        _ => None,
    };
    let ref_exact = from.filter(|m| m.tick().is_none()).and_then(|m| g.moment(m)).map(|p| p.at);
    Anchors { cursor, reference, ref_at, ref_exact, reference_along, sel }
}

/// The length of `span` on `clock`, "34.7 s".
fn span_text(clock: &Clock, span: TickSpan) -> String {
    duration_on(clock, i128::from(span.end().0) - i128::from(span.start().0)).to_string()
}

/// What the cursor flag is laid out with.
struct FlagCtx<'a> {
    g: &'a Grid,
    calendar: bool,
    dmy: bool,
    style: RulerStyle,
    fit: &'a LabelFit<'a>,
    len: f64,
    /// The flag holds the loop mark (TL-212).
    looping: bool,
    /// The cursor's wall time where it lies between two ticks.
    exact: Option<String>,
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
    let full = c.exact.clone().unwrap_or_else(|| fmt_wall_exact(t, c.g, c.calendar));
    let dmy = |p: &str, l: &str| if c.dmy { dmy_label(p, l) } else { l.to_owned() };
    if c.fit.orientation == Orientation::Vertical {
        let text = past_lead(&full, prefix).map_or_else(|| dmy("", &full), |rest| dmy(prefix, &rest));
        let room = c.fit.px(c.style.flag_room_v() - FLAG_PAD - c.loop_room());
        return wrap(&text, &|l| (c.fit.width)(l, true) <= room, true);
    }
    let date = format!("{} ", fmt_wall(t, c.g, WallShape::Day, c.calendar));
    if prefix.trim_start_matches(APPROX).starts_with(&date) && c.calendar {
        past_lead(&full, &date).unwrap_or(full)
    } else {
        dmy("", &full)
    }
}

/// The cursor's flag at `x`, instant `t`, and the span along it the wall labels keep clear of.
fn cursor_flag(x: f64, t: Instant, c: &FlagCtx, prefix: &str) -> (CursorFlag, f64, f64) {
    let text = flag_text(t, c, prefix);
    let looping = c.looping;
    if c.fit.orientation == Orientation::Vertical {
        let half = c.fit.px(FLAG_HALF_V).max(c.fit.size(&text, true) / 2.0 + c.fit.px(FLAG_PAD_V));
        return (CursorFlag { along: x, text, looping }, x - half, x + half);
    }
    let half = f64::midpoint(c.fit.size(&text, true), c.fit.px(FLAG_PAD) + c.fit.px(c.loop_room()));
    let m = x.clamp(half, (c.len - half).max(half));
    (CursorFlag { along: x, text, looping }, m - half, m + half)
}

impl FlagCtx<'_> {
    /// The design points the loop mark takes in the flag: [FLAG_LOOP] while looping, else none.
    fn loop_room(&self) -> f64 {
        if self.looping { FLAG_LOOP } else { 0.0 }
    }
}

/// The stretches of `spans` that reach into the axis, found by bisection on ticks.
fn in_window<'s>(axis: &TimeAxis, clock: &Clock, spans: &'s Spans) -> &'s [TickSpan] {
    let anchor = axis.anchor();
    match (
        anchor.tick_at(clock, axis.start(), Rounding::Floor),
        anchor.tick_at(clock, axis.end(), Rounding::Ceil),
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
        fit.size("skip 0 s idle ›", true) + fit.px(LABEL_GAP_HORIZONTAL)
    };
    let spans = in_window(axis, clock, idle);
    let (mut i, mut x) = (0, 0.0);
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    while x <= len {
        let sample = axis.anchor().tick_at(clock, axis.offset_at(x), Rounding::Floor);
        x += least / 2.0;
        let Some(t) = sample else { continue };
        i = gallop(spans, i, |s| s.end() < t);
        let Some(s) = spans.get(i).filter(|s| s.start() <= t) else {
            continue;
        };
        if out.last().is_some_and(|p| p.span == *s) {
            continue;
        }
        let (Some(a), Some(b)) = (axis.offset_of(clock, s.start()), axis.offset_of(clock, s.end())) else {
            continue;
        };
        let (xa, xb) = (axis.along_clamped(a), axis.along_clamped(b));
        if xb - xa < least {
            continue;
        }
        let d = span_text(clock, *s);
        let text = if vertical {
            format!("skip {d} ›")
        } else {
            format!("skip {d} idle ›")
        };
        let room = if vertical {
            least
        } else {
            fit.size(&text, true) + fit.px(LABEL_GAP_HORIZONTAL)
        };
        if xb - xa >= room {
            out.push(SkipPill { along0: xa, along1: xb, text, span: *s });
        }
    }
}
