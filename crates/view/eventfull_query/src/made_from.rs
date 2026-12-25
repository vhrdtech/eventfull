//! What a result was made from, its settings, and whether it is stale and why.

use eventfull_core::{InputReadOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::{Stale, StaleInput};
use eventfull_time::{ClockKey, ClockSpan};
use eventfull_view::inspect::made_from::{Maker as ViewMaker, Settings};
use eventfull_view::inspect::time::Clocks;
use eventfull_view::status::{StaleCause, StaleWhy};
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::layers::{CoverRow, state_text};
use crate::names::{RunName, TrackName, track_name};
use crate::page::{Rows, page};
use crate::question::Answer;
use crate::range::Span;
use crate::source::{Makers, Project, Tape, View};
use crate::text;

/// The most replaced stretches told of one input.
const REPLACED_MAX: usize = 20;
/// The most settings listed.
const SETTINGS_MAX: usize = 500;

/// Which result, or none for every stale one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MadeFromArgs {
    /// The result's track.
    pub track: Option<String>,
    /// The run that made it.
    pub run: Option<String>,
    /// The most rows.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// The answer to the question `made-from` of one result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MadeFromAnswer {
    /// The result; none when only a run was asked for.
    pub track: Option<TrackName>,
    /// The run that made it.
    pub run: RunName,
    /// The program that made it.
    pub maker: Maker,
    /// Whether it is stale; none for a run its tracks do not show any more, and for a single tape, which does not tell.
    pub stale: Option<bool>,
    /// What it read, in the order of its record.
    pub inputs: Rows<InputRow>,
    /// What its program was set to.
    pub settings: SettingsText,
}

/// The program that wrote a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Maker {
    /// Its name.
    pub name: String,
    /// The version of its crate.
    pub version: String,
    /// The commit of its build; none when the run does not say.
    pub commit: Option<String>,
}

impl Maker {
    pub(crate) fn of(run: RunId, record: &RunRecordOwned) -> Self {
        let maker = ViewMaker::of(run, record);
        Self {
            name: text::name(&maker.name),
            version: maker.version,
            commit: maker.commit.map(|c| text::name(&c)),
        }
    }
}

/// A program's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingsText {
    /// The type's name; empty where the run saved none.
    pub name: String,
    /// Why they do not read; none where they do or there are none.
    pub unread: Option<String>,
    /// The fields in order, those inside another after it.
    pub rows: Vec<SettingRow>,
    /// Fields not listed.
    pub left: u64,
}

/// A field of a program's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingRow {
    /// Its name, after those of the fields it is in: `level.on`.
    pub name: String,
    /// Its value.
    pub value: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// What it is for; empty where its definition does not say.
    pub about: String,
}

/// A track a run read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InputRow {
    /// The run it was read from.
    pub run: RunName,
    /// The track.
    pub track: TrackName,
    /// The part read, on the clock it was read on; none for all of it.
    pub part: Option<Span>,
    /// The clock the part was read on; none where the record names no part.
    pub read_on: Option<String>,
    /// The clock the track is on now; none where the project shows no such track.
    pub now_on: Option<String>,
    /// How it changed since; none while it is what was read, and for a single tape, which does not tell.
    pub stale: Option<StaleText>,
}

/// Why an input is not what was read any more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaleText {
    /// `replaced`, `not-shown`, `other-clock`, `grew` or `not-known`.
    pub kind: &'static str,
    /// In a sentence.
    pub why: String,
    /// The stretches replaced, on the track's clock, with what owns them now.
    pub replaced: Vec<CoverRow>,
    /// Replaced stretches not listed.
    pub replaced_left: u64,
}

/// The answer to the question `made-from` without a track: every stale input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaleAnswer {
    /// The stale inputs, by result.
    pub stale: Rows<StaleRow>,
}

/// A result and one input of it that changed since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaleRow {
    /// The result.
    pub track: TrackName,
    /// The run that made it.
    pub run: RunName,
    /// The program that made it.
    pub maker: String,
    /// The input.
    pub input: InputRow,
}

