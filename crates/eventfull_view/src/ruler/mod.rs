//! The time ruler's layout (frame 12, element E2): what a painter draws, in points along the [TimeAxis] and in
//! which scale, without egui.
//!
//! One ladder, tick life and label fit serve the three styles (S2, OQ13): [RulerStyle::Instrument] (the default:
//! wall-time labels, one comb, the spine, the offset comb and landmarks), [RulerStyle::Vernier] (a wall comb and an
//! offset comb facing across a hairline) and [RulerStyle::Compact] (wall labels over one comb of offsets). Offsets
//! count from the cursor, else from the window start (OQ14 (a)). The painter places each part across the ruler by
//! style and [Orientation]; the layout only answers along the axis, tick lengths and texts.

mod clock;
mod ladder;
mod text;

pub use clock::{ClockComb, DEVICE_TICK_SCALE, Jump, mapped_comb, own_comb};
pub use ladder::{APPEAR_PX, FAINT_PX, LADDER_NS, Level, MAJOR_LEN, SPACING_MAX_PX, TICK_LEN_MAX, levels, tick_len};
pub use text::{MINUS, SUFFIX_MIN_CHARS, THIN_SPACE, delta, fmt_dur, fmt_hz, fmt_off, fmt_seconds, fmt_wall, split_prefix};

use eventfull_time::{Clock, ClockOrigin, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::axis::{IdleMode, Orientation, TimeAxis, tick_ns};

/// Room a horizontal label needs beyond its width, in points.
pub const LABEL_GAP_H: f64 = 14.0;
/// The along extent of one line of a vertical label, in points.
pub const LINE_PX: f64 = 12.0;
/// Room a vertical label needs beyond its lines, in points.
pub const LABEL_GAP_V: f64 = 8.0;
/// The least gap between two placed labels or landmarks, in points.
pub const SLOT_GAP: f64 = 4.0;
/// Room around the cursor flag a vertical ruler's wall labels keep clear of, each way, in points.
pub const FLAG_HALF_V: f64 = 9.0;
/// Padding the cursor flag adds to its text width, in points.
pub const FLAG_PAD: f64 = 10.0;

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

/// What a view's offsets count from (S26, OQ14): the setting, kept in `ViewState`.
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
}

/// The cursor's flag on the ruler.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorFlag {
    /// Points along the axis of the cursor.
    pub along: f64,
    /// The wall time: to µs in full horizontally; past the prefix, to µs, ms or s as fits, vertically.
    pub text: String,
}

/// A folded idle stretch on the ruler.
#[derive(Debug, Clone, PartialEq)]
pub struct FoldMark {
    /// Points along the axis at the band's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// Its length, "34.7 s".
    pub text: String,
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
    /// The orientation the labels were fitted for.
    pub orientation: Orientation,
    /// Ticks of both combs.
    pub ticks: Vec<RulerTick>,
    /// Labels of both scales.
    pub labels: Vec<RulerLabel>,
    /// The wall-time prefix every wall label leaves out, shown once in the head ("12:03:14.").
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
    pub data: &'a [TickSpan],
    /// Idle stretches: in [IdleMode::TrueTime] each gets a skip pill.
    pub idle: &'a [TickSpan],
    /// What offsets count from (S26).
    pub reference: OffsetReference,
}

/// How labels fit: the painter's text width, and the orientation that decides their extent along the axis.
#[derive(Clone, Copy)]
pub struct LabelFit<'a> {
    /// Which way time runs.
    pub orientation: Orientation,
    /// The width of `text` in points, bold or not, in the ruler's tick font.
    pub width: &'a dyn Fn(&str, bool) -> f64,
}

impl LabelFit<'_> {
    /// The label's extent along the axis without its gap: its width, or its lines' height.
    pub fn size(&self, text: &str, bold: bool) -> f64 {
        match self.orientation {
            Orientation::Horizontal => text.split('\n').map(|l| (self.width)(l, bold)).fold(0.0, f64::max),
            Orientation::Vertical => (text.split('\n').count()) as f64 * LINE_PX,
        }
    }

    /// The spacing a label of `lines` lines needs along the axis: text width + 14 horizontally, 12 per line + 8
    /// vertically.
    pub fn need(&self, text: &str, bold: bool, lines: usize) -> f64 {
        match self.orientation {
            Orientation::Horizontal => (self.width)(text, bold) + LABEL_GAP_H,
            Orientation::Vertical => lines as f64 * LINE_PX + LABEL_GAP_V,
        }
    }

    fn fits_across(&self, text: &str, room: f64) -> bool {
        self.orientation == Orientation::Horizontal || (self.width)(text, false) <= room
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
}

