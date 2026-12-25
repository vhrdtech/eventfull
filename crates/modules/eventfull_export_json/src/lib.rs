//! JSON as RFC 8259 has it, as a format of [eventfull_export_module] (CORE-226).
//!
//! A table is one object. Its `rows` hold an array a row, a line each, with the values in the order of `columns`:
//!
//! ```json
//! {
//! "title": "Bench 1",
//! "facts": [
//! {"name": "Rate", "value": 48000, "unit": "Hz"}
//! ],
//! "columns": [
//! {"name": "Time", "unit": "s", "description": "When it began.", "kind": "time", "not_recorded": "n/a"},
//! {"name": "Voltage", "unit": "V", "description": "", "kind": "decimal", "not_recorded": "n/a"}
//! ],
//! "rows": [
//! [0, 3.300],
//! [0.25, "n/a"],
//! [0.5, null]
//! ]
//! }
//! ```
//!
//! | Value | Written as |
//! |---|---|
//! | not recorded | the string [NOT_RECORDED], in a column of numbers too; each column repeats it as `not_recorded` |
//! | an empty cell | `null` |
//! | zero | `0`, and `-0` for a float's negative zero |
//! | an empty text or no bytes | `""` |
//! | a text or bytes | a string, bytes as hexadecimal digits |
//! | a number | its digits in full, or rounded where that is set; section 6 of the RFC sets no limit |
//! | NaN and the infinities | the strings `NaN`, `inf` and `-inf`, as section 6 has no number for them |
//! | a time | a number of seconds or ticks, or a string with a UTC date |
//!
//! A text that is the letters of [NOT_RECORDED] looks the same as one not recorded.
//!
//! Section 6 also says that programs agree on whole numbers only up to 2^53. The file keeps every digit beyond, and the
//! columns that may go there are named before the export.
//!
//! The file is written in pieces and is JSON only once it is finished.

use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, ColumnOwned, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, Kind, LossKind, LossOwned, Place, Preview, RequestOwned,
    ShapeKind, ShapeOwned, Takes, VerdictOwned,
};
use eventfull_export_module::settings::{DecimalSign, Group as _, OriginSettings, TimeForm, Units, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, unfit};

/// The largest whole number every program reads exactly, by section 6 of RFC 8259.
const WHOLE_MAX: i128 = (1 << 53) - 1;
/// Digits of a decimal number that a double-precision number always keeps.
const DIGITS_KEPT_MAX: u8 = 15;

/// JSON: one object with the facts, the columns and the rows of a table.
#[derive(Debug, Clone, Copy, Default)]
pub struct Json;

impl Format for Json {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "json".to_owned(),
            label: "JSON".to_owned(),
            about: "Text for programs: the facts, the columns and an array a row.".to_owned(),
            extensions: vec!["json".to_owned()],
            media_type: "application/json".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Table, tracks_max: 1 }],
            preview: Preview::Text,
            settings: [ValueSettings::ID, OriginSettings::ID].map(str::to_owned).to_vec(),
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let table = Table::of(request.clone())?;
        let mut losses = Vec::new();
        let of_export = (Place::Export, &table.export_facts, Wording::of_export());
        for (place, facts, words) in [of_export, (Place::Track(0), &table.facts, table.words.exact())] {
            losses.extend(fact_losses(place, facts, &words));
        }
        for (part, column) in (0..).zip(&table.columns) {
            losses.extend(table.losses(column.kind, Place::Part { track: 0, part }));
        }
        let file = FilePlanOwned { suffix: String::new(), extension: "json".to_owned() };
        Ok(VerdictOwned { losses, files: vec![file], about: Vec::new() })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let table = Table::of(request)?;
        let mut rows = Rows {
            words: table.words,
            kinds: table.columns.iter().map(|column| column.kind).collect(),
            out: files.file(0),
            text: String::new(),
            begun: false,
        };
        table.head(&mut rows.text)?;
        rows.write()?;
        Ok(Box::new(rows))
    }
}

/// The table of a request and how it is written.
struct Table {
    title: String,
    /// The facts of the whole export, then those of the table, whose times lie on its clock. Both are empty where the
    /// settings leave the facts out.
    export_facts: Vec<FactOwned>,
    facts: Vec<FactOwned>,
    columns: Vec<ColumnOwned>,
    words: Wording,
    with_units: bool,
}

