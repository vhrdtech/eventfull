//! When a track's data is, and by which clock (TL-346): the clock it counts, that clock's maps to the others, and
//! what each layer covers, with every hole in it.
//!
//! [TimeFacts::read] opens the runs of the track's layers: call it off the frame. What it gives is owned, and bounded
//! however many layers, clocks or holes the track has ([STRIPS_MAX], [MAPS_MAX], [STRIP_MARKS_MAX], [HOLE_ROWS_MAX]):
//! what a bound leaves out is said, with its count.

mod damage;
mod maps;
mod strips;

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{ClockNames, LaneTrack, Refused, Store, StoreError, Tracks};
use eventfull_time::{Clock, ClockKey, ClockOrigin, FloatSecs, Ratio64, Tick, TickSpan};
use exact_units::Fraction;
use exact_units::format::{Decimals, Field, Held, Value};

pub use maps::{MAPS_MAX, MapFacts, Maps};
pub use strips::{HOLE_ROWS_MAX, HoleCount, HoleRow, STRIP_MARKS_MAX, STRIPS_MAX, Strip, StripMark};

use crate::digits::group_digits;
use crate::exact::Grid;
use crate::inspect::made_from::run_short;
use crate::ruler::{Rung, ladder};
use crate::series::DisplayUnit;
use crate::time_text::{clock_time, duration_on};

/// Marks of an axis no more than this many are kept: enough to read a strip by, few enough for their texts.
const AXIS_MARKS_MAX: usize = 8;
/// The significant digits of a clock's rate.
const RATE_DIGITS: u8 = 6;

/// The clock a track counts, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockFacts {
    /// Its name; its key in hex when it has none. Where runs define the key differently, with the run that is meant,
    /// except for the first.
    pub name: String,
    /// What it is told apart by, as its runs define it.
    pub key: ClockKey,
    /// What it goes by in memory ([ClockNames]): the key, or another where runs define the
    /// key differently.
    pub name_key: ClockKey,
    /// What its tick 0 is.
    pub origin: &'static str,
    /// Its ticks a second: `1 GHz`; `no rate` for a clock that counts places.
    pub rate: String,
    /// The length of a tick: `1 ns`; `1 place` for a clock that counts places.
    pub tick: String,
    /// The shortest step it tells apart, where that is more than a tick.
    pub resolution: Option<String>,
}

impl ClockFacts {
    /// The facts of `clock`, which goes by its name in `names`.
    pub fn of(clock: &Clock, names: &ClockNames) -> Self {
        let tick = duration_on(clock, 1).to_string();
        let resolution = duration_of_resolution(clock);
        Self {
            name: clock_name(names, clock.key(), Some(clock)),
            key: names.key(clock.key()),
            name_key: clock.key(),
            origin: origin_text(clock.origin()),
            rate: clock.ticks_per_second().map_or_else(|| "no rate".to_owned(), rate_text),
            resolution: resolution.filter(|r| *r != tick),
            tick,
        }
    }
}

/// When a track's data is, and by which clock.
#[derive(Debug, Clone, PartialEq)]
pub struct TimeFacts {
    /// The clock it counts.
    pub clock: ClockFacts,
    /// From the first tick a layer covers to the last, open ends held to the data: to its latest end, a series' last
    /// sample lasting one period. None for a track without any.
    pub span: Option<TickSpan>,
    /// [Self::span] in words: `0:00:00.000 to 0:00:45.270`.
    pub covers: String,
    /// How long it is.
    pub length: String,
    /// The clock's maps to other clocks.
    pub maps: Vec<MapFacts>,
    /// Clocks of the project with no map to this one, and those past [MAPS_MAX]; or that there is no other clock.
    pub maps_left: String,
    /// What is wrong with maps of this clock, a sentence each; past a limit their count.
    pub trouble: Vec<String>,
    /// The layers, the newest first.
    pub strips: Vec<Strip>,
    /// Layers past [STRIPS_MAX], the oldest.
    pub strips_left: usize,
    /// Holes of each kind there is, in the order of the kinds.
    pub counts: Vec<HoleCount>,
    /// The holes in order of start; of more than [HOLE_ROWS_MAX], the longest.
    pub holes: Vec<HoleRow>,
    /// The stretches between the layers that no run covers, in a sentence; None where there are none.
    pub bare: Option<String>,
    /// Whether a layer has more damage than was looked at: the first of it is listed.
    pub damage_left: bool,
    /// Ticks to write under the strips, each with its text.
    pub axis: Vec<(Tick, String)>,
}

