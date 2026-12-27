//! A table as an array for each column.
//!
//! The rows come across the columns and an array holds one column, so the cells are held until the last row.

use std::collections::{HashSet, VecDeque};

use eventfull_export_module::api::{
    BlockOwned, CellsOwned, ColumnOwned, DataOwned, FactOwned, Kind, LossKind, LossOwned, Place, RequestOwned, ScalarOwned, ShapeOwned,
    sentence,
};
use eventfull_export_module::text::Wording;
use eventfull_export_module::{Cell, End, OutFile, Result, Times, Writer, bad_block, failed, losses, too_large, unfit};
use zip::ZipWriter;

use crate::{Element, Head, facts, header, line, put, said, split, start};

/// The most bytes of cells held until the last row.
pub const HELD_BYTES_MAX: usize = 512 << 20;
/// The most bytes of one array of texts: every text takes as much room as the longest.
pub const TEXTS_BYTES_MAX: u64 = 4 << 30;
/// The most characters of an array's name that come from its column.
const NAME_CHARS_MAX: usize = 100;
/// The most arrays named before the export.
const ARRAYS_TOLD_MAX: usize = 32;
/// The bytes written in one step of the end; the row that passes it is the last one.
const STEP_BYTES: usize = 1 << 20;
/// The bytes of a character in an array of texts.
const CHAR_BYTES: usize = 4;
/// The digits every decimal number keeps as a double.
const DOUBLE_DIGITS: u8 = 15;
/// The array of the facts, which no column takes the name of.
const FACTS: &str = "facts";
/// The type of the arrays that say where a value is missing.
const MISSING: &str = "|b1";

/// How a column of the request is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Bool,
    Int,
    UInt,
    F32,
    /// As doubles: also decimals and fractions.
    F64,
    /// Times as nanoseconds.
    Nanos,
    /// As text: also bytes, and whole numbers no array of NumPy holds.
    Text,
}

impl How {
    fn of(kind: Kind) -> Self {
        match kind {
            Kind::Bool => Self::Bool,
            Kind::Int { min, max } if min >= i64::MIN.into() && max <= i64::MAX.into() => Self::Int,
            Kind::Int { min, max } if min >= 0 && max <= u64::MAX.into() => Self::UInt,
            Kind::F32 => Self::F32,
            Kind::F64 | Kind::Decimal { .. } | Kind::Ratio { .. } => Self::F64,
            Kind::Time => Self::Nanos,
            _ => Self::Text,
        }
    }

    /// The type of the array; `None` for texts, whose width only the data shows.
    const fn element(self) -> Option<Element> {
        let (descr, size, about) = match self {
            Self::Bool => ("|b1", 1, "true or false"),
            Self::Int => ("<i8", 8, "64-bit signed integer"),
            Self::UInt => ("<u8", 8, "64-bit unsigned integer"),
            Self::F32 => ("<f4", 4, "32-bit float"),
            Self::F64 => ("<f8", 8, "64-bit float"),
            Self::Nanos => ("<i8", 8, "nanoseconds, 64-bit signed integer"),
            Self::Text => return None,
        };
        Some(Element { descr, size, about })
    }
}

/// The names of the arrays, each once.
struct Names(HashSet<String>);

impl Names {
    /// `name`, or `name_2` and so on where an array has it.
    fn free(&mut self, name: &str) -> String {
        let mut free = name.to_owned();
        let mut n = 2_u32;
        while !self.0.insert(free.clone()) {
            free = format!("{name}_{n}");
            n += 1;
        }
        free
    }
}

/// `name` as a file inside an archive can have it.
fn file_name(name: &str) -> String {
    if name.is_empty() {
        return "column".to_owned();
    }
    let is_bad = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':');
    name.chars().take(NAME_CHARS_MAX).map(|c| if is_bad(c) { '_' } else { c }).collect()
}

/// A column and the arrays it becomes.
struct Column {
    is: ColumnOwned,
    how: How,
    /// Its array.
    array: String,
    /// The array that says where a value is missing.
    missing: String,
}

