//! XLSX as a format of [eventfull_export_module] (CORE-222).
//!
//! The rows go into the archive as they come. A number that a spreadsheet would round is written as text.

mod cell;
mod workbook;

// zip deflates with it; the manifest picks its backend
use flate2 as _;

use eventfull_export_module::api::{
    ColumnOwned, FactOwned, FilePlanOwned, FormatInfoOwned, Kind, LossOwned, Place, Preview, RequestOwned, ScalarOwned, ShapeKind,
    ShapeOwned, Takes, VerdictOwned,
};
use eventfull_export_module::settings::{DecimalSign, Group as _, OriginSettings, TimeForm, Units, ValueSettings, read};
use eventfull_export_module::text::{Wording, ratio_ends};
use eventfull_export_module::{Files, Format, Result, Writer, losses, unfit};

use cell::Look;
pub use workbook::{SHEET_ROWS_MAX, SHEETS_MAX};

/// An Excel workbook.
#[derive(Debug, Clone, Copy, Default)]
pub struct Xlsx;

impl Format for Xlsx {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "xlsx".to_owned(),
            label: "Excel".to_owned(),
            about: "A workbook with numbers as numbers and the parameters on a sheet of their own.".to_owned(),
            extensions: vec!["xlsx".to_owned()],
            media_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Table, tracks_max: 1 }],
            preview: Preview::Rows,
            settings: vec![ValueSettings::ID.to_owned(), OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let sheets = Sheets::of(request.clone())?;
        let columns = (0_u16..).zip(&sheets.columns);
        let losses = columns.filter_map(|(part, column)| loss(column.kind, Place::Part { track: 0, part }, &sheets.look.words));
        Ok(VerdictOwned {
            losses: losses.collect(),
            files: vec![FilePlanOwned { suffix: String::new(), extension: "xlsx".to_owned() }],
            about: sheets.about(),
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let book = workbook::Workbook::begin(Sheets::of(request)?, files.file(0))?;
        Ok(Box::new(workbook::Open(Some(book))))
    }
}

/// What a workbook holds but for its rows.
pub(crate) struct Sheets {
    title: String,
    columns: Vec<ColumnOwned>,
    /// How many rows come, where known.
    rows: Option<u64>,
    /// The facts of the whole export, then those of the table, whose times lie on its clock.
    export_facts: Vec<FactOwned>,
    facts: Vec<FactOwned>,
    look: Look,
    values: ValueSettings,
    with_facts: bool,
}

impl Sheets {
    /// What the workbook will be, where the rows are counted.
    fn about(&self) -> Vec<FactOwned> {
        let Some(rows) = self.rows else { return Vec::new() };
        let sheets = rows.div_ceil(rows_a_sheet(self.values.units)).max(1);
        let said = |name: &str, count: u64| FactOwned {
            name: name.to_owned(),
            value: ScalarOwned::Int(count.into()),
            unit: String::new(),
        };
        vec![said("Rows", rows), said("Sheets of rows", sheets)]
    }

    fn of(request: RequestOwned) -> Result<Self> {
        let values: ValueSettings = read(&request)?;
        let origin: OriginSettings = read(&request)?;
        let Some(track) = request.tracks.into_iter().next() else {
            return Err(unfit(Place::Export, "There is no table to write."));
        };
        let ShapeOwned::Table { columns, rows } = track.shape else {
            return Err(unfit(Place::Track(0), "The track is no table."));
        };
        let most = SHEETS_MAX as u64 * rows_a_sheet(values.units);
        if let Some(rows) = rows.filter(|rows| *rows > most) {
            let reason = format!("The table has {rows} rows, and a workbook holds at most {most}. Export a shorter span, or CSV.");
            return Err(unfit(Place::Track(0), reason));
        }
        Ok(Self {
            rows,
            title: request.title,
            columns,
            export_facts: request.facts,
            facts: track.facts,
            look: Look {
                words: Wording::new(track.clock, values, DecimalSign::Point),
                clock: track.clock,
                decimals: values.decimals.is_some(),
            },
            values,
            with_facts: origin.facts,
        })
    }
}

/// The rows of a table that one sheet holds under the names, and under the units where they have a row.
const fn rows_a_sheet(units: Units) -> u64 {
    let above = if matches!(units, Units::Row) { 2 } else { 1 };
    SHEET_ROWS_MAX as u64 - above
}

/// What a column of `kind` loses in a workbook. Decimals asked for only change how a cell is shown.
fn loss(kind: Kind, place: Place, words: &Wording) -> Option<LossOwned> {
    let long = || losses::long_number_as_text(place, cell::DIGITS_MAX);
    let cut = || losses::text_cut(place, cell::TEXT_MAX);
    match kind {
        Kind::Int { min, max } => (!cell::fits(min) || !cell::fits(max)).then(long),
        Kind::Decimal { digits_max } => (digits_max > cell::DIGITS_MAX).then(long),
        Kind::Ratio { den } => (!den.is_power_of_two() && !ratio_ends(den)).then(|| losses::ratio_to_double(place)),
        Kind::F32 | Kind::F64 => Some(losses::out_of_range_as_text(place)),
        Kind::Text { chars_max } => chars_max.is_none_or(|n| n > cell::TEXT_MAX).then(cut),
        Kind::Bytes { bytes_max } => bytes_max.is_none_or(|n| n > cell::TEXT_MAX / 2).then(cut),
        Kind::Time => match words.exact().time_loss(place) {
            // a cell holds the nearest double, not the digits of a text
            Some(loss) if loss == losses::ratio_rounded(place) => Some(losses::ratio_to_double(place)),
            None if words.time_form() == TimeForm::Absolute => Some(losses::date_as_text(place)),
            loss => loss,
        },
        Kind::Bool | Kind::Unknown(_) => None,
    }
}
