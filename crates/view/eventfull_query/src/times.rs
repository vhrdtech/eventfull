//! The clock an asker names: times are read and told on it, wherever the track counts another.

use eventfull_core::RunId;
use eventfull_store::REFIT_TICKS_MAX;
use eventfull_time::{At, Clock, ClockKey, ClockMap, Refit, Rounding, Tick, TickSpan};

use crate::error::QueryError;
use crate::items::first_tick;
use crate::names::{NamedClock, find_clock};
use crate::range::{Span, range};
use crate::source::{Chosen, View};
use crate::text;

/// How the times of a track are read and told.
pub(crate) struct Times {
    /// The track's clock; none where it is not known
    own: Option<Clock>,
    asked: Option<Asked>,
}

/// The clock of the program asking, and the maps to it from clocks of the project.
#[derive(Debug, Clone)]
pub(crate) struct OnClock {
    pub clock: Clock,
    pub maps: Vec<ClockMap>,
}

impl OnClock {
    /// The map from `from` to `to` by those given: one of them, its inverse, or one after the inverse of another.
    fn map(&self, from: ClockKey, to: ClockKey) -> Option<ClockMap> {
        let here = |key| self.maps.iter().find(|m| m.from() == key && m.to() == self.clock.key());
        if to == self.clock.key() {
            return here(from).cloned();
        }
        let back = here(to)?.inverse().ok()?;
        if from == self.clock.key() {
            return Some(back);
        }
        here(from)?.then(&back, Refit::Within(REFIT_TICKS_MAX)).ok()
    }
}

/// A clock the track does not count, with the maps to it and back.
struct Asked {
    clock: Clock,
    there: ClockMap,
    back: ClockMap,
}

/// The map from one clock of the project to another, for the data of run `run`.
pub(crate) fn map(view: &View<'_>, run: RunId, from: &Clock, to: &Clock) -> Result<ClockMap, QueryError> {
    let lacks = |why: String| {
        let (from, to) = (text::name(from.label()), text::name(to.label()));
        QueryError::Nothing(format!("no map from clock \"{from}\" to \"{to}\": {}", text::line(&why)))
    };
    let given = view.on().and_then(|on| Some((on, on.map(from.key(), to.key())?)));
    match (view, given) {
        // the program places the project on its clock by these
        (_, Some((on, map))) if [from.key(), to.key()].contains(&on.clock.key()) => Ok(map),
        (View::Project(p), given) => {
            let route = p.tracks.clock_graph().route_for(run, from.key(), to.key());
            route.map(|r| r.map).or_else(|e| given.map(|g| g.1).ok_or_else(|| lacks(e.to_string())))
        }
        (View::Tape(_), Some((_, map))) => Ok(map),
        (View::Tape(_), None) => Err(lacks("a single tape holds none".to_owned())),
    }
}

pub(crate) fn mapped(map: &ClockMap, from: ClockKey, tick: Tick, rounding: Rounding) -> Option<Tick> {
    map.convert(At::new(from, tick), rounding).ok().map(|m| m.at.tick)
}

impl Times {
    /// Times on `own`, the clock of a track of run `run`, told on the source's clock where a map leads to it.
    pub(crate) fn of(view: &View<'_>, run: RunId, own: Option<Clock>) -> Self {
        let Some((from, on)) = own.as_ref().zip(view.on()) else {
            return Self { own, asked: None };
        };
        if from.key() == on.clock.key() {
            // one clock, by the name the program gives it
            return Self { own: Some(on.clock.clone()), asked: None };
        }
        let maps = map(view, run, from, &on.clock).and_then(|there| Ok((there, map(view, run, &on.clock, from)?)));
        let asked = maps.ok().map(|(there, back)| Asked { clock: on.clock.clone(), there, back });
        Self { own, asked }
    }

    /// Times of `chosen`, on the clock typed as `asked`; without it as [Self::of].
    pub(crate) fn new(view: &View<'_>, chosen: &Chosen, asked: Option<&str>) -> Result<Self, QueryError> {
        let own = chosen.clock.clone();
        let Some(asked) = asked else {
            return Ok(Self::of(view, chosen.run, own));
        };
        // each clock with its key and what it is called: runs may define one key as several clocks
        let mut all: Vec<Clock> = Vec::new();
        let mut named: Vec<NamedClock> = Vec::new();
        let on = view.on().map(|on| &on.clock);
        let other = |c: &&Clock| on.is_none_or(|on| on.key() != c.key());
        match view {
            View::Project(p) => {
                let clocks = p.clocks();
                for c in clocks.iter().filter(other) {
                    // the label alone, empty where there is none, unless a run tells it apart
                    let told_apart = clocks.names().saved(c.key()).run.is_some();
                    let name = if told_apart { clocks.name(c.key()) } else { c.label().to_owned() };
                    named.push(NamedClock { clock: c.key(), key: clocks.names().key(c.key()), name });
                    all.push(c.clone());
                }
            }
            View::Tape(t) => all.extend(t.described.clocks.values().filter(other).cloned()),
        }
        all.extend(on.cloned());
        for c in all.get(named.len()..).unwrap_or_default() {
            named.push(NamedClock { clock: c.key(), key: c.key(), name: c.label().to_owned() });
        }
        let key = find_clock(&named, asked)?;
        let clock = all.into_iter().find(|c| c.key() == key);
        if own.as_ref().is_some_and(|c| c.key() == key) {
            return Ok(Self { own: clock, asked: None });
        }
        let (Some(from), Some(clock)) = (&own, clock) else {
            return Err(QueryError::Argument {
                name: "clock",
                why: "the track's own clock is not known".to_owned(),
            });
        };
        let asked = Asked {
            there: map(view, chosen.run, from, &clock)?,
            back: map(view, chosen.run, &clock, from)?,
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