/// A stretch of the axis on which nanoseconds of one clock map linearly to points.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    /// The first and last nanosecond on it.
    pub lo_ns: i128,
    pub hi_ns: i128,
    /// A nanosecond and its place, close to the run, so f64 keeps precision.
    pub base_ns: i128,
    pub base_along: f64,
    pub px_per_ns: f64,
}

impl Run {
    fn along(&self, ns: i128) -> f64 {
        self.base_along + (ns - self.base_ns) as f64 * self.px_per_ns
    }
}

/// The axis' pieces as runs of its clock's nanoseconds.
fn runs(axis: &TimeAxis) -> Vec<Run> {
    let px_per_ns = 1e-9 / axis.s_per_px();
    axis.pieces()
        .iter()
        .map(|p| {
            let lo_ns = axis.ns_ceil(p.t0_s);
            Run {
                lo_ns,
                hi_ns: axis.ns_floor(p.t1_s),
                base_ns: lo_ns,
                base_along: p.along(axis.seconds_of_ns(lo_ns)),
                px_per_ns,
            }
        })
        .collect()
}

/// The first multiple of `step` from `origin` at or after `a`.
fn first_at(a: i128, origin: i128, step: i128) -> i128 {
    let n = origin + (a - origin).div_euclid(step) * step;
    if n < a { n + step } else { n }
}

/// Ticks of a comb at multiples of the ladder's steps from `origin`, each as long as its coarsest level, scaled by
/// `k`.
pub(crate) fn comb(runs: &[Run], lv: &[Level], origin: i128, k: f64, scale: Scale, out: &mut Vec<RulerTick>) {
    let Some(fine) = lv.first() else { return };
    let step = i128::from(fine.step_ns);
    for r in runs {
        let mut n = first_at(r.lo_ns, origin, step);
        while n <= r.hi_ns {
            let rel = n - origin;
            let spacing = lv.iter().rev().find(|l| rel % i128::from(l.step_ns) == 0).map_or(fine.spacing_px, |l| l.spacing_px);
            let len = tick_len(spacing);
            out.push(RulerTick { along: r.along(n), len: len * k, major: len >= MAJOR_LEN, scale });
            n += step;
        }
    }
}

/// How one scale's labels read.
pub(crate) struct LabelSpec<'a> {
    /// Zero of the scale, in nanoseconds of the runs' clock.
    pub origin: i128,
    /// The label of nanosecond `n` at a level of `step` nanoseconds, whole.
    pub text: &'a dyn Fn(i128, i64) -> String,
    /// Leave out the prefix all labels share.
    pub prefix: bool,
    /// Lines of a label, for the vertical fit.
    pub lines: usize,
    /// Room across a vertical ruler.
    pub room_v: f64,
}

/// Labels of the chosen level, before placement: (nanosecond, along, text, bold).
pub(crate) struct Labelled {
    pub ticks: Vec<(i128, f64, String, bool)>,
    pub prefix: String,
}

/// Chooses the finest level whose labels fit and writes them: a wall label's sample is the window start past the
/// prefix it shares with the window end; an offset's is nine steps.
pub(crate) fn label_level(runs: &[Run], lv: &[Level], spec: &LabelSpec, fit: &LabelFit) -> Option<Labelled> {
    let (first, last) = (runs.first()?.lo_ns, runs.last()?.hi_ns);
    let sample = |l: &Level| -> String {
        let a = (spec.text)(first, l.step_ns);
        if spec.prefix {
            let (_, cut) = split_prefix(&[a.clone(), (spec.text)(last, l.step_ns)]);
            a.chars().skip(cut).collect()
        } else {
            (spec.text)(spec.origin + 9 * i128::from(l.step_ns), l.step_ns)
        }
    };
    let level = *lv.iter().find(|l| {
        let s = sample(l);
        l.spacing_px >= fit.need(&s, false, spec.lines) && fit.fits_across(&s, spec.room_v)
    })?;
    let step = i128::from(level.step_ns);
    let bold = level.bold_step_ns().map(i128::from);
    let mut ticks = Vec::new();
    for r in runs {
        let mut n = first_at(r.lo_ns, spec.origin, step);
        while n <= r.hi_ns {
            let is_bold = bold.is_some_and(|b| (n - spec.origin) % b == 0);
            ticks.push((n, r.along(n), (spec.text)(n, level.step_ns), is_bold));
            n += step;
        }
    }
    let mut prefix = String::new();
    if spec.prefix {
        let full: Vec<String> = ticks.iter().map(|t| t.2.clone()).collect();
        let (p, cut) = split_prefix(&full);
        prefix = p;
        for t in &mut ticks {
            t.2 = t.2.chars().skip(cut).collect();
        }
    }
    Some(Labelled { ticks, prefix })
}

