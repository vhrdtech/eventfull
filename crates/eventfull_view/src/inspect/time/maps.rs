//! A clock's maps to the others, in words.

use eventfull_store::{ClockGraph, MapFault, MapSource, MapUse, RouteRefused};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};

use super::{Clocks, group_digits};
use crate::inspect::made_from::run_short;
use crate::time_text::{clock_time, duration_on};

/// The most maps [TimeFacts](super::TimeFacts) lists.
pub const MAPS_MAX: usize = 32;
/// Parts in a million of a ratio.
const PPM: f64 = 1e6;
/// A drift under this many parts in a million is none: finer than any oscillator holds.
const DRIFT_MIN_PPM: f64 = 0.000_5;

/// A clock's map to another clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapFacts {
    /// The other clock's name.
    pub to: String,
    /// Its key.
    pub key: ClockKey,
    /// The time of the other clock at the start of the track's data; None where the map does not reach it.
    pub start_at: Option<String>,
    /// The most a time mapped may be off: `exact`, `± 2 µs`.
    pub error: String,
    /// How much faster the other clock runs, over each stretch of the map alike: `none`, `+50.000 ppm`.
    pub drift: String,
    /// Who says so: a track, a run, a person; and the clocks the map goes over.
    pub source: String,
    /// The part of the track's data the map does not reach; None when it reaches all.
    pub unmapped: Option<String>,
}

/// The maps of a clock.
pub(super) struct Maps {
    pub maps: Vec<MapFacts>,
    /// The clocks not listed, in a sentence; empty when all are
    pub left: String,
    pub trouble: Vec<String>,
}

/// The maps of `clock` in `graph`, its data over `span`.
pub(super) fn read(graph: &ClockGraph, clocks: &Clocks, clock: &Clock, span: Option<TickSpan>) -> Maps {
    let from = clock.key();
    let mut maps = Vec::new();
    let mut trouble = faults(graph, clocks, from);
    let (mut apart, mut past) = (0_usize, 0_usize);
    let mut others: Vec<ClockKey> = graph.clocks().chain(clocks.0.keys().copied()).filter(|k| *k != from).collect();
    others.sort_unstable();
    others.dedup();
    for to in others {
        let route = match graph.route(from, to) {
            Ok(route) => route,
            Err(RouteRefused::NoPath { .. }) => {
                apart += 1;
                continue;
            }
            Err(RouteRefused::OneWay { from: a, to: b }) => {
                let (to, a, b) = (clocks.name(to), clocks.name(a), clocks.name(b));
                trouble.push(format!("No way to {to}: the map from {a} to {b} goes one way."));
                continue;
            }
            Err(e @ (RouteRefused::Inverse { .. } | RouteRefused::Compose(_) | RouteRefused::Convert(_))) => {
                trouble.push(format!("No way to {}: {e}.", clocks.name(to)));
                continue;
            }
        };
        if maps.len() == MAPS_MAX {
            past += 1;
            continue;
        }
        let target = clocks.get(to);
        let segments = route.map.segments();
        let error = segments.iter().map(eventfull_time::MapSegment::error).max().unwrap_or(0);
        let start = span.and_then(|s| {
            let segment = route.map.segment_at(s.start())?;
            segment.map(s.start(), eventfull_time::Rounding::NearestEven)
        });
        maps.push(MapFacts {
            to: clocks.name(to),
            key: to,
            start_at: start.map(|t| time_text(target, t)),
            error: match (error, target) {
                (0, _) => "exact".to_owned(),
                (e, Some(c)) => format!("± {}", duration_on(c, i128::from(e))),
                (e, None) => format!("± {} ticks", group_digits(e)),
            },
            drift: target.map_or_else(|| "–".to_owned(), |t| drift_text(clock, t, segments)),
            source: source_text(clocks, &route.used),
            unmapped: span.and_then(|s| unmapped_text(clock, &route.map.image(s).unmapped)),
        });
    }
    let count = |n: usize, what: &str, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {what}clock {one}.")),
        n => Some(format!("{} {what}clocks {many}.", group_digits(n as u64))),
    };
    let left = [
        count(past, "more mapped ", "is not listed", "are not listed"),
        count(apart, "other ", "of the project has no map to this one", "of the project have no map to this one"),
    ];
    Maps {
        maps,
        left: left.into_iter().flatten().collect::<Vec<_>>().join(" "),
        trouble,
    }
}