impl Table {
    fn of(request: RequestOwned) -> Result<Self> {
        let values: ValueSettings = read(&request)?;
        let origin: OriginSettings = read(&request)?;
        let Some(track) = request.tracks.into_iter().next() else {
            return Err(unfit(Place::Export, "There is no table to write."));
        };
        let ShapeOwned::Table { columns, .. } = track.shape else {
            return Err(unfit(Place::Track(0), "The track is no table."));
        };
        let (export_facts, facts) = if origin.facts {
            (request.facts, track.facts)
        } else {
            (Vec::new(), Vec::new())
        };
        Ok(Self {
            title: request.title,
            export_facts,
            facts,
            columns,
            words: Wording::new(track.clock, values, DecimalSign::Point),
            with_units: values.units != Units::None,
        })
    }

    /// What a column of `kind` loses: as text, then as a number that programs read.
    fn losses(&self, kind: Kind, place: Place) -> impl Iterator<Item = LossOwned> {
        let written = self.words.loss(kind, place);
        let read = match kind {
            Kind::Int { min, max } if min < -WHOLE_MAX || max > WHOLE_MAX => Some(losses::read_rounded(place)),
            Kind::Time if self.words.time_form() == TimeForm::Ticks => Some(losses::read_rounded(place)),
            Kind::Decimal { digits_max } if digits_max > DIGITS_KEPT_MAX => Some(decimals_read_rounded(place)),
            Kind::F32 | Kind::F64 => Some(losses::not_finite_as_text(place)),
            _ => None,
        };
        written.into_iter().chain(read)
    }

    /// Adds all that stands before the first row.
    fn head(&self, out: &mut String) -> Result<()> {
        out.push_str("{\n\"title\": ");
        string(&self.title, out)?;
        out.push_str(",\n\"facts\": [");
        // A fact is as exact as it was given: the decimals asked for are the columns'.
        let (of_export, of_table) = (Wording::of_export(), self.words.exact());
        let of_export = self.export_facts.iter().map(|fact| (fact, &of_export));
        let of_table = self.facts.iter().map(|fact| (fact, &of_table));
        for (n, (fact, words)) in of_export.chain(of_table).enumerate() {
            next(n > 0, out);
            member("{\"name\": ", &fact.name, out)?;
            out.push_str(", \"value\": ");
            value(Cell::from(&fact.value), words, out)?;
            member(", \"unit\": ", words.fact_unit(fact), out)?;
            out.push('}');
        }
        out.push_str("\n],\n\"columns\": [");
        for (n, column) in self.columns.iter().enumerate() {
            next(n > 0, out);
            member("{\"name\": ", &column.name, out)?;
            member(", \"unit\": ", if self.with_units { self.words.unit(column) } else { "" }, out)?;
            member(", \"description\": ", &column.description, out)?;
            member(", \"kind\": ", kind_name(column.kind), out)?;
            member(", \"not_recorded\": ", NOT_RECORDED, out)?;
            out.push('}');
        }
        out.push_str("\n],\n\"rows\": [");
        Ok(())
    }
}