/// Places labels where they fit inside `0..len` and clear of `slots`, taking their room; returns the nanoseconds of
/// those placed.
pub(crate) fn place(
    labelled: &Labelled,
    scale: Scale,
    len: f64,
    fit: &LabelFit,
    slots: &mut Slots,
    lines: usize,
    out: &mut Vec<RulerLabel>,
) -> Vec<i128> {
    let mut placed = Vec::new();
    for (n, along, text, bold) in &labelled.ticks {
        let half = match fit.orientation {
            Orientation::Horizontal => fit.size(text, *bold) / 2.0,
            Orientation::Vertical => lines as f64 * LINE_PX / 2.0,
        };
        let (a, b) = (along - half, along + half);
        if a < 1.0 || b > len - 1.0 || !slots.free(a, b) {
            continue;
        }
        slots.take(a, b);
        out.push(RulerLabel { along: *along, text: text.clone(), bold: *bold, scale });
        placed.push(*n);
    }
    placed
}

/// The ruler over `axis`, its labels fitted by `fit`.
pub fn layout(axis: &TimeAxis, input: &RulerInput, fit: &LabelFit) -> RulerLayout {
    let clock = input.clock;
    let len = axis.len_px();
    let lv = levels(axis.s_per_px());
    let runs = runs(axis);
    let day = clock.origin() == ClockOrigin::UnixEpoch;
    let vertical = fit.orientation == Orientation::Vertical;
    let style = input.style.known();

    let cursor = input.cursor.and_then(|t| Some((t, axis.seconds_of(clock, t)?, tick_ns(clock, t)?.0)));
    let pinned = match input.reference {
        OffsetReference::Pinned(t) => axis.seconds_of(clock, t).zip(tick_ns(clock, t)),
        _ => None,
    };
    let (reference, ref_ns, reference_along) = match (input.reference, cursor, pinned) {
        (OffsetReference::Pinned(_), _, Some((s, (n, _)))) => (Reference::Pinned, n, axis.along_at(s)),
        (OffsetReference::CursorElseStart, Some((_, s, n)), _) => (Reference::Cursor, n, axis.along_at(s)),
        _ => (Reference::WindowStart, axis.ns_ceil(axis.start_s()), Some(0.0)),
    };
    let sel = input.selection.and_then(|s| {
        let (a, b) = (axis.seconds_of(clock, s.start())?, axis.seconds_of(clock, s.end())?);
        let (xa, xb) = (axis.along_clamped(a), axis.along_clamped(b));
        let (na, nb) = (tick_ns(clock, s.start())?.0, tick_ns(clock, s.end())?.0);
        (xb > xa).then_some((xa, xb, na, nb, b - a))
    });

    let mut out = RulerLayout {
        style,
        orientation: fit.orientation,
        ticks: Vec::new(),
        labels: Vec::new(),
        prefix: String::new(),
        spine: Vec::new(),
        landmarks: Vec::new(),
        cursor: None,
        selection: sel.map(|(along0, along1, ..)| SelectionMark { along0, along1 }),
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
            text: fmt_dur(f.t1_s - f.t0_s),
        });
        wall_slots.take(f.along0 - 1.0, f.along1 + 1.0);
        off_slots.take(f.along0 - 1.0, f.along1 + 1.0);
    }

    // the wall scale: labels first, so the cursor flag knows the prefix
    let wall_text = move |n: i128, step: i64| fmt_wall(n, step, day);
    let compact_v = style == RulerStyle::Compact && vertical;
    let wall_lines = if compact_v { 2 } else { 1 };
    let wall_spec = LabelSpec {
        origin: 0,
        text: &wall_text,
        prefix: true,
        lines: wall_lines,
        room_v: style.label_room_v(Scale::Wall),
    };
    let wall = label_level(&runs, &lv, &wall_spec, fit);
    if let Some(w) = &wall {
        out.prefix = w.prefix.clone();
    }

    if let Some((_, s, n)) = cursor
        && let Some(x) = axis.along_at(s)
    {
        out.cursor = Some(cursor_flag(x, n, len, day, style, &out.prefix, fit, &mut wall_slots));
    }
    if vertical && let Some((xa, xb, ..)) = sel {
        wall_slots.take(xa - 3.0, xa + 3.0);
        wall_slots.take(xb - 3.0, xb + 3.0);
    }

    let (wall_k, off_k) = match style {
        RulerStyle::Instrument | RulerStyle::Unknown(_) => (Some(1.0), 0.4),
        RulerStyle::Vernier => (Some(0.9), 0.9),
        RulerStyle::Compact => (None, 0.75),
    };
    if let Some(k) = wall_k {
        comb(&runs, &lv, 0, k, Scale::Wall, &mut out.ticks);
    }
    comb(&runs, &lv, ref_ns, off_k, Scale::Offset, &mut out.ticks);

    let placed = wall
        .as_ref()
        .map(|w| place(w, Scale::Wall, len, fit, &mut wall_slots, wall_lines, &mut out.labels))
        .unwrap_or_default();
    if compact_v {
        // two lines per label: under each wall time, that tick's offset from the reference
        let alongs: Vec<f64> = out.labels.iter().map(|l| l.along).collect();
        for (along, n) in alongs.into_iter().zip(placed) {
            out.labels.push(RulerLabel {
                along,
                text: fmt_off(n - ref_ns),
                bold: false,
                scale: Scale::Offset,
            });
        }
    }

    match style {
        RulerStyle::Instrument | RulerStyle::Unknown(_) => {
            spine(axis, clock, input.data, sel.map(|s| (s.0, s.1)), &mut out.spine);
            landmarks(axis, input, fit, ref_ns, sel, &mut off_slots, &mut out.landmarks);
        }
        RulerStyle::Vernier => {
            if let Some((xa, xb, _, _, d)) = sel {
                span_landmark(xa, xb, d, fit, 8.0, &mut off_slots, &mut out.landmarks);
            }
        }
        RulerStyle::Compact => {}
    }
    if !compact_v {
        let off_text = move |n: i128, _step: i64| fmt_off(n - ref_ns);
        let off_spec = LabelSpec {
            origin: ref_ns,
            text: &off_text,
            prefix: false,
            lines: 1,
            room_v: style.label_room_v(Scale::Offset),
        };
        if let Some(o) = label_level(&runs, &lv, &off_spec, fit) {
            place(&o, Scale::Offset, len, fit, &mut off_slots, 1, &mut out.labels);
        }
    }

    if axis.mode() == IdleMode::TrueTime {
        skip_pills(axis, clock, input.idle, fit, &mut out.skips);
    }
    out
}

