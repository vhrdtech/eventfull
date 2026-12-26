//! What a file will be: its columns, its runs and what it says of them.

use core::iter::once;
use std::collections::HashSet;
use std::sync::Arc;

use arrow_schema::{DataType, Field, Metadata, Schema, SchemaRef};
use eventfull_export_module::api::{
    ChannelOwned, FactOwned, LossOwned, Place, RequestOwned, ScalarOwned, ShapeOwned, Stored, TrackOwned, sentence,
};
use eventfull_export_module::settings::{OriginSettings, read};
use eventfull_export_module::text::Wording;
use eventfull_export_module::{Result, losses, unfit};
use serde_json::{Value, json};

use crate::table::{self, Column};
use crate::times::Times;
use crate::{RUN_FACT, samples, told, unlike};

/// The column of the run's number.
pub(crate) const RUN: &str = "run";
/// The column of the frame's number.
pub(crate) const FRAME: &str = "frame";
/// Before the name of a field or channel that a column of the format has too.
const FIELD: &str = "field.";

/// A file to write.
pub(crate) struct Plan {
    pub(crate) schema: SchemaRef,
    /// The runs, in the order of the request's tracks.
    pub(crate) runs: Vec<Run>,
}

/// One run: a track of the request.
pub(crate) struct Run {
    pub(crate) times: Times,
    pub(crate) holds: Holds,
}

/// What a run holds.
pub(crate) enum Holds {
    /// Samples of so many channels.
    Samples { channels: usize, stored: Stored },
    /// Rows of cells.
    Rows(Vec<Column>),
}

impl Plan {
    pub(crate) fn of(request: &RequestOwned) -> Result<Self> {
        let origin: OriginSettings = read(request)?;
        let first = request.tracks.first().ok_or_else(|| unfit(Place::Export, "There is no track to write."))?;
        let fields = fields(first, 0)?;
        for (n, track) in (0_u16..).zip(&request.tracks).skip(1) {
            alike((first, &fields), track, n)?;
        }
        let runs = (0_u16..).zip(&request.tracks).map(|(n, track)| run(track, n)).collect::<Result<_>>()?;
        let schema = Schema::new(fields).with_metadata(metadata(request, first, origin.facts));
        Ok(Self { schema: Arc::new(schema), runs })
    }

    /// What the file will not hold exactly. Samples are held as they are.
    pub(crate) fn losses(&self) -> Vec<LossOwned> {
        // all runs have the columns of the first
        let Some(Run { holds: Holds::Rows(columns), .. }) = self.runs.first() else {
            return Vec::new();
        };
        let is_rounded = self.runs.iter().any(|run| !run.times.is_exact());
        let rounded = is_rounded.then(|| losses::time_rounded(Place::Export));
        rounded.into_iter().chain(table::losses(columns)).collect()
    }

    /// The columns with their types, for the person to see before: cut where the names are long.
    pub(crate) fn about(&self) -> Vec<FactOwned> {
        let said = |name: &str, value| FactOwned { name: name.to_owned(), value, unit: String::new() };
        let kinds: Vec<String> = self
            .schema
            .fields()
            .iter()
            .take(COLUMNS_TOLD_MAX)
            .map(|field| format!("{} {}", field.name(), field.data_type()))
            .collect();
        let count = |n: usize| ScalarOwned::Int(n as i128);
        vec![
            said("Runs", count(self.runs.len())),
            said("Columns", count(self.schema.fields().len())),
            said("Types", ScalarOwned::Text(sentence(&kinds.join(", ")))),
        ]
    }
}

/// The most columns named before the export.
const COLUMNS_TOLD_MAX: usize = 32;

/// Refuses track `n` where it cannot stand under the columns `fields` of `first`.
fn alike((first, fields): (&TrackOwned, &[Field]), track: &TrackOwned, n: u16) -> Result<()> {
    if let (ShapeOwned::Samples { rate, .. }, ShapeOwned::Samples { rate: own, .. }) = (&first.shape, &track.shape)
        && u128::from(rate.num) * u128::from(own.den) != u128::from(own.num) * u128::from(rate.den)
    {
        return Err(unlike(n, "another sample rate"));
    }
    if self::fields(track, n)? != fields {
        return Err(unlike(n, "other channels, fields, types, units or scales"));
    }
    Ok(())
}

