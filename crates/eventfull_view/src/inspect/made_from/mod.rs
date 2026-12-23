//! How a track came to be (TL-344): the chain of producers and tracks it was made from, what its producer was set to,
//! what that read and what it wrote.
//!
//! All of it comes from the run records of the project ([RunRecordOwned]): a producer nobody has heard of shows as
//! any other. A run's settings read back by the type its file saves ([Settings::Read]), names, texts and units
//! included. What the file does not hold is said ([MadeFrom::foot]), never guessed.
//!
//! [MadeFrom::read] opens every run of the chain and counts its items: call it off the frame. What it gives is
//! owned, for a page to draw without the store.

mod chain;
mod settings;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use eventfull_core::{ClockSpan, RunId, RunRecordOwned, TrackId, TrackReadOwned};
use eventfull_store::layout::run_name;
use eventfull_store::{
    Claim, Described, LaneTrack, Missing, Refused, RunRefused, Stale, Store, StoreError, StoreSnapshot, Timeline, TrackShape, Tracks,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{TrackDefOwned, TrackKindOwned};

pub use chain::{BoxKind, CHAIN_BOXES_MAX, Chain, ChainBox, ChainLine};
pub use settings::{SettingRow, Settings};

use crate::decode::Decoders;
use crate::digits::group_digits;
use crate::holes::missing_text;
use crate::inspect::time::span_text;
use crate::status::StaleWhy;

/// Digits of a run's id its short name keeps.
const RUN_SHORT_DIGITS: usize = 8;

/// The first digits of `run`'s id in hex: enough to tell a project's runs apart.
pub fn run_short(run: RunId) -> String {
    let mut name = run_name(&run);
    name.truncate(RUN_SHORT_DIGITS);
    name
}

/// How much a run holds of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Amount {
    /// Items of an events track.
    Items(u64),
    /// Samples of a series.
    Samples(u64),
    /// Cells of a grid.
    Cells {
        /// Its time steps.
        steps: u64,
        /// The extent of each of its axes beside time.
        across: Vec<u32>,
    },
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |f: &mut fmt::Formatter<'_>, n: u64, one: &str| {
            let s = if n == 1 { "" } else { "s" };
            write!(f, "{} {one}{s}", group_digits(n))
        };
        match self {
            Self::Items(n) => count(f, *n, "item"),
            Self::Samples(n) => count(f, *n, "sample"),
            Self::Cells { steps, across } => {
                f.write_str(&group_digits(*steps))?;
                for n in across {
                    write!(f, " × {}", group_digits(u64::from(*n)))?;
                }
                f.write_str(" cells")
            }
        }
    }
}

/// Who wrote a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Maker {
    /// The run it wrote.
    pub run: RunId,
    /// Its name, as it gave it.
    pub name: String,
    /// The version of its crate.
    pub version: String,
    /// The commit of its build; None when the run does not say.
    pub commit: Option<String>,
}

impl Maker {
    fn of(run: RunId, record: &RunRecordOwned) -> Self {
        let p = &record.producer;
        let v = &p.version.version;
        Self {
            run,
            name: p.id.clone(),
            version: format!("{}.{}.{}", v.major.0, v.minor.0, v.patch.0),
            commit: (!p.git_sha.is_empty()).then(|| p.git_sha.clone()),
        }
    }
}

/// Why a track a run read can not be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// Its run gives nothing.
    Run(Missing),
    /// The record names a run by an id this many runs claim.
    Ambiguous(usize),
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(m) => write!(f, "The run {}.", missing_text(*m)),
            Self::Ambiguous(n) => write!(f, "{n} runs claim the id it was read by."),
        }
    }
}

impl Lost {
    /// Why in few words, for a box: `not in the project`.
    pub fn short(self) -> String {
        match self {
            Self::Run(Missing::Gone) => "not in the project".to_owned(),
            Self::Run(m) => format!("its run {}", missing_text(m)),
            Self::Ambiguous(n) => format!("{} runs claim its id", group_digits(n as u64)),
        }
    }
}

