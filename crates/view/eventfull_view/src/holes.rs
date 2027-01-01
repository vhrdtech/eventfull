//! The holes of a lane (TL-230), each drawn with its kind's look.
//!
//! A hole is ticks a layer owns that give no items or samples, as the store's reads name them ([Hole]). Each is drawn
//! across the whole lane with the look of its [HoleKind], never as empty data; its card
//! ([NoDataCard::hole](crate::no_data::NoDataCard::hole)) says why and since when.
//! Holes of one kind closer than [HOLE_JOIN_PX] are one mark: a lane draws a bounded number of them however many the
//! track holds.

use eventfull_store::{Hole, HoleWhy, KeepHoleWhy, Missed, Missing};
use eventfull_time::{FloatSecs, Tick, TickSpan};

use crate::axis::TimeAxis;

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
    /// The data was dropped: by a memory bound, or by the track's keep rule.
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
            HoleWhy::Evicted(_) | HoleWhy::Dropped(_) => Self::Evicted,
        }
    }

    /// What a card and the inspector call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Missing => "Run missing",
            Self::Backfill => "Late items may be missing",
            Self::Damaged => "Damaged",
            Self::Pruned => "Pruned",
            Self::Gap => "Gap",
            Self::Evicted => "Dropped",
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

/// Why a hole has no data, in a sentence.
pub fn why_text(why: &HoleWhy) -> String {
    match why {
        HoleWhy::Missing(m) => format!("The run {}.", missing_text(*m)),
        HoleWhy::Backfill(m) => format!("Its backfill run {}.", missing_text(*m)),
        // the bytes are not known: a read said only that some did not read
        HoleWhy::Damaged(d) if d.len == 0 => "Some of its data does not read.".to_owned(),
        HoleWhy::Damaged(d) => format!("{} bytes of its data do not read.", crate::digits::group_digits(d.len)),
        HoleWhy::Pruned => "Its items were removed; their summaries remain.".to_owned(),
        HoleWhy::Gap => "The run recorded nothing here.".to_owned(),
        HoleWhy::Evicted(_) => "The oldest data was dropped to stay within the memory bound.".to_owned(),
        HoleWhy::Dropped(h) => match h.why {
            KeepHoleWhy::PastWindow(_) => "The track's keep rule let it go: it was past the window.",
            KeepHoleWhy::Unjudged(_) => "The track's keep rule let it go before every judge had looked at it.",
            KeepHoleWhy::KeptFull(_) => "It was to be kept, but the track's keep rule had no room left for that.",
            KeepHoleWhy::LetGo(_) => "It was kept, and the track's keep rule let it go for something newer.",
            _ => "The track's keep rule let it go.",
        }
        .to_owned(),
    }
}

/// What a run that gives nothing lacks, after "the run".
pub fn missing_text(m: Missing) -> &'static str {
    match m {
        Missing::Gone => "is gone",
        Missing::NoTrack => "holds no such track",
        Missing::Unreadable => "does not read",
        Missing::OtherClock { .. } => "counts another clock",
        Missing::UnknownClock => "names a clock it does not define",
        Missing::OtherShape => "holds samples of another shape",
        Missing::Pruned => "was pruned",
        Missing::Away(Missed::Opening) => "is still being opened",
        Missing::Away(Missed::NotHere) => "is on its way from another PC",
        Missing::Away(Missed::Link) => "is on another PC, which is not reached",
    }
}