/// A track a run's record says it read.
struct Read {
    run: RunId,
    track: TrackId,
    range: Option<ClockSpan>,
}

/// What `record` says its run read, in its order; an input naming no track (a backfill run's own run) is none.
fn inputs(record: &RunRecordOwned) -> Vec<Read> {
    let of = |i: &InputReadOwned| {
        let run = i.run;
        let tracks: Vec<Read> = i.tracks.iter().map(|t| Read { run, track: t.identity.id(), range: t.range }).collect();
        tracks
    };
    record.inputs.iter().flat_map(of).collect()
}

pub(crate) fn answer(view: &View<'_>, args: &MadeFromArgs) -> Result<Answer, QueryError> {
    let at = (args.limit, args.cursor.as_deref());
    let (track, run) = match (&args.track, &args.run) {
        (None, None) => return stale(view.project("made-from")?, at).map(Answer::Stale),
        (Some(track), run) => {
            let chosen = view.track(track, run.as_deref())?;
            (Some((chosen.id, chosen.name)), chosen.run)
        }
        (None, Some(run)) => (None, view.runs().find(run)?),
    };
    let record = view.record(run)?;
    let read = inputs(&record);
    let (inputs, is_stale) = match view {
        View::Project(p) => {
            let looked = match &track {
                Some((id, _)) => vec![*id],
                None => p.tracks_of(run)?.into_iter().map(|t| t.0).collect(),
            };
            let changed = changed(p, &looked, run)?;
            let clocks = p.clocks();
            let why = |i: &Read| changed.iter().flatten().find(|s| s.input == i.run && s.track == i.track);
            let rows = page(&read, at, |i| Ok(input_row(p, &clocks, i, why(i).map(|s| &s.why))))?;
            (rows, changed.as_ref().map(|c| !c.is_empty()))
        }
        View::Tape(t) => (page(&read, at, |i| Ok(tape_input(t, i)))?, None),
    };
    let described = view.described(run)?;
    Ok(Answer::MadeFrom(MadeFromAnswer {
        track: track.map(|t| t.1),
        run: view.runs().of(run),
        maker: Maker::of(run, &record),
        stale: is_stale,
        inputs,
        settings: settings(&Settings::read(&record, &described, view.decoders())),
    }))
}

/// The inputs of `run` that changed since, as its tracks `looked` tell; none where none of them shows the run.
fn changed(project: &Project<'_>, looked: &[TrackId], run: RunId) -> Result<Option<Vec<StaleInput>>, QueryError> {
    for track in looked {
        // the store tells of the runs a track shows alone, and of each all it read
        if project.facts(*track).is_some() && project.timeline.track(*track)?.current().contains(&run) {
            let mut all = project.timeline.stale(*track)?;
            all.retain(|s| s.run == run);
            return Ok(Some(all));
        }
    }
    Ok(None)
}

/// Every stale input of the project.
fn stale(project: &Project<'_>, at: (Option<u32>, Option<&str>)) -> Result<StaleAnswer, QueryError> {
    let mut found: Vec<(TrackId, StaleInput)> = Vec::new();
    for facts in project.tracks.facts() {
        found.extend(project.timeline.stale(facts.id)?.into_iter().map(|s| (facts.id, s)));
    }
    let (mut makers, clocks) = (Makers::default(), project.clocks());
    let stale = page(&found, at, |(result, s)| {
        let record = project.store.run_record(s.run)?;
        let read = inputs(&record).into_iter().find(|i| i.run == s.input && i.track == s.track);
        let read = read.unwrap_or(Read { run: s.input, track: s.track, range: None });
        Ok(StaleRow {
            track: project.name(*result),
            run: project.runs.of(s.run),
            maker: makers.of(project, s.run),
            input: input_row(project, &clocks, &read, Some(&s.why)),
        })
    })?;
    Ok(StaleAnswer { stale })
}