/// A track of a run, as the chain and the tables name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackAt {
    /// The run that holds it.
    pub run: RunId,
    /// The track.
    pub track: TrackId,
    /// Its name for people; its id in hex when nothing names it.
    pub name: String,
    /// How its items are stored; None where that is not known.
    pub shape: Option<TrackShape>,
    /// How much the run holds of it; None where that does not read.
    pub amount: Option<Amount>,
    /// The lane an inspector opens for it; None when the project shows no such track.
    pub opens: Option<LaneTrack>,
    /// Whether that lane shows this run, not another one the track is shown from now.
    pub is_shown: bool,
    /// Why its run gives nothing.
    pub lost: Option<Lost>,
}

/// One track a run read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// The track read, in the run it was read from.
    pub from: TrackAt,
    /// The part read, on the track's clock; None for all of it.
    pub part: Option<String>,
    /// How it changed since; None while it is what was read, or where the project does not tell.
    pub stale: Option<StaleWhy>,
}

impl Input {
    /// The part read, in words.
    pub fn part_text(&self) -> &str {
        self.part.as_deref().unwrap_or("all of it")
    }
}

/// How a track came to be.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeFrom {
    /// The producers and tracks before it, beside it and after it.
    pub chain: Chain,
    /// Who wrote it.
    pub maker: Maker,
    /// What its producer was set to.
    pub settings: Settings,
    /// What its producer read, in the order of the record.
    pub inputs: Vec<Input>,
    /// The track itself, in the run it is shown from.
    pub wrote: TrackAt,
    /// The tracks made from it, of those that read it from the run it is shown from.
    pub readers: usize,
}

impl MadeFrom {
    /// How the track of `lane` in `tracks` came to be, as the runs of `store` say now; `decoders` write the settings'
    /// values. It is told of the run the lane is pinned to, else of the one it is shown from.
    ///
    /// # Errors
    ///
    /// `tracks` has no such lane, or its run does not read.
    pub fn read(store: &Store, (tracks, lane): (&Tracks, LaneTrack), decoders: &Decoders) -> Result<Self, StoreError> {
        let facts = tracks.get(lane).ok_or(StoreError::Refused(Refused::UnknownTrackId { id: lane.track }))?;
        let mut runs = Runs::new(store, tracks)?;
        let run = lane.run.unwrap_or(facts.run);
        let known = runs.known(run).ok_or(StoreError::Runs(RunRefused::Unreadable { run }))?;
        let wrote = TrackAt {
            opens: Some(lane),
            is_shown: true,
            ..runs.track(run, lane.track, None)
        };
        let inputs = runs.inputs(run, lane.track);
        let derived = Derived::of(&runs);
        Ok(Self {
            chain: chain::build(&mut runs, &derived, &wrote),
            maker: Maker::of(run, &known.record),
            settings: Settings::read(&known.record, &known.described, decoders),
            inputs,
            readers: derived.from((run, lane.track)).filter(|(_, t)| *t != lane.track).count(),
            wrote,
        })
    }

    /// The section's fact in the inspector's rail: `1 input`, `no input, 2 readers`.
    pub fn fact(&self) -> String {
        let count = |n: usize, one: &str| match n {
            0 => format!("no {one}"),
            1 => format!("1 {one}"),
            n => format!("{} {one}s", group_digits(n as u64)),
        };
        if self.inputs.is_empty() && self.readers > 0 {
            format!("{}, {}", count(0, "input"), count(self.readers, "reader"))
        } else {
            count(self.inputs.len(), "input")
        }
    }

