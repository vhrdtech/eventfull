//! The example reader of the guide to modules (MOD-16): temperature logs in a format made up for the guide.
#![forbid(unsafe_code)]

use eventfull_reader_module::api::{
    Extent, FileHeadOwned, FoundOwned, LeftOutOwned, PartOwned, PartShapeOwned, ReaderInfoOwned, RequestOwned, RestOwned, SignatureOwned,
    Sure,
};
use eventfull_reader_module::tables::{
    CellsOwned, ColumnAt, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, NoteLevel, NoteOwned, Place, Role, Stored,
};
use eventfull_reader_module::{Desk, Group, Module, Reader, Result as ReadResult, Work, settings, unfit};
use shrink_wrap::prelude::*;

/// The first line of every file.
const FIRST_LINE: &str = "TLOG 1";
/// The largest file the reader takes: about half a million readings.
const FILE_BYTES_MAX: u64 = 8 << 20;

/// How the numbers of a file are written.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct LogSettings {
    /// The mark between a number and its decimals.
    pub decimal: Decimal,
}

/// The mark between a number and its decimals.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum Decimal {
    /// `21.5`
    #[default]
    Point,
    /// `21,5`
    Comma,
}

impl Group for LogSettings {
    const ID: &'static str = "org.example.thermolog.format";
    const LABEL: &'static str = "Format";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::LogSettings);

    fn check(&self) -> core::result::Result<(), (&'static str, String)> {
        match self.decimal {
            Decimal::Unknown(_) => Err(("decimal", "This version does not know the choice.".to_owned())),
            Decimal::Point | Decimal::Comma => Ok(()),
        }
    }
}

/// The module: its one reader and its settings.
pub fn module() -> Module {
    Module::new("org.example.thermolog", "Thermolog", "1.0.0", "MIT OR Apache-2.0")
        .reader(Thermolog)
        .group::<LogSettings>()
}

struct Thermolog;

impl Reader for Thermolog {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "tlog".to_owned(),
            label: "Temperature log".to_owned(),
            about: "Reads TLOG 1 temperature logs. Marker lines and unknown header lines are left out.".to_owned(),
            extensions: vec!["tlg".to_owned()],
            signatures: vec![SignatureOwned { at: 0, bytes: FIRST_LINE.as_bytes().to_vec() }],
            settings: vec![LogSettings::ID.to_owned()],
        }
    }

    fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)> {
        let first = file.head.split(|byte| *byte == b'\n').next().unwrap_or_default();
        let first = first.strip_suffix(b"\r").unwrap_or(first);
        if first == FIRST_LINE.as_bytes() {
            Some((Sure::Sure, "The file starts with the line TLOG 1.".to_owned()))
        } else if first.starts_with(b"TLOG ") {
            Some((Sure::No, "The file is of a version of TLOG that this reader does not read.".to_owned()))
        } else {
            None
        }
    }

    fn read(&self, request: RequestOwned, mut desk: Desk) -> Work<ReadResult<RestOwned>> {
        Box::pin(async move {
            let decimal = settings::<LogSettings>(&request.settings)?.decimal;
            let bytes = desk.all(FILE_BYTES_MAX).await?;
            let text = core::str::from_utf8(&bytes).map_err(|e| unfit(Place::All, format!("The file is not text: {e}.")))?;
            let log = Log::parse(text, decimal)?;
            desk.choose(log.found()).await;
            desk.give(0, vec![CellsOwned::numbers(log.times), CellsOwned::numbers(log.temperatures)]).await;
            Ok(RestOwned::default())
        })
    }
}

/// What a file holds.
#[derive(Default)]
struct Log {
    ambient: Option<f64>,
    comment: Option<String>,
    times: Vec<f64>,
    temperatures: Vec<f64>,
    markers: u64,
    first_marker: Option<Extent>,
    unknown_keys: u64,
}

