//! The next and the previous match of a lane, for its jump buttons and commands (TL-27).

use eventfull_core::RunId;
use eventfull_store::StoreError;
use eventfull_time::Tick;

use super::{FilterRefused, FilteredItems, LaneFilter, LaneParts};
use crate::Direction;
use crate::digits::Grouped;
use crate::jump::Step;

/// What a search for a match passed over that is not judged yet: a match may still come up there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unjudged {
    /// Nothing: the answer stands for what the lane holds now.
    None,
    /// This many items.
    Items(u64),
    /// Some of the time.
    Time,
}

/// The match nearest one side of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextMatch {
    /// Its start on the view's clock; None without a match that way.
    pub at: Option<Tick>,
    /// The item, on a lane of items: its run and its number there.
    pub item: Option<(RunId, u64)>,
    /// What between the tick and it, or the lane's end, is not judged yet.
    pub unjudged: Unjudged,
}

/// The matches on both sides of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchEnds {
    /// The last one that starts before it.
    pub before: NextMatch,
    /// The first one that starts after it.
    pub after: NextMatch,
}

/// Why a step to a match goes nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoMatch {
    /// The lane has no filter, or no lane is meant.
    NoFilter,
    /// The lane does not take its filter.
    Refused(FilterRefused),
    /// Nothing that way matches, but for what is not judged yet.
    NoneFound(Direction, Unjudged),
    /// The lane did not read, for this reason.
    Unread(String),
}

impl core::fmt::Display for NoMatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoFilter => f.write_str("No filter on this lane"),
            Self::Refused(why) => write!(f, "{why}"),
            Self::NoneFound(dir, left) => {
                let way = match dir {
                    Direction::Forward => "next",
                    Direction::Backward => "previous",
                };
                write!(f, "No {way} match on this lane")?;
                match left {
                    Unjudged::None => Ok(()),
                    left => write!(f, " so far: {left}"),
                }
            }
            Self::Unread(why) => f.write_str(why),
        }
    }
}

impl core::error::Error for NoMatch {}

impl core::fmt::Display for Unjudged {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::None => f.write_str("all judged"),
            Self::Items(1) => f.write_str("1 item not judged yet"),
            Self::Items(n) => write!(f, "{} items not judged yet", Grouped(*n)),
            Self::Time => f.write_str("some of the time not judged yet"),
        }
    }
}

impl Unjudged {
    fn items(n: u64) -> Self {
        if n == 0 { Self::None } else { Self::Items(n) }
    }

    fn time(is_judged: bool) -> Self {
        if is_judged { Self::None } else { Self::Time }
    }
}

impl MatchEnds {
    /// The match in `dir`: its item, on a lane of items, and its start on the view's clock.
    ///
    /// # Errors
    ///
    /// No match that way.
    pub fn found(&self, dir: Direction) -> Result<(Option<(RunId, u64)>, Tick), NoMatch> {
        let end = match dir {
            Direction::Forward => &self.after,
            Direction::Backward => &self.before,
        };
        end.at.map(|at| (end.item, at)).ok_or(NoMatch::NoneFound(dir, end.unjudged))
    }
}

/// The matches among the items of `by` on both sides of `step`: every match is a stop, however near the next one is
/// drawn, and an item a newer layer covers is none.
///
/// # Errors
///
/// The store failed a read.
pub fn item_matches(by: FilteredItems<'_, '_>, step: &Step<'_>) -> Result<MatchEnds, StoreError> {
    let layers = by.layers;
    let (first, end) = (layers.first_ordinal().unwrap_or_default(), layers.end_ordinal());
    let on_view = |o: Option<u64>| -> Result<Option<Tick>, StoreError> {
        let start = o.map(|o| layers.start(o)).transpose()?.flatten();
        Ok(start.and_then(|t| step.clock.on_view(t)).map(Tick))
    };
    let from = match step.lane_after() {
        Some(t) => layers.lower_bound(t)?.max(first),
        None => end,
    };
    let next = by.match_from(from)?;
    let to = match step.lane_before() {
        Some(t) => layers.lower_bound(t.saturating_add(1))?.max(first),
        None => first,
    };
    let back = by.match_before(to)?;
    let ends = |o: Option<u64>, at: Option<Tick>, passed: core::ops::Range<u64>| -> Result<NextMatch, StoreError> {
        Ok(NextMatch {
            at,
            item: o.map(|o| by.item(o)).transpose()?.flatten(),
            unjudged: Unjudged::items(by.not_judged(&passed)?),
        })
    };
    Ok(MatchEnds {
        // a place on the view's clock is rounded: it stays on its side of the tick asked for
        before: ends(back, on_view(back)?.map(|t| t.min(step.before())), back.map_or(first, |o| o + 1)..to)?,
        after: ends(next, on_view(next)?.map(|t| t.max(step.after())), from..next.unwrap_or(end))?,
    })
}

/// The starts of the matching stretches of a lane of a value over time on both sides of `step`.
pub fn stretch_matches((parts, filter): (&LaneParts, &LaneFilter), step: &Step<'_>) -> MatchEnds {
    let ends = |at: Option<Tick>, unjudged| NextMatch { at, item: None, unjudged };
    let after = match step.lane_after().map(|t| Tick(t.saturating_sub(1))) {
        Some(from) => {
            let next = parts.stretch_after(filter, from);
            let at = next.and_then(|t| step.clock.on_view(t.0)).map(|t| Tick(t).max(step.after()));
            ends(at, Unjudged::time(parts.is_time_judged(filter, from, next.unwrap_or(Tick(i64::MAX)))))
        }
        None => ends(None, Unjudged::None),
    };
    let before = match step.lane_before().map(|t| Tick(t.saturating_add(1))) {
        Some(from) => {
            let back = parts.stretch_before(filter, from);
            let at = back.and_then(|t| step.clock.on_view(t.0)).map(|t| Tick(t).min(step.before()));
            ends(at, Unjudged::time(parts.is_time_judged(filter, back.unwrap_or(Tick(i64::MIN)), from)))
        }
        None => ends(None, Unjudged::None),
    };
    MatchEnds { before, after }
}