fn input_row(project: &Project<'_>, clocks: &Clocks, read: &Read, why: Option<&Stale>) -> InputRow {
    let shown = project.facts(read.track);
    let track = track_name(read.track, shown.map_or("", |f| &f.display));
    // what is recorded names the clock by its key, as the run read defines it
    let range = read.range.map(|r| clocks.names().span(read.run, r));
    let read_on = range.map(|r| clocks.name(r.clock));
    let now_on = shown.map(|f| clocks.name(f.clock));
    let now = shown.map(|f| f.clock);
    InputRow {
        run: project.runs.of(read.run),
        part: range.map(|r| Span::of(clocks.get(r.clock), r.span)),
        stale: why.map(|why| {
            stale_text(
                project,
                (clocks, now),
                why,
                &InputNames {
                    track: &track.name,
                    read_on: read_on.as_deref(),
                    now_on: now_on.as_deref(),
                },
            )
        }),
        read_on: read_on.map(|n| text::name(&n)),
        now_on: now_on.map(|n| text::name(&n)),
        track,
    }
}

/// What a stale input is called in a sentence.
struct InputNames<'a> {
    track: &'a str,
    read_on: Option<&'a str>,
    now_on: Option<&'a str>,
}

fn stale_text(project: &Project<'_>, (clocks, now): (&Clocks, Option<ClockKey>), why: &Stale, names: &InputNames<'_>) -> StaleText {
    let kind = match why {
        Stale::Replaced(_) => "replaced",
        Stale::NoPointer => "not-shown",
        Stale::OtherClock { .. } => "other-clock",
        Stale::Grew => "grew",
        Stale::RangeUnknown => "not-known",
    };
    let mut said = StaleCause { name: names.track.to_owned(), why: StaleWhy::from(why) }.to_string();
    if let (Stale::OtherClock { .. }, Some(read_on), Some(now_on)) = (why, names.read_on, names.now_on) {
        said = format!("{said}: it was read on {read_on} and is on {now_on} now");
    }
    let replaced: &[_] = if let Stale::Replaced(spans) = why { spans } else { &[] };
    let clock = now.and_then(|key| clocks.get(key));
    StaleText {
        kind,
        why: text::line(&said),
        replaced_left: replaced.len().saturating_sub(REPLACED_MAX) as u64,
        replaced: replaced
            .iter()
            .take(REPLACED_MAX)
            .map(|c| CoverRow {
                span: Span::of(clock, c.span),
                run: c.owner.map(|o| project.runs.of(o.run)),
                state: c.owner.map_or_else(|| "no run".to_owned(), |o| state_text(o.state)),
            })
            .collect(),
    }
}

/// An input as the tape alone tells it.
fn tape_input(tape: &Tape<'_>, read: &Read) -> InputRow {
    let clock = read.range.map(|r| r.clock);
    let known = clock.and_then(|key| tape.described.clocks.values().find(|c| c.key() == key));
    InputRow {
        run: tape.runs.of(read.run),
        track: track_name(read.track, ""),
        part: read.range.map(|r| Span::of(known, r.span)),
        read_on: clock.map(|key| known.map_or_else(|| crate::clocks::key(key), |c| text::name(c.label()))),
        now_on: None,
        stale: None,
    }
}

pub(crate) fn settings(read: &Settings) -> SettingsText {
    let none = SettingsText { name: String::new(), unread: None, rows: Vec::new(), left: 0 };
    match read {
        Settings::None => none,
        Settings::Unknown { name, why, .. } => SettingsText { name: text::name(name), unread: Some(text::line(why)), ..none },
        Settings::Read { name, rows, .. } => SettingsText {
            name: text::name(name),
            unread: None,
            left: rows.len().saturating_sub(SETTINGS_MAX) as u64,
            rows: rows
                .iter()
                .take(SETTINGS_MAX)
                .map(|r| SettingRow {
                    name: text::name(&r.name),
                    value: text::line(&r.value),
                    unit: text::name(&r.unit),
                    about: text::line(&r.doc),
                })
                .collect(),
        },
    }
}