    /// The line at the page's foot: what the file does not hold.
    pub fn foot(&self) -> String {
        let mut lacks = Vec::new();
        if self.maker.commit.is_none() {
            lacks.push("the producer’s commit");
        }
        match self.settings {
            Settings::None => lacks.push("any settings"),
            Settings::Unknown { typed: false, .. } => lacks.push("a type its settings read by"),
            Settings::Unknown { typed: true, .. } | Settings::Read { .. } => {}
        }
        let missing = |i: &Input| matches!(i.from.lost, Some(Lost::Run(Missing::Gone | Missing::NoTrack)));
        if self.inputs.iter().any(missing) {
            lacks.push("every track it read");
        }
        let when = "when it ran";
        if lacks.is_empty() {
            format!("Not in the file: {when}.")
        } else {
            format!("Not in the file: {}, and {when}.", lacks.join(", "))
        }
    }
}

/// What the store keeps of a run.
#[derive(Debug, Clone)]
struct Known {
    record: Arc<RunRecordOwned>,
    described: Arc<Described>,
}

/// The runs a page reads, each opened once.
struct Runs<'a> {
    store: &'a Store,
    /// With no project kept apart: an input is looked up by its track alone
    timeline: Timeline,
    tracks: &'a Tracks,
    /// The runs being written, whose last items are not in the file yet
    snapshot: StoreSnapshot,
    known: BTreeMap<RunId, Option<Known>>,
}

impl<'a> Runs<'a> {
    fn new(store: &'a Store, tracks: &'a Tracks) -> Result<Self, StoreError> {
        Ok(Self {
            store,
            timeline: store.timeline()?,
            tracks,
            snapshot: store.snapshot()?,
            known: BTreeMap::new(),
        })
    }

    /// The record and definitions of `run`; None where they do not read.
    fn known(&mut self, run: RunId) -> Option<Known> {
        let store = self.store;
        self.known
            .entry(run)
            .or_insert_with(|| {
                Some(Known {
                    record: Arc::new(store.run_record(run).ok()?),
                    described: store.described(run).ok()?,
                })
            })
            .clone()
    }

    /// Track `track` of `run`; one already `lost` is only named.
    fn track(&mut self, run: RunId, track: TrackId, lost: Option<Lost>) -> TrackAt {
        // a track of a project kept apart: its part shown from this run, else its first
        let tracks = self.tracks;
        let facts = tracks.parts(track).find(|f| f.run == run).or_else(|| tracks.parts(track).next());
        let mut at = TrackAt {
            run,
            track,
            name: facts.map_or_else(|| format!("{:016x}", track.0), |f| f.display.clone()),
            shape: facts.map(|f| f.kind),
            amount: None,
            opens: facts.map(eventfull_store::TrackFacts::lane),
            is_shown: facts.is_some_and(|f| f.run == run),
            lost,
        };
        if at.lost.is_some() {
            return at;
        }
        let Some(known) = self.known(run) else {
            at.lost = Some(Lost::Run(Missing::Unreadable));
            return at;
        };
        let Some(def) = known.described.track_by_id(track) else {
            at.lost = Some(Lost::Run(Missing::NoTrack));
            return at;
        };
        if facts.is_none() && !def.label.is_empty() {
            at.name.clone_from(&def.label);
        }
        at.shape = TrackShape::of(&def.kind);
        at.amount = self.amount(run, track, def);
        at
    }

    /// How much `run` holds of `track`, defined by `def`; None where its chain does not read.
    fn amount(&self, id: RunId, track: TrackId, def: &TrackDefOwned) -> Option<Amount> {
        match &def.kind {
            TrackKindOwned::Events(_) => {
                if let Some(live) = self.snapshot.runs.get(&id).and_then(|r| r.tracks.get(&track)) {
                    return Some(Amount::Items(live.len()));
                }
                let run = self.store.read_run(id).ok()?;
                Some(Amount::Items(run.chain_of(track).event_reads(track).ok()?.len()))
            }
            TrackKindOwned::Series(g) if g.axes.is_empty() => {
                let run = self.store.read_run(id).ok()?;
                let (timeline, _damage) = run.chain_of(track).series_timeline(track).ok()?;
                let samples = timeline.stretches().iter().map(|s| s.end_item.get() - s.first_item.get());
                let end = timeline.stretches().last().map_or(0, |s| s.end_item.get());
                Some(Amount::Samples(samples.sum::<u64>() + self.open_past(id, track, end)))
            }
            TrackKindOwned::Series(g) => {
                let run = self.store.read_run(id).ok()?;
                let steps = run.chain_of(track).grid_index(track).ok()?.items();
                Some(Amount::Cells {
                    steps: steps.end - steps.start + self.open_past(id, track, steps.end),
                    across: g.axes.iter().map(|a| a.extent.0).collect(),
                })
            }
            TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => None,
        }
    }