impl TimeFacts {
    /// The time of the track of `lane` in `tracks`, as `store` has it now: of the layers `tracks` keeps in that lane.
    /// A lane pinned to a run tells of its track, the run's layer among the others.
    ///
    /// No data is read. So damage shows only where a read found it, now or before.
    ///
    /// # Errors
    ///
    /// `tracks` has no such lane, or its layers do not read.
    pub fn read(store: &Store, (tracks, lane): (&Tracks, LaneTrack)) -> Result<Self, StoreError> {
        let unknown = StoreError::Refused(Refused::UnknownTrackId { id: lane.track });
        let Some(facts) = tracks.get(lane) else { return Err(unknown) };
        let timeline = store.timeline_apart(tracks.apart())?;
        // a pinned lane has no layers of its own
        let track = timeline.lane(LaneTrack { run: None, ..lane })?;
        let clocks = Clocks::of(store, tracks, track.layers.iter().map(|l| l.run));
        let Some(clock) = clocks.get(track.clock.unwrap_or(facts.clock)) else {
            return Err(unknown);
        };
        // a run that does not read has layers to tell of all the same
        let described = store.described(facts.run).ok();
        let kind = described.as_ref().and_then(|d| Some(&d.track_by_id(lane.track)?.kind));
        let layers = strips::read(store, (&timeline, &track), (clock, kind))?;
        let maps = Maps::read(tracks.clock_graph(), (&clocks, Some(facts.run)), clock, layers.span);
        Ok(Self {
            clock: ClockFacts::of(clock, &clocks.names),
            covers: layers.span.map_or_else(|| "nothing".to_owned(), |s| span_text(clock, s)),
            length: layers.span.map(|s| length_text(clock, s)).unwrap_or_default(),
            axis: layers.span.map(|s| axis(clock, s)).unwrap_or_default(),
            span: layers.span,
            maps: maps.maps,
            maps_left: maps.left,
            trouble: maps.trouble,
            strips: layers.strips,
            strips_left: layers.left,
            counts: layers.counts,
            holes: layers.holes,
            damage_left: layers.damage_left,
            bare: match layers.bare {
                (0, _) => None,
                (1, ticks) => Some(format!("No run covers a stretch of {}.", duration_on(clock, ticks))),
                (n, ticks) => Some(format!(
                    "No run covers {} stretches, {} together.",
                    group_digits(n as u64),
                    duration_on(clock, ticks)
                )),
            },
        })
    }

    /// The section's fact in the inspector's rail: `45.27 s, no gaps`.
    pub fn fact(&self) -> String {
        if self.span.is_none() {
            return "no data".to_owned();
        }
        format!("{}, {}", self.length, self.holes_text())
    }

    /// The overview's line: `0:00:00.000 to 0:00:45.270, clock "file", 1 ns a tick, no gaps`.
    pub fn line(&self) -> String {
        let c = &self.clock;
        format!("{}, clock \"{}\", {} a tick, {}", self.covers, c.name, c.tick, self.holes_text())
    }

    /// How many holes there are, in words.
    fn holes_text(&self) -> String {
        match self.counts.iter().map(|c| c.count).sum::<usize>() {
            0 if self.bare.is_some() => "parts of it covered by no run".to_owned(),
            0 => "no gaps".to_owned(),
            1 => "1 gap".to_owned(),
            n => format!("{} gaps", group_digits(n as u64)),
        }
    }

    /// The line at the page's foot: what is not known without a read, and what a bound left out.
    pub fn foot(&self) -> String {
        let mut foot = vec!["Damaged data shows here once it has been read.".to_owned()];
        let all: usize = self.counts.iter().map(|c| c.count).sum();
        if all > self.holes.len() {
            foot.push(format!("The table lists the {} longest gaps of {}.", self.holes.len(), group_digits(all as u64)));
        }
        if self.strips_left > 0 {
            let (n, are, their) = match self.strips_left {
                1 => ("1 older layer".to_owned(), "is", "its"),
                n => (format!("{} older layers", group_digits(n as u64)), "are", "their"),
            };
            foot.push(format!("{n} {are} not drawn, and {their} damage is not listed."));
        }
        if self.damage_left {
            let most = group_digits(damage::DAMAGE_MAX as u64);
            foot.push(format!("Of a layer with more than {most} damaged chunks, the first {most} are listed."));
        }
        foot.join(" ")
    }
}

/// The clocks a project's shown runs define, each under its name ([ClockNames]): a key that runs define differently is
/// several of them.
#[derive(Debug, Clone)]
pub struct Clocks {
    by_name: BTreeMap<ClockKey, Clock>,
    names: Arc<ClockNames>,
}

impl Clocks {
    /// Those of `layers`, then of every run a track of `tracks` is shown from.
    pub fn of(store: &Store, tracks: &Tracks, layers: impl Iterator<Item = RunId>) -> Self {
        let mut runs: Vec<RunId> = layers.collect();
        for facts in tracks.facts() {
            if !runs.contains(&facts.run) {
                runs.push(facts.run);
            }
        }
        let names = Arc::clone(tracks.clock_graph().names());
        let mut by_name = BTreeMap::new();
        for run in runs {
            // a run that does not read defines no clock here: its strip says that it does not
            let Ok(described) = store.described(run) else { continue };
            for clock in described.clocks.values() {
                let name = names.name(run, clock.key());
                by_name.entry(name).or_insert_with(|| clock.clone().with_key(name));
            }
        }
        Self { by_name, names }
    }