/// The cursor's flag at `x`, nanosecond `n`: the wall time to µs in full horizontally; vertically past the prefix,
/// to µs, ms or s as fits the room. The wall labels keep clear of it.
#[expect(clippy::too_many_arguments, reason = "the parts of one layout pass")]
fn cursor_flag(
    x: f64,
    n: i128,
    len: f64,
    day: bool,
    style: RulerStyle,
    prefix: &str,
    fit: &LabelFit,
    wall_slots: &mut Slots,
) -> CursorFlag {
    let text = if fit.orientation == Orientation::Vertical {
        let mut text = String::new();
        for step in [1_000, 1_000_000, 1_000_000_000] {
            let full = fmt_wall(n, step, day);
            text = full.strip_prefix(prefix).unwrap_or(&full).to_owned();
            if (fit.width)(&text, true) + FLAG_PAD <= style.flag_room_v() {
                break;
            }
        }
        wall_slots.take(x - FLAG_HALF_V, x + FLAG_HALF_V);
        text
    } else {
        let text = fmt_wall(n, 1_000, day);
        let half = ((fit.width)(&text, true) + FLAG_PAD) / 2.0;
        let c = x.clamp(half, (len - half).max(half));
        wall_slots.take(c - half, c + half);
        text
    };
    CursorFlag { along: x, text }
}

/// A skip pill over each idle stretch shown in true time, where its text fits.
fn skip_pills(axis: &TimeAxis, clock: &Clock, idle: &[TickSpan], fit: &LabelFit, out: &mut Vec<SkipPill>) {
    let vertical = fit.orientation == Orientation::Vertical;
    for s in idle {
        let (Some(a), Some(b)) = (axis.seconds_of(clock, s.start()), axis.seconds_of(clock, s.end())) else {
            continue;
        };
        let (xa, xb) = (axis.along_clamped(a), axis.along_clamped(b));
        let text = if vertical {
            format!("skip {} ›", fmt_dur(b - a))
        } else {
            format!("skip {} idle ›", fmt_dur(b - a))
        };
        let room = if vertical {
            2.0 * LINE_PX
        } else {
            fit.size(&text, true) + LABEL_GAP_H
        };
        if xb - xa >= room {
            out.push(SkipPill { along0: xa, along1: xb, text });
        }
    }
}

