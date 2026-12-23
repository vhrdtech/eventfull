//! The holes of a lane (TL-230), each drawn with its kind's look.
//!
//! A hole is ticks a layer owns that give no items or samples, as the store's reads name them ([Hole]). Each is drawn
//! across the whole lane with the look of its [HoleKind], never as empty data, and its card says why and since when.
//! Holes of one kind closer than [HOLE_JOIN_PX] are one mark: a lane draws a bounded number of them however many the
//! track holds.

use eventfull_store::{Hole, HoleWhy, Missing};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};

use crate::amount::Size;
use crate::axis::TimeAxis;
use crate::exact::Grid;
use crate::ruler::fmt_wall_exact;

/// Holes of one kind nearer than this, in points, are drawn as one mark.
pub const HOLE_JOIN_PX: f64 = 1.0;

/// Why a hole has no data, as its look tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HoleKind {
    /// The layer's run gives nothing.
    Missing,
    /// A backfill run gives nothing: late items may be missing.
    Backfill,
    /// A chunk doesn't read.
    Damaged,
    /// The track was pruned: items gone, summaries kept.
    Pruned,
    /// The run recorded nothing here.
    Gap,
    /// A memory bound dropped the data.
    Evicted,
}

impl HoleKind {
    /// Every kind, in the order of the enum.
    pub const ALL: [Self; 6] = [Self::Missing, Self::Backfill, Self::Damaged, Self::Pruned, Self::Gap, Self::Evicted];

    /// The kind of a hole for `why`.
    pub fn of(why: &HoleWhy) -> Self {
        match why {
            HoleWhy::Missing(_) => Self::Missing,
            HoleWhy::Backfill(_) => Self::Backfill,
            HoleWhy::Damaged(_) => Self::Damaged,
            HoleWhy::Pruned => Self::Pruned,
            HoleWhy::Gap => Self::Gap,
            HoleWhy::Evicted(_) => Self::Evicted,
        }
    }

    /// The card's title for a hole of this kind.
    pub fn title(self) -> &'static str {
        match self {
            Self::Missing => "Run missing",
            Self::Backfill => "Late items may be missing",
            Self::Damaged => "Damaged data",
            Self::Pruned => "Items pruned",
            Self::Gap => "Nothing recorded",
            Self::Evicted => "Dropped by the memory bound",
        }
    }
}

/// A hole as its lane draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoleMark {
    /// Where it starts and ends along the axis, held to the axis.
    pub along: (f64, f64),
    /// The ticks of the holes it draws, from the first's start to the furthest end.
    pub span: TickSpan,
    /// The first hole the mark draws: its card's.
    pub hole: Hole,
    /// Holes of its kind joined into the mark after the first.
    pub joined: u32,
}

impl HoleMark {
    /// The kind of the mark's holes.
    pub fn kind(&self) -> HoleKind {
        HoleKind::of(&self.hole.why)
    }
}

/// Puts the marks of `holes`, sorted by start, on `axis` into `out`, cleared, their ticks at `seconds` from the axis'
/// anchor: those outside the axis or whose ticks give NaN left out, neighbours of one kind within [HOLE_JOIN_PX]
/// joined. An end at the first or last tick that gives NaN (a map that doesn't reach it) is open: it reaches past the
/// axis. In order along the axis.
pub(crate) fn marks_into(holes: &[Hole], axis: &TimeAxis, seconds: impl Fn(i64) -> f64, out: &mut Vec<HoleMark>) {
    out.clear();
    let (start, end) = (axis.start().get(), axis.end().get());
    let at = |t: Tick, open: f64| match seconds(t.0) {
        s if s.is_nan() && (t.0 == i64::MIN || t.0 == i64::MAX) => open,
        s => s,
    };
    for h in holes {
        let (a, b) = (at(h.span.start(), f64::NEG_INFINITY), at(h.span.end(), f64::INFINITY));
        if a.is_nan() || b.is_nan() || b < start || a > end {
            continue;
        }
        let along = (axis.along_clamped(FloatSecs::of(a)), axis.along_clamped(FloatSecs::of(b)));
        match out.iter_mut().rev().find(|m| m.kind() == HoleKind::of(&h.why)) {
            Some(m) if along.0 <= m.along.1 + HOLE_JOIN_PX => {
                m.along.1 = m.along.1.max(along.1);
                m.span = m.span.hull(h.span);
                m.joined = m.joined.saturating_add(1);
            }
            _ => out.push(HoleMark { along, span: h.span, hole: *h, joined: 0 }),
        }
    }
    out.sort_by(|x, y| x.along.0.total_cmp(&y.along.0));
}