fn time_text(clock: Option<&Clock>, t: Tick) -> String {
    clock.map_or_else(|| format!("tick {}", t.0), |c| clock_time(c, t, None).to_string())
}

/// How much faster the target runs than `from` by the slope of each segment, against what their rates say.
fn drift_text(from: &Clock, to: &Clock, segments: &[eventfull_time::MapSegment]) -> String {
    let per_s = |c: &Clock| {
        let (num, den) = c.ticks_per_second().parts();
        num as f64 / den as f64
    };
    let nominal = per_s(to) / per_s(from);
    let mut drifts = segments.iter().map(|s| {
        let (num, den) = s.slope().parts();
        (num as f64 / den as f64 / nominal - 1.0) * PPM
    });
    let Some(first) = drifts.next() else { return "–".to_owned() };
    let (lo, hi) = drifts.fold((first, first), |(lo, hi), d| (lo.min(d), hi.max(d)));
    let one = |d: f64| {
        let sign = if d < 0.0 { "−" } else { "+" };
        format!("{sign}{:.3}", d.abs())
    };
    if lo.abs() < DRIFT_MIN_PPM && hi.abs() < DRIFT_MIN_PPM {
        "none".to_owned()
    } else if hi - lo < DRIFT_MIN_PPM {
        format!("{} ppm", one(lo))
    } else {
        format!("{} to {} ppm", one(lo), one(hi))
    }
}

/// Who gave the maps of a route, and the clocks it goes over.
fn source_text(clocks: &Clocks, used: &[MapUse]) -> String {
    let mut by: Vec<String> = Vec::new();
    for u in used {
        let mut who = match &u.source {
            MapSource::Track { .. } => "a map track".to_owned(),
            MapSource::Described { run } => format!("run {}", run_short(*run)),
            MapSource::Manual => "set by hand".to_owned(),
        };
        if u.manual && u.source != MapSource::Manual {
            who.push_str(", part set by hand");
        }
        if !by.contains(&who) {
            by.push(who);
        }
    }
    let mut text = by.join("; ");
    // every step but the last ends on a clock between
    let over = used.iter().take(used.len().saturating_sub(1));
    let over: Vec<String> = over.map(|u| clocks.name(if u.backward { u.from } else { u.to })).collect();
    if !over.is_empty() {
        text.push_str("; over ");
        text.push_str(&over.join(", "));
    }
    text
}

/// How much of the data no map reaches.
fn unmapped_text(clock: &Clock, unmapped: &[TickSpan]) -> Option<String> {
    let ticks: i128 = unmapped.iter().map(|s| i128::from(s.end().0) - i128::from(s.start().0)).sum();
    (ticks > 0).then(|| format!("{} of it unmapped", duration_on(clock, ticks)))
}

/// What is wrong with the maps that start or end at `at`.
fn faults(graph: &ClockGraph, clocks: &Clocks, at: ClockKey) -> Vec<String> {
    let mut out = Vec::new();
    let pair = |from: ClockKey, to: ClockKey| format!("from {} to {}", clocks.name(from), clocks.name(to));
    for f in graph.failed().iter().filter(|f| f.from == at || f.to == at) {
        let why = match &f.why {
            MapFault::Map(e) => e.to_string(),
            MapFault::Hole(h) => crate::holes::why_text(&h.why).trim_end_matches('.').to_owned(),
            MapFault::Payload { start, why } => format!("the item at tick {} does not read: {why:?}", start.0),
        };
        out.push(format!("The map {} is not used: {why}.", pair(f.from, f.to)));
    }
    for c in graph.conflicts().iter().filter(|c| c.from == at || c.to == at) {
        let runs: Vec<String> = c.runs.iter().map(|r| run_short(*r)).collect();
        out.push(format!("Runs give different maps {}: {}. The first is used.", pair(c.from, c.to), runs.join(", ")));
    }
    for l in graph.loops().iter().filter(|l| l.from == at || l.to == at) {
        out.push(format!("The map {} is not used: other maps already join these clocks.", pair(l.from, l.to)));
    }
    out
}