/// The columns with their arrays. A column keeps its name also where it ends as those of missing values do.
fn columns(columns: Vec<ColumnOwned>) -> Vec<Column> {
    let mut names = Names(HashSet::from([FACTS.to_owned()]));
    let arrays: Vec<String> = columns.iter().map(|column| names.free(&file_name(&column.name))).collect();
    let of = |(is, array): (ColumnOwned, String)| Column {
        how: How::of(is.kind),
        missing: names.free(&format!("{array}_missing")),
        array,
        is,
    };
    columns.into_iter().zip(arrays).map(of).collect()
}

/// What the archive of a table holds but for its cells.
pub(crate) struct Plan {
    head: Head,
    columns: Vec<Column>,
    /// How many rows come, where known.
    rows: Option<u64>,
    times: Times,
}

impl Plan {
    pub(crate) fn of(request: RequestOwned) -> Result<Self> {
        let Some((head, shape)) = split(request)? else {
            return Err(unfit(Place::Export, "There is no table to write."));
        };
        let ShapeOwned::Table { columns: given, rows } = shape else {
            return Err(unfit(Place::Track(0), "The track is no table."));
        };
        if given.is_empty() {
            return Err(unfit(Place::Track(0), "The table has no columns to write."));
        }
        let columns = columns(given);
        let row_bytes: u64 = columns.iter().filter_map(|column| column.how.element()).map(|element| element.size).sum();
        let is_held = |rows: u64| rows.checked_mul(row_bytes).is_some_and(|bytes| bytes <= HELD_BYTES_MAX as u64);
        if rows.is_some_and(|rows| !is_held(rows)) {
            return Err(unfit(Place::Track(0), too_many()));
        }
        Ok(Self { times: Times::of(head.clock), head, columns, rows })
    }