/// The mark of `marks` at `along`, within `reach` points; the last drawn where several are.
pub fn hole_at(marks: &[HoleMark], along: f64, reach: f64) -> Option<&HoleMark> {
    marks.iter().rev().find(|m| along >= m.along.0 - reach && along <= m.along.1 + reach)
}

/// What a hole's card says: why it has no data, since when on the track's clock, and for a drop when it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoleCard {
    /// Why, in a few words: its kind's [HoleKind::title], a state track's gap its own.
    pub title: &'static str,
    /// The card's lines, in order.
    pub lines: Vec<String>,
}

/// The card of `mark`, its ticks on `clock`; `states` for a state track's, whose value a gap leaves unknown.
pub fn card(mark: &HoleMark, clock: &Clock, states: bool) -> HoleCard {
    let (h, span) = (&mark.hole, mark.span);
    let unknown = states && h.why == HoleWhy::Gap;
    let mut lines = vec![if unknown {
        "Its last value may no longer hold.".to_owned()
    } else {
        why_text(&h.why)
    }];
    if let HoleWhy::Evicted(e) = h.why {
        lines.push(format!("Bound: {}", Size(e.bytes_max.get())));
        match (crate::comments::wall_text(e.first), crate::comments::wall_text(e.last)) {
            (Some(a), Some(b)) if a != b => lines.push(format!("Dropped from {a} to {b} UTC")),
            (Some(a), _) => lines.push(format!("Dropped at {a} UTC")),
            (None, _) => {}
        }
    }
    let at = |t: Tick| tick_text(t, clock);
    lines.push(match (span.start().0, span.end().0) {
        (i64::MIN, i64::MAX) => "Over the whole track".to_owned(),
        (i64::MIN, _) => format!("Until {}", at(span.end())),
        (_, i64::MAX) => format!("Since {}", at(span.start())),
        _ => format!("Since {} until {}", at(span.start()), at(span.end())),
    });
    if mark.joined > 0 {
        lines.push(format!(
            "{} holes of this kind drawn as one: zoom in to tell them apart",
            u64::from(mark.joined) + 1
        ));
    }
    let title = if unknown { "Value unknown" } else { mark.kind().title() };
    HoleCard { title, lines }
}

/// Why a hole has no data, in a sentence.
pub(crate) fn why_text(why: &HoleWhy) -> String {
    match why {
        HoleWhy::Missing(m) => format!("The run {}.", missing_text(*m)),
        HoleWhy::Backfill(m) => format!("Its backfill run {}.", missing_text(*m)),
        HoleWhy::Damaged(d) => format!("{} bytes of its data do not read.", d.len),
        HoleWhy::Pruned => "Its items were removed; their summaries remain.".to_owned(),
        HoleWhy::Gap => "The run recorded nothing here.".to_owned(),
        HoleWhy::Evicted(_) => "The oldest data was dropped to stay within the memory bound.".to_owned(),
    }
}

/// What a run that gives nothing lacks, after "the run".
pub(crate) fn missing_text(m: Missing) -> &'static str {
    match m {
        Missing::Gone => "is gone",
        Missing::NoTrack => "holds no such track",
        Missing::Unreadable => "does not read",
        Missing::OtherClock { .. } => "counts another clock",
        Missing::UnknownClock => "names a clock it does not define",
        Missing::OtherShape => "holds samples of another shape",
        Missing::Pruned => "was pruned",
    }
}

/// Tick `t` on `clock`, exact on its grid; the tick number for a clock without a grid.
fn tick_text(t: Tick, clock: &Clock) -> String {
    Grid::of(clock).map_or_else(
        || format!("tick {}", t.0),
        |g| fmt_wall_exact(g.tick(t), &g, clock.origin() == eventfull_time::ClockOrigin::UnixEpoch),
    )
}
