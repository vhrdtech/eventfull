//! A clock's maps to the others, in words.

use eventfull_core::RunId;
use eventfull_store::{ClockConflict, ClockGraph, LeftOutWhy, MapFault, MapSource, MapUse, RouteRefused, is_store_clock};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};

use super::{Clocks, group_digits};
use crate::inspect::made_from::run_short;
use crate::time_text::{clock_time, duration_on};

/// The most maps [TimeFacts](super::TimeFacts) lists.
pub const MAPS_MAX: usize = 32;
/// The most sentences on what is wrong with maps, and the most runs one of them names.
const TROUBLE_MAX: (usize, usize) = (16, 3);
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Maps {
    /// Those to other clocks, at most [MAPS_MAX].
    pub maps: Vec<MapFacts>,
    /// The clocks not listed, in a sentence, or that there is no other; empty when all are listed.
    pub left: String,
    /// What is wrong with them, a sentence each.
    pub trouble: Vec<String>,
}

impl Maps {
    /// The maps of `clock` in `graph`, its data over `span`: for the data of run `run`, where one is given.
    pub fn read(graph: &ClockGraph, (clocks, run): (&Clocks, Option<RunId>), clock: &Clock, span: Option<TickSpan>) -> Self {
        let from = clock.key();
        let mut maps = Vec::new();
        let mut trouble = faults(graph, clocks, from);
        let (mut apart, mut past) = (0_usize, 0_usize);
        // a run's file defines the store's own clocks too
        // and no map leads to one that counts the rows of a table
        let other = |k: &ClockKey| *k != from && !is_store_clock(*k) && clocks.get(*k).is_none_or(Clock::counts_time);
        let mut others: Vec<ClockKey> = graph.clocks().chain(clocks.by_name.keys().copied()).filter(other).collect();
        others.sort_unstable();
        others.dedup();
        for to in others {
            let found = run.map_or_else(|| graph.route(from, to), |run| graph.route_for(run, from, to));
            let route = match found {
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
                key: clocks.names.key(to),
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
        let mut left = left.into_iter().flatten().collect::<Vec<_>>().join(" ");
        if maps.is_empty() && left.is_empty() && trouble.is_empty() {
            "The project has no other clock.".clone_into(&mut left);
        }
        Self { maps, left, trouble: cut_trouble(trouble) }
    }
}

fn time_text(clock: Option<&Clock>, t: Tick) -> String {
    clock.map_or_else(|| format!("tick {}", t.0), |c| clock_time(c, t, None).to_string())
}

/// How much faster the target runs than `from` by the slope of each segment, against what their rates say.
fn drift_text(from: &Clock, to: &Clock, segments: &[eventfull_time::MapSegment]) -> String {
    let per_s = |c: &Clock| {
        let (num, den) = c.ticks_per_second()?.parts();
        Some(num as f64 / den as f64)
    };
    // no map leads to a clock that counts places
    let Some((to, from)) = per_s(to).zip(per_s(from)) else {
        return "–".to_owned();
    };
    let nominal = to / from;
    let mut drifts = segments.iter().map(|s| {
        let (num, den) = s.slope().parts();
        (num as f64 / den as f64 / nominal - 1.0) * PPM
    });
    let Some(first) = drifts.next() else { return "–".to_owned() };
    let (lo, hi) = drifts.fold((first, first), |(lo, hi), d| (lo.min(d), hi.max(d)));
    if lo.abs() < DRIFT_MIN_PPM && hi.abs() < DRIFT_MIN_PPM {
        "none".to_owned()
    } else if hi - lo < DRIFT_MIN_PPM {
        format!("{} ppm", signed(lo))
    } else {
        format!("{} to {} ppm", signed(lo), signed(hi))
    }
}

/// A drift with its sign; a zero has none.
fn signed(ppm: f64) -> String {
    let sign = match ppm {
        d if d.abs() < DRIFT_MIN_PPM => "",
        d if d < 0.0 => "−",
        _ => "+",
    };
    format!("{sign}{:.3}", ppm.abs())
}

/// `trouble` with what is past [TROUBLE_MAX] counted in its last sentence.
fn cut_trouble(mut trouble: Vec<String>) -> Vec<String> {
    let more = trouble.len().saturating_sub(TROUBLE_MAX.0);
    trouble.truncate(TROUBLE_MAX.0);
    match more {
        0 => {}
        1 => trouble.push("1 more map is not used or not clear.".to_owned()),
        n => trouble.push(format!("{} more maps are not used or not clear.", group_digits(n as u64))),
    }
    trouble
}

/// The names of the first `runs`, the others counted.
fn run_list(runs: &[RunId]) -> String {
    let named: Vec<String> = runs.iter().take(TROUBLE_MAX.1).map(|r| run_short(*r)).collect();
    match runs.len().saturating_sub(TROUBLE_MAX.1) {
        0 => named.join(", "),
        n => format!("{} and {} more", named.join(", "), group_digits(n as u64)),
    }
}

/// Why a map is not used, after "is not used".
fn fault_text(why: &MapFault) -> String {
    match why {
        MapFault::Map(e) => e.to_string(),
        MapFault::Hole(h) => crate::holes::why_text(&h.why).trim_end_matches('.').to_owned(),
        MapFault::Payload { .. } => "an item of its track does not read as a map".to_owned(),
        MapFault::NoClock => "it names the clock of a run that is gone or no longer defines it".to_owned(),
    }
}

/// Why a module's map is not used, after "is not used".
fn left_out_text(clocks: &Clocks, why: LeftOutWhy) -> String {
    match why {
        LeftOutWhy::Foreign => "a module places only clocks of its own".to_owned(),
        LeftOutWhy::Contested { clock } => format!("modules give different maps of {}", clocks.name(clock)),
        LeftOutWhy::Track { .. } => "a module may not give maps in a track".to_owned(),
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

/// Most clocks of one key told in a line, the others counted: a module may define one in run after run.
const CLOCKS_TOLD_MAX: usize = 8;

/// That runs define one key as several clocks, and how they differ: in what a tick is, else in what tick 0 is.
fn conflict_text(clocks: &Clocks, c: &ClockConflict) -> String {
    let rates_differ = c.clocks.windows(2).any(|w| w.first().map(|s| s.rate) != w.last().map(|s| s.rate));
    let said = c.clocks.iter().take(CLOCKS_TOLD_MAX).map(|s| {
        let runs = run_list(&s.runs);
        // of a clock whose run is not shown, only what the names say is known
        match s.rate.and_then(|rate| rate.to_ratio64()) {
            None if s.rate.is_none() => format!("run {runs} counts places"),
            Some(rate) if rates_differ => format!("run {runs} at {}", super::rate_text(rate)),
            _ => format!("run {runs} from {}", super::origin_text(s.origin)),
        }
    });
    let mut said = said.collect::<Vec<_>>().join(", ");
    if let more @ 1.. = c.clocks.len().saturating_sub(CLOCKS_TOLD_MAX) {
        said = format!("{said} and {} clocks more", group_digits(more as u64));
    }
    format!(
        "Runs define {} differently: {said}. Without a map between them they are not lined up.",
        clocks.name(c.key)
    )
}

/// What is wrong with the clock `at` and the maps that start or end at it.
fn faults(graph: &ClockGraph, clocks: &Clocks, at: ClockKey) -> Vec<String> {
    let mut out = Vec::new();
    let pair = |from: ClockKey, to: ClockKey| format!("from {} to {}", clocks.name(from), clocks.name(to));
    let split = clocks.names.conflicts().iter().filter(|c| c.clocks.iter().any(|said| said.name == at));
    out.extend(split.map(|c| conflict_text(clocks, c)));
    for f in graph.failed().iter().filter(|f| f.from == at || f.to == at) {
        out.push(format!("The map {} is not used: {}.", pair(f.from, f.to), fault_text(&f.why)));
    }
    for c in graph.conflicts().iter().filter(|c| c.from == at || c.to == at) {
        let runs = run_list(&c.runs);
        out.push(format!("Runs give different maps {}: {runs}. Each is read through its own.", pair(c.from, c.to)));
    }
    for l in graph.left_out().iter().filter(|l| l.from == at || l.to == at) {
        let (pair, runs) = (pair(l.from, l.to), run_list(&l.runs));
        out.push(format!("The map {pair} of module run {runs} is not used: {}.", left_out_text(clocks, l.why)));
    }
    for l in graph.loops().iter().filter(|l| l.from == at || l.to == at) {
        out.push(format!("The map {} is not used: other maps already join these clocks.", pair(l.from, l.to)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drift_of_nothing_has_no_sign() {
        assert_eq!([signed(-0.000_1), signed(0.0)], ["0.000", "0.000"]);
        assert_eq!([signed(-5.0), signed(5.0)], ["−5.000", "+5.000"]);
    }

    #[test]
    fn many_troubles_and_runs_are_counted() {
        let many = cut_trouble((0..TROUBLE_MAX.0 + 1_100).map(|k| k.to_string()).collect());
        assert_eq!(many.len(), TROUBLE_MAX.0 + 1);
        let last = many.last().expect("a count");
        assert_eq!(last, &format!("{} more maps are not used or not clear.", group_digits(1_100)));
        assert_eq!(cut_trouble(vec!["one".to_owned()]), ["one"], "nothing to count");

        let run = |k: u8| RunId { record: [k; 16], nonce: 0 };
        let runs: Vec<RunId> = (0..10).map(run).collect();
        assert!(run_list(&runs).ends_with(" and 7 more"), "{}", run_list(&runs));
        assert_eq!(run_list(&[run(0), run(1)]), format!("{}, {}", run_short(run(0)), run_short(run(1))));
    }

    #[test]
    fn a_fault_is_told_in_words() {
        let why = shrink_wrap::Error::OutOfBoundsReadU4;
        let text = fault_text(&MapFault::Payload { start: Tick(5), why });
        assert_eq!(text, "an item of its track does not read as a map");
    }
}