    /// The samples of series `track` that `run` holds in memory only, past `end`, where its chain ends: the chain may
    /// have taken some of them since the snapshot.
    fn open_past(&self, run: RunId, track: TrackId, end: u64) -> u64 {
        let open = self.snapshot.runs.get(&run).and_then(|r| r.series.get(&track));
        open.map_or(0, |o| o.samples().end.saturating_sub(o.samples().start.max(end)))
    }

    /// What `run`, whose track `wrote` is looked at, read: none for a run that does not read.
    fn inputs(&mut self, run: RunId, wrote: TrackId) -> Vec<Input> {
        let Some(known) = self.known(run) else { return Vec::new() };
        // a track without layers has nothing that could have changed under it
        let stale = self.timeline.stale(wrote).unwrap_or_default();
        let mut out = Vec::new();
        for input in &known.record.inputs {
            for read in &input.tracks {
                let track = read.identity.id();
                let (of, lost) = self.resolve(input.run);
                let from = self.track(of, track, lost);
                let why = stale.iter().filter(|s| s.run == run && s.track == track && (s.input == input.run || s.input == of));
                let why = why.map(|s| &s.why).find(|why| changed(why, read.range.as_ref()));
                out.push(Input { part: self.part(of, read), from, stale: why.map(StaleWhy::from) });
            }
        }
        out
    }

    /// The run of the project a record names as `named`, and why it gives nothing.
    fn resolve(&self, named: RunId) -> (RunId, Option<Lost>) {
        match self.store.claim(named) {
            Ok(Claim::Run(run)) => {
                let gone = self.store.run_state(run).is_none_or(|s| s.removed);
                (run, gone.then_some(Lost::Run(Missing::Gone)))
            }
            Ok(Claim::None) => (named, Some(Lost::Run(Missing::Gone))),
            Ok(Claim::Ambiguous { count, .. }) => (named, Some(Lost::Ambiguous(count))),
            Err(_) => (named, Some(Lost::Run(Missing::Unreadable))),
        }
    }

    /// The part of its track `read` names, on the clock it counts; None for all of it.
    fn part(&mut self, run: RunId, read: &TrackReadOwned) -> Option<String> {
        let range = read.range?;
        let known = self.known(run);
        let clock = known.as_ref().and_then(|k| k.described.clocks.values().find(|c| c.key() == range.clock));
        Some(match clock {
            Some(c) => span_text(c, range.span),
            None => ticks_text(range.span),
        })
    }
}

/// Whether `why`, said of a track that a run read, holds for its read of `range`: a run may read a track in parts, and
/// only some of them changed.
fn changed(why: &Stale, range: Option<&ClockSpan>) -> bool {
    match why {
        Stale::NoPointer => true,
        Stale::Grew | Stale::RangeUnknown => range.is_none(),
        Stale::OtherClock { clock } => range.is_some_and(|r| r.clock != *clock),
        Stale::Replaced(parts) => range.is_none_or(|r| parts.iter().any(|p| p.span.intersect(r.span).is_some_and(|s| !s.is_instant()))),
    }
}