/// The spine's data stretches, at least a point long, and the selection over them.
fn spine(axis: &TimeAxis, clock: &Clock, data: &[TickSpan], sel: Option<(f64, f64)>, out: &mut Vec<SpineRun>) {
    for d in data {
        let (Some(a), Some(b)) = (axis.seconds_of(clock, d.start()), axis.seconds_of(clock, d.end())) else {
            continue;
        };
        for p in axis.pieces() {
            let (a, b) = (a.max(p.t0_s), b.min(p.t1_s));
            if b >= a {
                let (xa, xb) = (p.along(a), p.along(b));
                out.push(SpineRun { along0: xa, along1: xb.max(xa + 1.0), kind: SpineKind::Data });
            }
        }
    }
    if let Some((xa, xb)) = sel {
        out.push(SpineRun { along0: xa, along1: xb, kind: SpineKind::Selection });
    }
}

/// The selection's extent inside it, with its rate when that fits too (on a second line vertically), keeping
/// `pad` points spare; false when neither fits.
fn span_landmark(xa: f64, xb: f64, d: f64, fit: &LabelFit, pad: f64, taken: &mut Slots, out: &mut Vec<Landmark>) -> bool {
    let (short, rate) = delta(d);
    let vertical = fit.orientation == Orientation::Vertical;
    let long = rate.map(|r| {
        if vertical {
            format!("{short}\n{r}")
        } else {
            format!("{short} · {r}")
        }
    });
    for text in long.into_iter().chain([short]) {
        let w = fit.size(&text, true);
        if w + pad < xb - xa {
            let c = (xa + xb) / 2.0;
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: c, text, kind: LandmarkKind::Span });
            return true;
        }
    }
    false
}

/// Points a pushed-aside marker label may move from its tick, in steps of this many points each way.
const MARKER_STEP_PX: f64 = 6.0;
/// Steps a marker label may move each way.
const MARKER_STEPS: usize = 6;

/// The instrument style's landmarks: the selection's extent inside it (with its rate when it fits), its edges'
/// offsets just outside, markers on their tick or pushed aside.
fn landmarks(
    axis: &TimeAxis,
    input: &RulerInput,
    fit: &LabelFit,
    ref_ns: i128,
    sel: Option<(f64, f64, i128, i128, f64)>,
    taken: &mut Slots,
    out: &mut Vec<Landmark>,
) {
    let len = axis.len_px();
    if let Some((xa, xb, na, nb, d)) = sel {
        let (short, _) = delta(d);
        let left = fmt_off(na - ref_ns);
        let right = fmt_off(nb - ref_ns);
        let placed = span_landmark(xa, xb, d, fit, 10.0, taken, out);
        // too narrow for the extent: it follows the right edge's offset
        let right = if placed { right } else { format!("{right}  {short}") };
        let wl = fit.size(&left, false);
        if xa - 5.0 - wl >= 1.0 && taken.free(xa - 5.0 - wl, xa - 5.0) {
            taken.take(xa - 5.0 - wl, xa - 5.0);
            out.push(Landmark {
                along: xa - 5.0 - wl / 2.0,
                at: xa,
                text: left,
                kind: LandmarkKind::Edge,
            });
        }
        let wr = fit.size(&right, false);
        if xb + 5.0 + wr <= len - 1.0 && taken.free(xb + 5.0, xb + 5.0 + wr) {
            taken.take(xb + 5.0, xb + 5.0 + wr);
            out.push(Landmark {
                along: xb + 5.0 + wr / 2.0,
                at: xb,
                text: right,
                kind: LandmarkKind::Edge,
            });
        }
    }
    for &(t, num) in input.markers {
        let (Some(s), Some((n, _))) = (axis.seconds_of(input.clock, t), tick_ns(input.clock, t)) else {
            continue;
        };
        let Some(x) = axis.along_at(s) else { continue };
        let text = format!("M{num} {}", fmt_off(n - ref_ns));
        let w = fit.size(&text, false);
        let spot = (0..MARKER_STEPS)
            .flat_map(|k| [1.0, -1.0].map(|dir| x + dir * k as f64 * MARKER_STEP_PX))
            .find(|c| c - w / 2.0 >= 1.0 && c + w / 2.0 <= len - 1.0 && taken.free(c - w / 2.0, c + w / 2.0));
        if let Some(c) = spot {
            taken.take(c - w / 2.0, c + w / 2.0);
            out.push(Landmark { along: c, at: x, text, kind: LandmarkKind::Marker });
        }
    }
}
