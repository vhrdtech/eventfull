//! The holes of a lane (TL-230), each drawn with its kind's look.
//!
//! A hole is ticks a layer owns that give no items or samples, as the store's reads name them ([Hole]). Each is drawn
//! across the whole lane with the look of its [HoleKind], never as empty data; its card
//! ([NoDataCard::hole](crate::no_data::NoDataCard::hole)) says why and since when.
//! Holes of one kind closer than [HOLE_JOIN_PX] are one mark: a lane draws a bounded number of them however many the
//! track holds.

use eventfull_core::{KeepWindow, NotOnDisk};
use eventfull_store::{Hole, HoleWhy, KeepHoleWhy, Missed, Missing};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use exact_units::Bytes;

use crate::amount::Size;
use crate::axis::TimeAxis;
use crate::keep::keep_name;
use crate::time_text::duration_of;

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
    /// A memory bound dropped the data, or a keep rule for a reason of a newer build.
    Evicted,
    /// A keep rule let the data go: it was past the window, and no kept stretch held it (CORE-277).
    PastWindow,
    /// A keep rule let the data go before every judge had looked at it.
    Unjudged,
    /// The data was to be kept, and the kept stretches held all they may.
    KeptFull,
    /// The data was kept, and went for a newer stretch.
    LetGo,
    /// The data was in memory only, and never reached the disk.
    NotOnDisk,
}

impl HoleKind {
    /// Every kind, in the order of the enum.
    pub const ALL: [Self; 11] = [
        Self::Missing,
        Self::Backfill,
        Self::Damaged,
        Self::Pruned,
        Self::Gap,
        Self::Evicted,
        Self::PastWindow,
        Self::Unjudged,
        Self::KeptFull,
        Self::LetGo,
        Self::NotOnDisk,
    ];

    /// The kind of a hole for `why`.
    pub fn of(why: &HoleWhy) -> Self {
        match why {
            HoleWhy::Missing(_) => Self::Missing,
            HoleWhy::Backfill(_) => Self::Backfill,
            HoleWhy::Damaged(_) => Self::Damaged,
            HoleWhy::Pruned => Self::Pruned,
            HoleWhy::Gap => Self::Gap,
            HoleWhy::Evicted(_) => Self::Evicted,
            HoleWhy::Dropped(h) => match h.why {
                KeepHoleWhy::PastWindow(_) => Self::PastWindow,
                KeepHoleWhy::Unjudged(_) => Self::Unjudged,
                KeepHoleWhy::KeptFull(_) => Self::KeptFull,
                KeepHoleWhy::LetGo(_) => Self::LetGo,
                KeepHoleWhy::NotOnDisk(_) => Self::NotOnDisk,
                _ => Self::Evicted,
            },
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
            Self::PastWindow => "Past the window",
            Self::Unjudged => "Not judged",
            Self::KeptFull => "No room to keep",
            Self::LetGo => "Kept, then let go",
            Self::NotOnDisk => "Never on disk",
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
    /// A thin overview is left of its data, drawn under it ([GoneOverview](crate::gone::GoneOverview)).
    pub has_overview: bool,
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
            _ => out.push(HoleMark { along, span: h.span, hole: *h, joined: 0, has_overview: false }),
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
            KeepHoleWhy::PastWindow(w) => past_window_text(&w),
            KeepHoleWhy::Unjudged(max) => unjudged_text(max, &[]),
            KeepHoleWhy::KeptFull(max) => format!("Not kept: {} of kept data is the limit.", Size(max.get())),
            KeepHoleWhy::LetGo(max) => {
                format!("It was kept, and went for a newer stretch: {} of kept data is the limit.", Size(max.get()))
            }
            KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped) => {
                "It was in memory only when the recording stopped without a close, as in a crash.".to_owned()
            }
            KeepHoleWhy::NotOnDisk(NotOnDisk::DiskRefused) => {
                "It was in memory when the recording was closed, and the disk took no more.".to_owned()
            }
            KeepHoleWhy::NotOnDisk(_) => "It was in memory only, and never reached the disk.".to_owned(),
            _ => "The track's keep rule let it go.".to_owned(),
        },
    }
}

/// What a track keeps by `window`: "1 min", "300 MB", "10 min or 300 MB".
pub fn window_text(window: &KeepWindow) -> String {
    let age = window.age.map(|a| duration_of(i128::from(a.get()), 1_000_000_000).brief().to_string());
    let bytes = window.bytes.map(|b| Size(b.get()).to_string());
    match (age, bytes) {
        (Some(age), Some(bytes)) => format!("{age} or {bytes}"),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => String::new(),
    }
}

fn past_window_text(window: &KeepWindow) -> String {
    let newest = window_text(window);
    match window.bytes {
        None => format!("Older than {newest}, not kept. No kept stretch held it."),
        Some(_) => format!("Not among the newest {newest}, not kept. No kept stretch held it."),
    }
}

/// Why data went unseen once `max` waited, naming the `judges` that were behind, as a run's entries have their names.
/// None of them for "every judge".
pub fn unjudged_text(max: Bytes<u64>, judges: &[String]) -> String {
    let names: Vec<String> = judges.iter().map(|name| keep_name(name)).collect();
    let (who, had) = match names.as_slice() {
        [] => ("every judge".to_owned(), "had"),
        [one] => (one.clone(), "had"),
        [rest @ .., last] => (format!("{} and {last}", rest.join(", ")), "had all"),
    };
    format!("Dropped before {who} {had} looked at it: more than {} waited.", Size(max.get()))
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