impl Log {
    /// Reads the text of a file. It comes from a stranger: every line is checked.
    fn parse(text: &str, decimal: Decimal) -> ReadResult<Self> {
        let mut log = Self::default();
        let mut lines = text.split_inclusive('\n').zip(1_u64..);
        let first = lines.next().map_or("", |(line, _)| line);
        if first.trim_end_matches(['\r', '\n']) != FIRST_LINE {
            return Err(unfit(Place::All, "The file does not start with the line TLOG 1."));
        }
        let mut at = first.len() as u64;
        let mut in_header = true;
        for (line, number) in lines {
            let start = at;
            at += line.len() as u64;
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                continue;
            }
            if in_header && line == "---" {
                in_header = false;
            } else if in_header {
                log.header(line, number, decimal)?;
            } else if line.starts_with('!') {
                log.markers += 1;
                log.first_marker.get_or_insert(Extent { at: start, len: line.len() as u64 });
            } else {
                log.row(line, number, decimal)?;
            }
        }
        if in_header {
            return Err(unfit(Place::All, "The file is cut short: it has no line `---` before its readings."));
        }
        Ok(log)
    }

    fn header(&mut self, line: &str, number: u64, decimal: Decimal) -> ReadResult<()> {
        let (key, value) = line.split_once('=').ok_or_else(|| wrong(number, "is not `name=value`"))?;
        match key {
            "ambient" => self.ambient = Some(parse_number(value, decimal).ok_or_else(|| wrong(number, "has no number"))?),
            "comment" => self.comment = Some(value.to_owned()),
            _ => self.unknown_keys += 1,
        }
        Ok(())
    }

    fn row(&mut self, line: &str, number: u64, decimal: Decimal) -> ReadResult<()> {
        let (time, temperature) = line.split_once(';').ok_or_else(|| wrong(number, "is not `time;temperature`"))?;
        let time = parse_number(time, decimal).ok_or_else(|| wrong(number, "has no time; check the decimal mark setting"))?;
        let temperature = if temperature.trim().is_empty() {
            f64::NAN // a missing cell
        } else {
            parse_number(temperature, decimal).ok_or_else(|| wrong(number, "has no temperature; check the decimal mark setting"))?
        };
        self.times.push(time);
        self.temperatures.push(temperature);
        Ok(())
    }

    /// What the file holds, said before its rows are given.
    fn found(&self) -> FoundOwned {
        let column = |name: &str, unit: &str, role| ColumnOwned {
            name: name.to_owned(),
            unit: unit.to_owned(),
            role,
            kind: KindOwned::Number { stored: Stored::F64 },
        };
        let conditions = self.ambient.map(|value| ConditionOwned {
            name: "ambient temperature".to_owned(),
            value: ConditionValueOwned::Number { value, unit: "°C".to_owned() },
        });
        let part = PartOwned {
            name: "Temperatures".to_owned(),
            conditions: conditions.into_iter().collect(),
            shape: PartShapeOwned::Table {
                columns: vec![column("time", "s", Role::Independent), column("temperature", "°C", Role::Measured)],
                rows: Some(self.times.len() as u64),
            },
        };
        FoundOwned {
            parts: vec![part],
            notes: self.notes(),
            left_out: self.left_out(),
            ..FoundOwned::default()
        }
    }

    fn notes(&self) -> Vec<NoteOwned> {
        let note = |level, column, text| NoteOwned { level, place: Place::Column(ColumnAt { table: 0, column }), text };
        let mut notes = Vec::new();
        if let Some(comment) = &self.comment {
            // the kit cuts and cleans the text of every note
            let text = format!("The file says: {comment}");
            notes.push(NoteOwned { level: NoteLevel::Told, place: Place::Table(0), text });
        }
        let missing = self.temperatures.iter().filter(|temperature| temperature.is_nan()).count();
        if missing > 0 {
            notes.push(note(NoteLevel::Doubtful, 1, format!("Readings without a temperature: {missing}.")));
        }
        if self.times.iter().zip(self.times.iter().skip(1)).any(|(a, b)| b <= a) {
            notes.push(note(NoteLevel::Doubtful, 0, "The times do not rise all the way.".to_owned()));
        }
        notes
    }

    fn left_out(&self) -> Vec<LeftOutOwned> {
        let mut left_out = Vec::new();
        if self.markers > 0 {
            let at = self.first_marker.filter(|_| self.markers == 1);
            left_out.push(LeftOutOwned { text: format!("Marker lines: {}.", self.markers), at });
        }
        if self.unknown_keys > 0 {
            let text = format!("Header lines with an unknown name: {}.", self.unknown_keys);
            left_out.push(LeftOutOwned { text, at: None });
        }
        left_out
    }
}

/// A finite number written with the given decimal mark.
fn parse_number(text: &str, decimal: Decimal) -> Option<f64> {
    let text = text.trim();
    let number: f64 = match decimal {
        Decimal::Comma if text.contains('.') => return None,
        Decimal::Comma => text.replacen(',', ".", 1).parse().ok()?,
        Decimal::Point | Decimal::Unknown(_) => text.parse().ok()?,
    };
    number.is_finite().then_some(number)
}

/// The error of a line: its number and what is wrong with it, never its text.
fn wrong(number: u64, what: &str) -> eventfull_reader_module::tables::JobErrorOwned {
    unfit(Place::All, format!("Line {number} {what}."))
}