/// The columns of `track`, number `n`.
fn fields(track: &TrackOwned, n: u16) -> Result<Vec<Field>> {
    let own = |name: &str, kind, about: &str| described(name, kind, ("", about));
    let run = own(RUN, DataType::UInt16, "The number of the run in eventfull.runs, from 0.");
    match &track.shape {
        ShapeOwned::Samples { channels, stored, .. } => {
            let frame = own(
                FRAME,
                DataType::UInt64,
                "Counts from the first frame of the run in this file, those not recorded too.",
            );
            let kind =
                samples::type_of(*stored).ok_or_else(|| unfit(Place::Track(n), "The module is too old for this type of samples."))?;
            let mut names = Names::new(&[RUN, FRAME]);
            let channel = |channel: &ChannelOwned| {
                let field = described(&names.free(&channel.name), kind.clone(), (&channel.unit, &channel.description));
                scaled(field, channel, *stored)
            };
            Ok([run, frame].into_iter().chain(channels.iter().map(channel)).collect())
        }
        ShapeOwned::Table { columns, .. } => {
            let times = Times::of(track.clock);
            let of = table::columns(columns, &times);
            let fixed: Vec<&str> = once(RUN).chain(table::OWN).collect();
            let mut names = Names::new(&fixed);
            let field = |(column, of): (_, &Column)| table::field(column, of, &mut names);
            Ok(once(run).chain(columns.iter().zip(&of).map(field)).collect())
        }
        _ => Err(unfit(Place::Track(n), "An Arrow file takes samples or rows.")),
    }
}

/// The nullable field `name` of `kind`, with its unit and what it is where those are known.
pub(crate) fn described(name: &str, kind: DataType, (unit, about): (&str, &str)) -> Field {
    let told: Metadata = [("unit", unit), ("about", about)].into_iter().filter(|(_, text)| !text.is_empty()).collect();
    Field::new(name, kind, true).with_metadata(told)
}

/// `field` with how the stored numbers of `channel` become values.
fn scaled(mut field: Field, channel: &ChannelOwned, stored: Stored) -> Field {
    let told = field.metadata_mut();
    if let Some(scale) = channel.scale {
        let [factor, offset] = told::scale(scale);
        told.insert("scale", factor);
        told.insert("offset", offset);
    }
    if stored == Stored::I24 {
        told.insert("bits", "24");
    }
    field
}

/// Names of columns, each once.
pub(crate) struct Names(HashSet<String>);

impl Names {
    fn new(taken: &[&str]) -> Self {
        Self(taken.iter().map(|name| (*name).to_owned()).collect())
    }

    /// `name`, changed where a column has it: `field.run` for one of the format's own, `name 2` for one given twice.
    pub(crate) fn free(&mut self, name: &str) -> String {
        let is_own = name == RUN || name == FRAME || table::OWN.contains(&name);
        let name = if is_own && self.0.contains(name) {
            format!("{FIELD}{name}")
        } else {
            name.to_owned()
        };
        let mut free = name.clone();
        let mut n = 2_u32;
        while !self.0.insert(free.clone()) {
            free = format!("{name} {n}");
            n += 1;
        }
        free
    }
}

fn run(track: &TrackOwned, n: u16) -> Result<Run> {
    let times = Times::of(track.clock);
    let holds = match &track.shape {
        ShapeOwned::Samples { channels, stored, .. } => Holds::Samples { channels: channels.len(), stored: *stored },
        ShapeOwned::Table { columns, .. } => Holds::Rows(table::columns(columns, &times)),
        _ => return Err(unfit(Place::Track(n), "An Arrow file takes samples or rows.")),
    };
    Ok(Run { times, holds })
}

/// What the schema says of the whole file. `is_origin_told`: whether where the data is from is part of it.
fn metadata(request: &RequestOwned, first: &TrackOwned, is_origin_told: bool) -> Metadata {
    let mut told = vec![
        ("version", "1".to_owned()),
        ("title", request.title.clone()),
        ("program", request.program.clone()),
    ];
    match &first.shape {
        ShapeOwned::Samples { rate, .. } => told.extend([("kind", "samples".to_owned()), ("rate", told::rate(*rate))]),
        _ => told.push(("kind", "events".to_owned())),
    }
    let runs: Value = request.tracks.iter().enumerate().map(|(n, track)| run_told(track, n, is_origin_told)).collect();
    told.push(("runs", runs.to_string()));
    if is_origin_told {
        told.push(("facts", told::facts(&request.facts, &Wording::of_export()).to_string()));
    }
    told.into_iter().map(|(key, text)| (format!("eventfull.{key}"), text)).collect()
}

/// What the file says of `track`, run `n`.
fn run_told(track: &TrackOwned, n: usize, is_origin_told: bool) -> Value {
    let times = Times::of(track.clock);
    let name = track.facts.iter().find(|fact| fact.name == RUN_FACT).and_then(|fact| match &fact.value {
        ScalarOwned::Text(name) => Some(name.as_str()),
        _ => None,
    });
    let mut run = json!({
        "run": n,
        "track": track.name,
        "clock_hz": told::rate(track.clock.ticks_per_second),
        "start_unix_ns": times.start_since_epoch(),
    });
    let mut add = |key: &str, value: Value| {
        if let Some(run) = run.as_object_mut() {
            run.insert(key.to_owned(), value);
        }
    };
    if let ShapeOwned::Samples { first, .. } = &track.shape {
        add("first_frame_ns", json!(times.since_start(*first)));
    }
    if is_origin_told {
        add("name", json!(name));
        add("source", json!(track.source));
        add("facts", told::facts(&track.facts, &told::words(track.clock)));
    }
    run
}