    /// What the arrays do not hold as the table does.
    pub(crate) fn losses(&self) -> Vec<LossOwned> {
        let first = |is: &dyn Fn(&Column) -> bool| {
            let at = (0_u16..).zip(&self.columns).find(|(_, column)| is(column));
            at.map(|(part, _)| Place::Part { track: 0, part })
        };
        let rounded = |column: &Column| match column.is.kind {
            Kind::Decimal { digits_max } => digits_max > DOUBLE_DIGITS,
            Kind::Ratio { den } => den > 1,
            _ => false,
        };
        let of = |place: Option<Place>, kind, text: &str| place.map(|place| LossOwned { place, kind, text: text.to_owned() });
        let empty = "Cells without a value are NaN in floats. Elsewhere they are 0 or an empty text, and an array beside says where.";
        [
            of(Some(Place::Track(0)), LossKind::Filled, empty),
            of(
                Some(Place::Track(0)),
                LossKind::NotHeld,
                "A cell that is empty and one that was not recorded look the same.",
            ),
            of(first(&rounded), LossKind::Rounded, "Decimals and fractions are rounded to about 16 digits."),
            of(
                first(&|column| column.how == How::Text && matches!(column.is.kind, Kind::Int { .. })),
                LossKind::AsText,
                "Whole numbers that may not fit 64 bits are written as text, with every digit.",
            ),
            of(
                first(&|column| matches!(column.is.kind, Kind::Bytes { .. })),
                LossKind::AsText,
                "Bytes are written as text of hexadecimal digits.",
            ),
            first(&|column| column.how == How::Nanos && !self.times.is_exact()).map(losses::time_rounded),
            of(
                first(&|column| column.array != column.is.name),
                LossKind::Renamed,
                "An array has another name than its column where two are the same or a file cannot have it.",
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The arrays with their types, cut where they are many.
    pub(crate) fn about(&self) -> Vec<FactOwned> {
        let arrays: Vec<String> = self
            .columns
            .iter()
            .take(ARRAYS_TOLD_MAX)
            .map(|column| format!("{}.npy {}", column.array, column.how.element().map_or("<U", |element| element.descr)))
            .collect();
        let rows = self.rows.map_or(ScalarOwned::NotRecorded, |rows| ScalarOwned::Int(rows.into()));
        vec![
            said("Arrays", ScalarOwned::Int(self.columns.len() as i128), ""),
            said("Rows", rows, ""),
            said("Types", ScalarOwned::Text(sentence(&arrays.join(", "))), ""),
        ]
    }

    /// Begins the archive in `zip`.
    pub(crate) fn begin(self, zip: ZipWriter<OutFile>) -> Box<dyn Writer> {
        let held = self.columns.iter().map(|column| Held::of(column.how)).collect();
        Box::new(Open { zip: Some(zip), plan: self, held, rows: 0, ending: None })
    }

    /// What the times count from.
    const fn since(&self) -> &'static str {
        if self.times.has_date() {
            "ns from 1970-01-01T00:00:00Z"
        } else {
            "ns from the start of the recording"
        }
    }

    /// The text of `facts.npy` over `rows` rows, `missing` cells of each column without a value.
    fn facts_text(&self, rows: u64, missing: &[u64]) -> String {
        let mut text = self.head.first_lines();
        line(&mut text, "Rows", &rows.to_string(), "");
        for ((n, column), missing) in (1_u32..).zip(&self.columns).zip(missing) {
            let what = format!("Column {n}");
            line(&mut text, &what, &column.is.name, "");
            line(&mut text, &format!("{what} array"), &format!("{}.npy", column.array), "");
            let about = match column.is.kind {
                Kind::Bytes { .. } => "text of hexadecimal digits",
                _ => column.how.element().map_or("text", |element| element.about),
            };
            line(&mut text, &format!("{what} type"), about, "");
            let unit = if column.how == How::Nanos { self.since() } else { &column.is.unit };
            if !unit.is_empty() {
                line(&mut text, &format!("{what} unit"), unit, "");
            }
            if !column.is.description.is_empty() {
                line(&mut text, &format!("{what} about"), &column.is.description, "");
            }
            if *missing > 0 {
                let place = match column.how {
                    How::F32 | How::F64 => "NaN".to_owned(),
                    _ => format!("true in {}.npy", column.missing),
                };
                line(&mut text, &format!("{what} cells without a value"), &format!("{missing}, {place}"), "");
            }
        }
        self.head.fact_lines(&mut text);
        text
    }
}

fn too_many() -> String {
    let limit = HELD_BYTES_MAX >> 20;
    format!("The table has more than {limit} MiB of cells, which are held until its last row. Export fewer columns, or CSV.")
}

/// The cells of a column so far.
enum Cells {
    /// Little endian, side by side.
    Fixed(Vec<u8>),
    /// Texts one after the other.
    Texts { text: String, ends: Vec<usize>, chars_max: usize },
}

impl Cells {
    const fn len(&self) -> usize {
        match self {
            Self::Fixed(bytes) => bytes.len(),
            Self::Texts { text, ends, .. } => text.len() + ends.len() * size_of::<usize>(),
        }
    }
}

/// A column while its rows come.
struct Held {
    cells: Cells,
    /// 1 for each row without a value, 0 for one with; empty while all have one.
    missing: Vec<u8>,
    /// How many rows have no value.
    missing_count: u64,
    /// Times beyond 64 bits of nanoseconds.
    lost: u64,
    /// Texts that end with a character NumPy does not give back.
    cut: u64,
}

impl Held {
    const fn of(how: How) -> Self {
        let cells = match how {
            How::Text => Cells::Texts { text: String::new(), ends: Vec::new(), chars_max: 0 },
            _ => Cells::Fixed(Vec::new()),
        };
        Self { cells, missing: Vec::new(), missing_count: 0, lost: 0, cut: 0 }
    }

    const fn len(&self) -> usize {
        self.cells.len() + self.missing.len()
    }

    /// Adds `cell` as row `row`.
    fn push(&mut self, how: How, (row, cell): (usize, Cell<'_>), times: &Times) -> Result<()> {
        let cell = match (how, cell) {
            (How::Nanos, Cell::Time(tick)) if time_cell(times, tick).is_none() => {
                self.lost += 1;
                Cell::NotRecorded
            }
            (_, Cell::Ratio { den: 0, .. }) => Cell::NotRecorded,
            (_, cell) => cell,
        };
        let is_missing = matches!(cell, Cell::Empty | Cell::NotRecorded);
        if is_missing {
            self.missing_count += 1;
            self.missing.resize(row, 0);
        }
        if self.missing_count > 0 {
            self.missing.push(u8::from(is_missing));
        }
        match &mut self.cells {
            Cells::Fixed(bytes) => fixed(how, cell, times, bytes),
            Cells::Texts { text, ends, chars_max } => {
                let from = text.len();
                if !is_missing {
                    Wording::of_export().write(cell, text);
                }
                let added = text.get(from..).unwrap_or_default();
                *chars_max = (*chars_max).max(added.chars().count());
                self.cut += u64::from(added.ends_with('\0'));
                ends.push(text.len());
                Ok(())
            }
        }
    }
}

/// The nanoseconds of `tick` as an array holds them: from the Unix epoch where the clock has a date, else from the start.
fn time_cell(times: &Times, tick: i64) -> Option<[u8; 8]> {
    let since = if times.has_date() {
        times.since_epoch(tick)
    } else {
        times.since_start(tick)
    };
    since.map(i64::to_le_bytes)
}

/// Adds a cell without a value to `out`: NaN in floats, else 0.
fn blank(how: How, out: &mut Vec<u8>) {
    match how {
        How::F32 => out.extend(f32::NAN.to_le_bytes()),
        How::F64 => out.extend(f64::NAN.to_le_bytes()),
        How::Bool => out.push(0),
        _ => out.extend([0; 8]),
    }
}

/// Adds `cell` to `out`, little endian; NaN or 0 for one without a value.
fn fixed(how: How, cell: Cell<'_>, times: &Times, out: &mut Vec<u8>) -> Result<()> {
    let outside = |e: core::num::TryFromIntError| bad_block(format!("A number outside of its column's bounds: {e}."));
    match (how, cell) {
        (_, Cell::Empty | Cell::NotRecorded) => blank(how, out),
        (How::Bool, Cell::Bool(yes)) => out.push(u8::from(yes)),
        (How::Int, Cell::Int(n)) => out.extend(i64::try_from(n).map_err(outside)?.to_le_bytes()),
        (How::UInt, Cell::Int(n)) => out.extend(u64::try_from(n).map_err(outside)?.to_le_bytes()),
        (How::F32, Cell::F32(v)) => out.extend(v.to_le_bytes()),
        (How::F64, Cell::F64(v)) => out.extend(v.to_le_bytes()),
        (How::F64, Cell::Decimal { mantissa, exponent }) => {
            // read as text, it is rounded once
            let v: f64 = format!("{mantissa}e{exponent}").parse().map_err(failed)?;
            out.extend(v.to_le_bytes());
        }
        (How::F64, Cell::Ratio { num, den }) => out.extend((num as f64 / den as f64).to_le_bytes()),
        (How::Nanos, Cell::Time(tick)) => {
            out.extend(time_cell(times, tick).ok_or_else(|| failed("A time beyond 64 bits of nanoseconds."))?);
        }
        _ => return Err(bad_block("A cell of another kind than its column.")),
    }
    Ok(())
}

/// An array that waits to be written.
struct Array {
    name: String,
    descr: String,
    cells: Cells,
}

/// What is left to write after the last row.
struct Ending {
    arrays: VecDeque<Array>,
    /// How many arrays there were.
    count: usize,
    /// How much of the first of `arrays` is written: bytes, or texts. `None` before its header.
    at: Option<usize>,
    facts: String,
    losses: Vec<LossOwned>,
}

/// An archive of a table being written.
struct Open {
    /// None once it is finished.
    zip: Option<ZipWriter<OutFile>>,
    plan: Plan,
    /// The columns, in the order of the plan's.
    held: Vec<Held>,
    rows: usize,
    /// Once the last row has come.
    ending: Option<Ending>,
}

impl Open {
    fn rows(&mut self, cells: &[CellsOwned]) -> Result<()> {
        let rows = cells.first().map_or(0, |cells| cells.values.len());
        for ((column, held), cells) in self.plan.columns.iter().zip(&mut self.held).zip(cells) {
            for row in 0..rows {
                let cell = Cell::of(column.is.kind, cells, row);
                held.push(column.how, (self.rows + row, cell), &self.plan.times)?;
            }
        }
        self.rows += rows;
        if self.held.iter().map(Held::len).sum::<usize>() > HELD_BYTES_MAX {
            return Err(too_large(too_many()));
        }
        Ok(())
    }

    /// Turns the columns into the arrays to write.
    fn ending(&mut self) -> Result<Ending> {
        let rows = self.rows as u64;
        if let Some(said) = self.plan.rows
            && said != rows
        {
            return Err(bad_block(format!("The table ends after {rows} of {said} rows.")));
        }
        let missing: Vec<u64> = self.held.iter().map(|held| held.missing_count).collect();
        let facts = self.plan.facts_text(rows, &missing);
        let losses = late_losses(&self.held);
        let mut arrays = VecDeque::new();
        for (column, held) in self.plan.columns.iter().zip(core::mem::take(&mut self.held)) {
            let descr = match (column.how.element(), &held.cells) {
                (Some(element), _) => element.descr.to_owned(),
                (None, Cells::Texts { chars_max, .. }) => text_descr(&column.is.name, rows, *chars_max)?,
                (None, Cells::Fixed(_)) => return Err(failed("A column of texts holds none.")),
            };
            arrays.push_back(Array { name: column.array.clone(), descr, cells: held.cells });
            if held.missing_count > 0 && !matches!(column.how, How::F32 | How::F64) {
                arrays.push_back(Array {
                    name: column.missing.clone(),
                    descr: MISSING.to_owned(),
                    cells: Cells::Fixed(held.missing),
                });
            }
        }
        Ok(Ending { count: arrays.len(), arrays, at: None, facts, losses })
    }
}

/// The type of an array of `rows` texts of at most `chars` characters, those of the column `name`.
fn text_descr(name: &str, rows: u64, chars: usize) -> Result<String> {
    // NumPy takes a type without a width for one that fits the data
    let chars = chars.max(1);
    let bytes = rows.checked_mul((chars * CHAR_BYTES) as u64);
    if bytes.is_none_or(|bytes| bytes > TEXTS_BYTES_MAX) {
        let limit = TEXTS_BYTES_MAX >> 30;
        let reason = format!(
            "Every text of an array takes the room of the longest, here {chars} characters: \"{name}\" would pass {limit} GiB. \
             Export the table as CSV."
        );
        return Err(too_large(sentence(&reason)));
    }
    Ok(format!("<U{chars}"))
}

/// The losses only the data shows.
fn late_losses(held: &[Held]) -> Vec<LossOwned> {
    let of = |n: u64, text: &str| {
        let text = format!("{n} {text}");
        (n > 0).then_some(LossOwned { place: Place::Track(0), kind: LossKind::NotHeld, text })
    };
    let lost = of(
        held.iter().map(|held| held.lost).sum(),
        "times are too far away for 64 bits of nanoseconds; they are written as missing.",
    );
    let cut = of(
        held.iter().map(|held| held.cut).sum(),
        "texts end with a NUL character, which NumPy leaves out when it reads them.",
    );
    lost.into_iter().chain(cut).collect()
}

impl Ending {
    /// Writes the next part of the first array; how many bytes. The array is gone once it is whole.
    fn part(&mut self, zip: &mut ZipWriter<OutFile>, rows: u64) -> Result<usize> {
        let Some(array) = self.arrays.front() else { return Ok(0) };
        let at = match self.at {
            Some(at) => at,
            None => {
                start(zip, &format!("{}.npy", array.name), true)?;
                put(zip, &header(&format!("'{}'", array.descr), &[rows])?)?;
                0
            }
        };
        let (written, to, is_whole) = match &array.cells {
            Cells::Fixed(bytes) => {
                let to = bytes.len().min(at + STEP_BYTES);
                put(zip, bytes.get(at..to).unwrap_or_default())?;
                (to - at, to, to == bytes.len())
            }
            Cells::Texts { text, ends, chars_max } => {
                let width = (*chars_max).max(1) * CHAR_BYTES;
                let to = ends.len().min(at + (STEP_BYTES / width).max(1));
                let bytes = utf32(text, (ends, at..to), width);
                put(zip, &bytes)?;
                (bytes.len(), to, to == ends.len())
            }
        };
        self.at = Some(to);
        if is_whole {
            self.arrays.pop_front();
            self.at = None;
        }
        Ok(written)
    }
}

/// The texts `rows` of `text`, which end at `ends`, each as UTF-32 filled with zeros to `width` bytes.
fn utf32(text: &str, (ends, rows): (&[usize], core::ops::Range<usize>), width: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() * width);
    let mut from = rows.start.checked_sub(1).and_then(|before| ends.get(before)).copied().unwrap_or(0);
    for to in ends.get(rows).unwrap_or_default() {
        let filled = out.len() + width;
        out.extend(text.get(from..*to).unwrap_or_default().chars().flat_map(|c| u32::from(c).to_le_bytes()));
        out.resize(filled, 0);
        from = *to;
    }
    out
}

impl Writer for Open {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Table(cells) = block.data else {
            return Err(bad_block("The block holds no rows."));
        };
        self.rows(&cells)
    }

    fn end(&mut self) -> Result<End> {
        let mut ending = match self.ending.take() {
            Some(ending) => ending,
            None => self.ending()?,
        };
        let zip = self.zip.as_mut().ok_or_else(|| failed("The archive is finished."))?;
        let mut written = 0;
        while written < STEP_BYTES && !ending.arrays.is_empty() {
            written += ending.part(zip, self.rows as u64)?;
        }
        if !ending.arrays.is_empty() {
            let done = (ending.count - ending.arrays.len()) * 1000 / ending.count;
            self.ending = Some(ending);
            return Ok(End::More { done_permille: u16::try_from(done).ok() });
        }
        facts(zip, &ending.facts)?;
        let zip = self.zip.take().ok_or_else(|| failed("The archive is finished."))?;
        zip.finish().map_err(failed)?;
        Ok(End::Done { losses: ending.losses })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str]) -> Vec<(String, String)> {
        let of = |name: &&str| ColumnOwned {
            name: (*name).to_owned(),
            unit: String::new(),
            description: String::new(),
            role: eventfull_export_module::api::Role::Value,
            kind: Kind::Bool,
        };
        let columns = columns(names.iter().map(of).collect());
        columns.into_iter().map(|column| (column.array, column.missing)).collect()
    }

    #[test]
    fn names_of_arrays_are_unique() {
        let pair = |array: &str, missing: &str| (array.to_owned(), missing.to_owned());
        assert_eq!(
            named(&["ack", "ack_missing", "ack", "facts", ""]),
            [
                pair("ack", "ack_missing_2"),
                pair("ack_missing", "ack_missing_missing"),
                pair("ack_2", "ack_2_missing"),
                pair("facts_2", "facts_2_missing"),
                pair("column", "column_missing"),
            ]
        );
    }

    #[test]
    fn a_name_leads_out_of_no_folder() {
        assert_eq!(file_name("../a\\b:c\n"), ".._a_b_c_");
        assert_eq!(file_name(&"é".repeat(NAME_CHARS_MAX + 1)).chars().count(), NAME_CHARS_MAX);
    }

    #[test]
    fn an_array_of_long_texts_is_refused_before_it_is_written() {
        assert_eq!(text_descr("Note", 0, 0), Ok("<U1".to_owned()));
        assert_eq!(text_descr("Note", 1 << 20, 1 << 10), Ok("<U1024".to_owned()), "4 GiB");
        assert!(text_descr("Note", (1 << 20) + 1, 1 << 10).is_err());
    }
}