    /// The clock that goes by `key`; None where no run defines it.
    pub fn get(&self, key: ClockKey) -> Option<&Clock> {
        self.by_name.get(&key)
    }

    /// Every clock, by name.
    pub fn iter(&self) -> impl Iterator<Item = &Clock> {
        self.by_name.values()
    }

    /// What the clock that goes by `key` is called: its key in hex where it has no label, and with its run where the
    /// key alone means the clock of another.
    pub fn name(&self, key: ClockKey) -> String {
        clock_name(&self.names, key, self.get(key))
    }

    /// The names the clocks go by.
    pub fn names(&self) -> &Arc<ClockNames> {
        &self.names
    }
}

/// A clock's name for people, its key in hex when it gives none, and its run where `names` tells it apart by one.
fn clock_name(names: &ClockNames, key: ClockKey, clock: Option<&Clock>) -> String {
    let saved = names.saved(key);
    let name = match clock.map(Clock::label) {
        Some(label) if !label.is_empty() => label.to_owned(),
        _ => format!("clock {:x}", saved.key.0),
    };
    match saved.run {
        Some(run) if names.is_told_apart(key) => format!("{name} of run {}", run_short(run)),
        _ => name,
    }
}

/// What tick 0 of a clock is.
fn origin_text(origin: ClockOrigin) -> &'static str {
    match origin {
        ClockOrigin::Free => "a counter with no known start",
        ClockOrigin::Boot => "the device’s boot",
        ClockOrigin::UnixEpoch => "1970-01-01 00:00:00 UTC",
        ClockOrigin::MediaStart => "the start of the media",
        ClockOrigin::RunStart => "the start of the run",
        ClockOrigin::Epoch => "the end of the epoch before it",
        ClockOrigin::Order => "the first place of its order",
    }
}

/// A clock's ticks a second: "1 GHz", "44.1 kHz".
fn rate_text(ticks_per_second: Ratio64) -> String {
    let (num, den) = ticks_per_second.parts();
    let rate = Value::Exact(Fraction::new(i128::from(num), u128::from(den)));
    let field = Field::still(Decimals::significant(RATE_DIGITS));
    field.show(&mut Held::new(), Some(rate), &DisplayUnit::from("Hz").tree()).to_string()
}

/// The shortest step a clock tells apart; none for a clock that counts places.
fn duration_of_resolution(clock: &Clock) -> Option<String> {
    let resolution = clock.resolution()?.value.to_f64();
    Some(crate::time_text::duration(FloatSecs::of(resolution)).to_string())
}

/// `span` on `clock`: its start and end, or the one end it has.
pub fn span_text(clock: &Clock, span: TickSpan) -> String {
    let at = |t: Tick| clock_time(clock, t, None);
    match (span.start().0, span.end().0) {
        (i64::MIN, i64::MAX) => "the whole track".to_owned(),
        (i64::MIN, _) => format!("until {}", at(span.end())),
        (_, i64::MAX) => format!("since {}", at(span.start())),
        _ => format!("{} to {}", at(span.start()), at(span.end())),
    }
}

/// How long `span` is on `clock`; empty for one with an open end.
pub(in crate::inspect) fn length_text(clock: &Clock, span: TickSpan) -> String {
    if span.start().0 == i64::MIN || span.end().0 == i64::MAX {
        return String::new();
    }
    duration_on(clock, i128::from(span.end().0) - i128::from(span.start().0)).to_string()
}

/// The marks of an axis over `span`, on the finest steps of the ruler's ladder that give at most [AXIS_MARKS_MAX].
fn axis(clock: &Clock, span: TickSpan) -> Vec<(Tick, String)> {
    let Some(grid) = Grid::of(clock) else { return Vec::new() };
    let (from, to) = (grid.tick(span.start()), grid.tick(span.end()));
    let length = grid.between(to, from).get();
    let fits = |r: &Rung| length / r.nominal().get() <= (AXIS_MARKS_MAX - 1) as f64;
    let Some(rung) = ladder(&grid, clock.origin() == ClockOrigin::UnixEpoch).into_iter().find(fits) else {
        return Vec::new();
    };
    let mut marks = Vec::new();
    let mut at = rung.floor(from, grid.tick(Tick(0)), &grid);
    // the first step may lie before the span, and a month's length differs from its mean
    for _ in 0..=AXIS_MARKS_MAX {
        if let Some(t) = grid.tick_at(at).filter(|t| *t >= span.start() && *t <= span.end()) {
            marks.push((t, clock_time(clock, t, Some(rung.nominal())).to_string()));
        }
        at = rung.next(at, &grid);
    }
    marks
}