/// `span` in the ticks of a clock no file describes.
fn ticks_text(span: TickSpan) -> String {
    let tick = |t: Tick| format!("{}{}", if t.0 < 0 { "−" } else { "" }, group_digits(t.0.unsigned_abs()));
    match (span.start().0, span.end().0) {
        (i64::MIN, i64::MAX) => "the whole track".to_owned(),
        (i64::MIN, _) => format!("until tick {}", tick(span.end())),
        (_, i64::MAX) => format!("since tick {}", tick(span.start())),
        _ => format!("ticks {} to {}", tick(span.start()), tick(span.end())),
    }
}

/// Which shown tracks were made from which, by the records of the runs they are shown from.
struct Derived {
    /// Each input, a track of a run, with the runs that read it and the track each wrote
    by_input: BTreeMap<(RunId, TrackId), Vec<(RunId, TrackId)>>,
}

impl Derived {
    fn of(runs: &Runs<'_>) -> Self {
        let mut inputs: BTreeMap<RunId, Vec<(RunId, TrackId)>> = BTreeMap::new();
        let mut by_input: BTreeMap<(RunId, TrackId), Vec<(RunId, TrackId)>> = BTreeMap::new();
        for facts in runs.tracks.facts() {
            let read = inputs.entry(facts.run).or_insert_with(|| {
                // a run whose record does not read says nothing of its inputs
                let record = runs.store.run_record(facts.run).ok();
                let read = record.iter().flat_map(|r| &r.inputs).flat_map(|i| {
                    let (of, _) = runs.resolve(i.run);
                    i.tracks.iter().map(move |t| (of, t.identity.id()))
                });
                read.collect()
            });
            for input in read {
                let made = by_input.entry(*input).or_default();
                if !made.contains(&(facts.run, facts.id)) {
                    made.push((facts.run, facts.id));
                }
            }
        }
        Self { by_input }
    }

    /// The tracks made from `input`, a track of a run, each with its run.
    fn from(&self, input: (RunId, TrackId)) -> impl Iterator<Item = (RunId, TrackId)> + '_ {
        self.by_input.get(&input).into_iter().flatten().copied()
    }
}

#[cfg(test)]
mod tests {
    use eventfull_store::Covered;
    use eventfull_time::ClockKey;

    use super::*;

    #[test]
    fn a_lost_input_says_what_is_so() {
        assert_eq!(Lost::Run(Missing::Gone).short(), "not in the project");
        assert_eq!(Lost::Run(Missing::Unreadable).short(), "its run does not read", "it is in the project");
        assert_eq!(Lost::Ambiguous(2).short(), "2 runs claim its id");
    }

    fn span(from: i64, to: i64) -> TickSpan {
        TickSpan::new(Tick(from), Tick(to)).expect("ordered")
    }

    #[test]
    fn a_span_in_ticks_is_grouped_and_says_its_open_ends() {
        assert_eq!(ticks_text(span(-5, 1_000)), format!("ticks −5 to {}", group_digits(1_000)));
        assert_eq!(ticks_text(span(i64::MIN, 7)), "until tick 7");
        assert_eq!(ticks_text(span(7, i64::MAX)), "since tick 7");
        assert_eq!(ticks_text(span(i64::MIN, i64::MAX)), "the whole track");
    }

    #[test]
    fn only_the_part_that_changed_is_stale() {
        let clock = ClockKey(1);
        let read = |from, to| ClockSpan { clock, span: span(from, to) };
        let why = Stale::Replaced(vec![Covered { span: span(15, 20), owner: None }]);
        assert!(!changed(&why, Some(&read(0, 10))), "before what changed");
        assert!(changed(&why, Some(&read(10, 20))) && changed(&why, None));
        assert!(
            changed(&Stale::Grew, None) && !changed(&Stale::Grew, Some(&read(0, 10))),
            "a range read does not grow"
        );
        let other = Stale::OtherClock { clock: ClockKey(2) };
        assert!(changed(&other, Some(&read(0, 10))) && !changed(&other, None));
    }
}