/// What `facts` lose as `words` write them, each loss once: as text, then as numbers that programs read.
fn fact_losses(place: Place, facts: &[FactOwned], words: &Wording) -> impl Iterator<Item = LossOwned> {
    let any = |lost: fn(Cell<'_>) -> bool| facts.iter().any(|fact| lost(Cell::from(&fact.value)));
    let beyond = |n: i128| n.unsigned_abs() > WHOLE_MAX.unsigned_abs();
    let ticks = words.time_form() == TimeForm::Ticks;
    let long = facts.iter().any(|fact| match Cell::from(&fact.value) {
        Cell::Int(n) => beyond(n),
        Cell::Time(at) => ticks && beyond(at.into()),
        _ => false,
    });
    let endless = any(|cell| matches!(cell, Cell::Ratio { num, den } if !ends(num, den)));
    let timed = any(|cell| matches!(cell, Cell::Time(_)));
    let many_digits = any(|cell| matches!(cell, Cell::Decimal { mantissa, .. } if digits(mantissa) > u32::from(DIGITS_KEPT_MAX)));
    let not_finite = any(|cell| matches!(cell, Cell::F64(v) if !v.is_finite()));
    let losses = [
        endless.then(|| losses::ratio_rounded(place)),
        if timed { words.time_loss(place) } else { None },
        long.then(|| losses::read_rounded(place)),
        many_digits.then(|| decimals_read_rounded(place)),
        not_finite.then(|| losses::not_finite_as_text(place)),
    ];
    losses.into_iter().flatten()
}

/// Whether the decimals of `num / den` end; so for a fraction over 0, which is written as no number.
fn ends(num: i128, den: u64) -> bool {
    let mut rest = u128::from(den);
    for prime in [2, 5] {
        while rest != 0 && rest.is_multiple_of(prime) {
            rest /= prime;
        }
    }
    rest == 0 || num.unsigned_abs().is_multiple_of(rest)
}

/// The digits of `mantissa` without the zeros at its end.
fn digits(mantissa: i128) -> u32 {
    let mut rest = mantissa.unsigned_abs();
    while rest != 0 && rest.is_multiple_of(10) {
        rest /= 10;
    }
    rest.checked_ilog10().map_or(0, |power| power + 1)
}

/// The file keeps the digits of decimal numbers, but a double-precision number does not hold them all.
fn decimals_read_rounded(place: Place) -> LossOwned {
    LossOwned {
        place,
        kind: LossKind::ReadRounded,
        text: format!("Many programs read numbers of more than {DIGITS_KEPT_MAX} digits rounded."),
    }
}

/// What a column of `kind` holds, as its `kind` says it.
fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Bool => "boolean",
        Kind::Int { .. } => "integer",
        Kind::Decimal { .. } => "decimal",
        Kind::Ratio { .. } => "ratio",
        Kind::F32 => "float32",
        Kind::F64 => "float64",
        Kind::Text { .. } => "text",
        Kind::Bytes { .. } => "hexadecimal",
        Kind::Time => "time",
        Kind::Unknown(_) => "unknown",
    }
}

/// Starts the line of the next entry of an array, `after` another one or as the first.
fn next(after: bool, out: &mut String) {
    out.push_str(if after { ",\n" } else { "\n" });
}

/// Adds `text` as a member of an object; `start` is all before its value.
fn member(start: &str, text: &str, out: &mut String) -> Result<()> {
    out.push_str(start);
    string(text, out)
}

/// Adds `text` as a string, by section 7 of the RFC.
fn string(text: &str, out: &mut String) -> Result<()> {
    out.push_str(&serde_json::to_string(text).map_err(failed)?);
    Ok(())
}

/// Adds the value of `cell`.
fn value(cell: Cell<'_>, words: &Wording, out: &mut String) -> Result<()> {
    let quoted = match cell {
        Cell::Empty => {
            out.push_str("null");
            return Ok(());
        }
        Cell::Text(text) => return string(text, out),
        Cell::Bytes(_) => true,
        Cell::Time(_) => words.time_form() == TimeForm::Absolute,
        Cell::F32(v) => !v.is_finite(),
        Cell::F64(v) => !v.is_finite(),
        _ => false,
    };
    // Digits, dates and the names of what is no number have nothing to escape.
    let start = out.len();
    if quoted {
        out.push('"');
    }
    if !words.write(cell, out) {
        out.truncate(start);
        return string(NOT_RECORDED, out);
    }
    if quoted {
        out.push('"');
    }
    Ok(())
}

/// The rows of a table being written.
struct Rows {
    words: Wording,
    kinds: Vec<Kind>,
    out: OutFile,
    /// The lines of a block, kept for their room.
    text: String,
    /// Whether a row was written.
    begun: bool,
}

impl Rows {
    /// Writes the text made and starts the next.
    fn write(&mut self) -> Result<()> {
        self.out.write_all(self.text.as_bytes()).map_err(failed)?;
        self.text.clear();
        Ok(())
    }
}

impl Writer for Rows {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Table(columns) = block.data else {
            return Err(bad_block("Not a block of a table."));
        };
        for row in 0..columns.first().map_or(0, |cells| cells.values.len()) {
            next(self.begun, &mut self.text);
            self.begun = true;
            self.text.push('[');
            for (n, (kind, cells)) in self.kinds.iter().zip(&columns).enumerate() {
                if n > 0 {
                    self.text.push_str(", ");
                }
                value(Cell::of(*kind, cells, row), &self.words, &mut self.text)?;
            }
            self.text.push(']');
        }
        self.write()
    }

    fn end(&mut self) -> Result<End> {
        self.text.push_str("\n]\n}\n");
        self.write()?;
        Ok(End::Done { losses: vec![] })
    }
}
