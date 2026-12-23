//! The clock an asker names: times are read and told on it, wherever the track counts another.

use eventfull_time::{At, Clock, ClockKey, ClockMap, Rounding, Tick, TickSpan};

use crate::error::QueryError;
use crate::items::first_tick;
use crate::names::find_clock;
use crate::range::{Span, range};
use crate::source::{Chosen, View};
use crate::text;

/// How the times of a track are read and told.
pub(crate) struct Times {
    /// The track's clock; none where it is not known
    own: Option<Clock>,
    asked: Option<Asked>,
}

/// A clock the track does not count, with the maps to it and back.
struct Asked {
    clock: Clock,
    there: ClockMap,
    back: ClockMap,
}

/// The map from one clock of the project to another.
pub(crate) fn map(view: &View<'_>, from: &Clock, to: &Clock) -> Result<ClockMap, QueryError> {
    let lacks = |why: String| {
        let (from, to) = (text::name(from.label()), text::name(to.label()));
        QueryError::Nothing(format!("no map from clock \"{from}\" to \"{to}\": {}", text::line(&why)))
    };
    let View::Project(p) = view else {
        return Err(lacks("a single tape holds none".to_owned()));
    };
    p.tracks.clock_graph().route(from.key(), to.key()).map(|r| r.map).map_err(|e| lacks(e.to_string()))
}

pub(crate) fn mapped(map: &ClockMap, from: ClockKey, tick: Tick, rounding: Rounding) -> Option<Tick> {
    map.convert(At::new(from, tick), rounding).ok().map(|m| m.at.tick)
}

impl Times {
    /// Times of `chosen`, on the clock typed as `asked` where one is given.
    pub(crate) fn new(view: &View<'_>, chosen: &Chosen, asked: Option<&str>) -> Result<Self, QueryError> {
        let own = chosen.clock.clone();
        let Some(asked) = asked else { return Ok(Self { own, asked: None }) };
        let all: Vec<Clock> = match view {
            View::Project(p) => p.clocks().iter().cloned().collect(),
            View::Tape(t) => t.described.clocks.values().cloned().collect(),
        };
        let named: Vec<(ClockKey, String)> = all.iter().map(|c| (c.key(), c.label().to_owned())).collect();
        let key = find_clock(&named, asked)?;
        if own.as_ref().is_some_and(|c| c.key() == key) {
            return Ok(Self { own, asked: None });
        }
        let clock = all.into_iter().find(|c| c.key() == key);
        let (Some(from), Some(clock)) = (&own, clock) else {
            return Err(QueryError::Argument {
                name: "clock",
                why: "the track's own clock is not known".to_owned(),
            });
        };
        let asked = Asked {
            there: map(view, from, &clock)?,
            back: map(view, &clock, from)?,
            clock,
        };
        Ok(Self { own, asked: Some(asked) })
    }

    /// The clock times are told on.
    pub(crate) fn clock(&self) -> Option<&Clock> {
        self.asked.as_ref().map(|a| &a.clock).or(self.own.as_ref())
    }

    /// Its name; empty where it is not known.
    pub(crate) fn name(&self) -> String {
        self.clock().map_or_else(String::new, |c| text::name(c.label()))
    }

    /// The range typed as `from` and `to`, in ticks of the track.
    pub(crate) fn range(&self, view: &View<'_>, chosen: &Chosen, (from, to): (Option<&str>, Option<&str>)) -> Result<TickSpan, QueryError> {
        let relative = |t: Option<&str>| t.is_some_and(|t| t.trim_start().starts_with('+'));
        let first = if relative(from) || relative(to) {
            first_tick(view, chosen)
        } else {
            None
        };
        let Some(asked) = &self.asked else {
            return range(self.own.as_ref(), first, (from, to));
        };
        let first = first
            .zip(self.own.as_ref())
            .and_then(|(t, own)| mapped(&asked.there, own.key(), t, Rounding::NearestEven));
        let typed = range(Some(&asked.clock), first, (from, to))?;
        let back = |name, tick: Tick| {
            if tick.0 == i64::MIN || tick.0 == i64::MAX {
                return Ok(tick);
            }
            mapped(&asked.back, asked.clock.key(), tick, Rounding::Ceil)
                .ok_or_else(|| QueryError::Argument { name, why: "the track's clock has no such time".to_owned() })
        };
        let (start, end) = (back("from", typed.start())?, back("to", typed.end())?);
        TickSpan::new(start, end).filter(|s| !s.is_instant()).ok_or_else(|| QueryError::Argument {
            name: "to",
            why: "the range is shorter than a tick of the track's clock".to_owned(),
        })
    }

    /// Tick `t` of the track, as told; none where the clock asked for has no such time.
    pub(crate) fn tick(&self, t: i64) -> Option<i64> {
        match (&self.asked, &self.own) {
            (Some(asked), Some(own)) if t != i64::MIN && t != i64::MAX => {
                mapped(&asked.there, own.key(), Tick(t), Rounding::NearestEven).map(|t| t.0)
            }
            _ => Some(t),
        }
    }

    /// The stretch `span` of the track, as told.
    pub(crate) fn span(&self, span: TickSpan) -> Span {
        let (start, end) = (self.tick(span.start().0), self.tick(span.end().0));
        match start.zip(end).and_then(|(s, e)| TickSpan::new(Tick(s), Tick(e))) {
            Some(told) => Span::of(self.clock(), told),
            None => Span {
                start: None,
                end: None,
                text: format!("not on clock {}", self.name()),
                length: String::new(),
            },
        }
    }

    /// The instant `t` of the track, as told.
    pub(crate) fn instant(&self, t: i64) -> Span {
        self.span(TickSpan::instant(Tick(t)))
    }
}
