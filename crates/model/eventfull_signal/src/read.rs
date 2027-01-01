//! The interface every reader of logic goes through: [SignalRead] and what it hands out.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
use exact_units::{Count, Index};

use crate::columns::ColumnsBuf;
use crate::planes::words_for;
use crate::{Alphabet, Changes, Levels, LevelsBuf, Wire, columns, search};

/// The most wires a signal has: those a series has channels.
pub const SIGNAL_WIDTH_MAX: Count<Wire, u32> = Count::new(65_535);

/// What a signal is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalInfo {
    /// Its wires, 1 to [SIGNAL_WIDTH_MAX].
    pub width: Count<Wire, u32>,
    /// The levels its wires may take.
    pub alphabet: Alphabet,
    /// The clock its ticks count.
    pub clock: ClockKey,
    /// How late a change may be told: one at tick `t` happened in `(t - early, t]`.
    ///
    /// One sample period in a sampled signal, 0 where times are exact, the largest of its parts in a joined one.
    pub early: Ticks,
}

impl SignalInfo {
    /// The words of one value on one plane.
    pub fn words(&self) -> usize {
        words_for(self.width.get())
    }

    /// Whether the width is one a signal may have.
    pub fn is_valid(&self) -> bool {
        (1..=SIGNAL_WIDTH_MAX.get()).contains(&self.width.get())
    }
}

/// Why a signal is not known over a stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GapCause {
    /// Before the signal's first level.
    NotStarted,
    /// The source recorded nothing: it paused, or lost data before it was stored.
    NotRecorded,
    /// Data is missing that was recorded.
    Lost,
    /// Data is there and does not read.
    Damaged,
    /// A memory bound or a prune dropped it.
    Dropped,
    /// The clock map says no time for it.
    NotMapped,
}

/// One step of a read, see [SignalCursor].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// Always the first step and never a later one.
    Start {
        /// The first tick of the range.
        at: Tick,
        /// The levels just before `at`; None where they are not known.
        level: Option<Levels<'a>>,
    },
    /// The signal changed: never empty, and no tick is split over two batches.
    Changes(Changes<'a>),
    /// The signal is not known over a stretch, and what it did there is not known either.
    Gap {
        /// The ticks not known, cut to the range. Directly after [Self::Start] it may be empty: the signal is known
        /// from the range's first tick on, and was not before.
        span: TickSpan,
        /// Why. Where stretches of several causes touch it is one of theirs, the first's unless a map cuts them.
        cause: GapCause,
        /// The levels at the tick behind the gap, stated anew: no change, whatever they were before the gap. None
        /// where the gap reaches the end of the range or of what is known.
        then: Option<Levels<'a>>,
    },
    /// No more is known yet, though the range goes on: the levels hold up to this tick.
    Held(Tick),
    /// The range ends here, or the signal does where the tick lies before the range's end.
    End(Tick),
}

impl PartialEq for Changes<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.ticks == other.ticks && self.iter().zip(other.iter()).all(|(a, b)| a == b)
    }
}

impl Eq for Changes<'_> {}

/// The steps of a signal over a range, in time order.
///
/// First [Step::Start], then batches of changes and gaps, last [Step::Held] or [Step::End], which it gives again when
/// asked again. The level before a tick is that of the last change before it, else that of the last step
/// [Step::Start] or [Step::Gap]; where that step has none, the level is not known.
pub trait SignalCursor: Send {
    /// The next step.
    ///
    /// # Errors
    ///
    /// After [ReadError::Away] the cursor is as it was: asked again, it goes on.
    fn next(&mut self) -> Result<Step<'_>, ReadError>;

    /// Where to go on later: the first tick no step told of yet.
    ///
    /// A read from here to the same end gives the steps this cursor would give next, behind a [Step::Start] of its
    /// own. Two things differ: a gap cut here goes on as a gap from here, and a read that starts just behind a gap
    /// says so with an empty one.
    fn position(&self) -> Tick;
}

/// What a signal is at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// Its levels are known.
    Level {
        /// The change that made them; None where the signal has not changed since a gap or its start.
        since: Option<Tick>,
    },
    /// The tick lies in this gap, given whole.
    Gap(TickSpan),
    /// The signal is not known so far yet.
    NotYet,
    /// The signal ended before.
    Ended,
}

/// What lies next to a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The signal changed.
    Change(Tick),
    /// A gap, given whole, is met before any change: it may hide some. To look past it, ask again from its end when
    /// looking on, from its start when looking back.
    Gap(TickSpan),
    /// Neither.
    None {
        /// How far that is certain.
        looked_to: Tick,
    },
}

/// What a read gives of several changes at one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Repeats {
    /// The last one, unless it ends at the level before the tick: then none.
    #[default]
    Last,
    /// Each, in the order they came.
    ///
    /// In a joined signal the first changes of all parts at a tick are one change, then the second ones: which part
    /// changed first within a tick is not known.
    All,
}

/// A signal: some wires over one time, whatever holds them.
///
/// It is a view of what is known at one moment: [Self::known_to] never moves. A reader of a growing signal takes a new
/// one and goes on from its cursor's [position](SignalCursor::position).
///
/// # What an implementer promises
///
/// - Everything before [Self::known_to] is final: a later view of the same signal gives the same steps for it, but for
///   a gap where data went since.
/// - A change is given only where the level before it is known and differs. Where data is missing or does not read there
///   is a gap, never a guess, and the level behind it comes as the gap's `then`.
/// - A gap covers every tick at which a change may have been missed.
/// - No code is given that no [Level](crate::Level) has, and none past the signal's alphabet: it is damage, so a gap.
///   Bits past the width are 0.
/// - The planes `other` and `strength` are left out of a batch without such levels.
/// - Work and memory of a read follow the changes and the stored pieces of its range, never the ticks.
///
/// Only [Self::info], [Self::known_to], [Self::is_ended] and [Self::changes] have to be written. [Steps](crate::Steps)
/// makes the cursor out of plain [Facts](crate::Facts) and keeps the promises on order, ticks and repeats. The other
/// methods have bodies that read changes; an implementer with an index answers them faster, never otherwise.
/// `eventfull_signal_testkit` checks an implementation against all of this.
pub trait SignalRead: Send + Sync {
    /// What the signal is.
    fn info(&self) -> &SignalInfo;

    /// The first tick not known yet; everything before it is final.
    fn known_to(&self) -> Tick;

    /// Whether nothing follows [Self::known_to]: the recording is over.
    fn is_ended(&self) -> bool;

    /// The steps over `range`.
    ///
    /// A tick is in the range from its start up to and without its end; a change at the range's first tick is in it.
    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError>;

    /// What the signal is at `at`, after every change at that tick, its levels in `out` where known.
    ///
    /// `out` stays as it was where they are not.
    fn value_at(&self, at: Tick, out: &mut LevelsBuf) -> Result<At, ReadError> {
        search::value_at(self, at, out)
    }

    /// The first change after `after`, or the gap met before it; `after` itself in a gap gives that gap.
    ///
    /// Changes count as [Repeats::Last] gives them.
    fn next_change(&self, after: Tick) -> Result<Edge, ReadError> {
        search::next_change(self, after)
    }

    /// The last change before `before`, or the gap met before it.
    ///
    /// Changes count as [Repeats::Last] gives them. What lies before a signal's first level is a gap.
    fn prev_change(&self, before: Tick) -> Result<Edge, ReadError> {
        search::prev_change(self, before)
    }

    /// The signal in columns for drawing: column `i` holds the ticks from `bounds[i]` up to `bounds[i + 1]`.
    ///
    /// `bounds` ascend and may repeat ([column_bounds](crate::column_bounds) makes them); one or none gives no column.
    ///
    /// Changes count as [Repeats::Last] gives them, but an implementer that reads summaries may also tell of a change taken
    /// back within one tick.
    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        columns::by_changes(self, bounds, out)
    }

    /// The signal of only the wires `wires`, all of them its own, read without reading the others; None where that is
    /// no faster than [pick](crate::pick) leaving them out of what is read.
    fn picked(&self, wires: &[Index<Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        let _ = wires;
        None
    }
}

/// `count` columns of equal width over `span`, as bounds for [SignalRead::columns].
///
/// Each bound is rounded up, so a tick is in the column its place lies in. Columns narrower than a tick may hold none.
pub fn column_bounds(span: TickSpan, count: u32) -> Vec<Tick> {
    let (start, end) = (i128::from(span.start().0), i128::from(span.end().0));
    let whole = i128::from(count.max(1));
    (0..=i128::from(count))
        .filter_map(|i| {
            let offset = (end - start) * i;
            i64::try_from(start + offset.div_euclid(whole) + i128::from(offset.rem_euclid(whole) != 0)).ok()
        })
        .map(Tick)
        .collect()
}

/// A failure below a signal.
pub type Cause = Box<dyn Error + Send + Sync>;

/// Why a read gave no answer.
#[derive(Debug)]
pub enum ReadError {
    /// The data is on its way from another place: nothing is wrong, ask again. Only a read that
    /// was asked not to wait says so.
    Away(Cause),
    /// The read failed.
    Failed(Cause),
}

impl ReadError {
    /// Whether the same read asked again may do.
    pub fn is_away(&self) -> bool {
        matches!(self, Self::Away(_))
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Away(_) => "the signal's data is not here yet",
            Self::Failed(_) => "the signal does not read",
        })
    }
}

impl Error for ReadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Away(cause) | Self::Failed(cause) => Some(&**cause),
        }
    }
}
