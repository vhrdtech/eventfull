//! XLSX for the exports of [eventfull_export_base] (CORE-222).
//!
//! The rows go into the archive as they come. A number that a spreadsheet would round is written as text.

mod cell;
mod gate;
mod workbook;

// zip deflates with it; the manifest picks its backend
use flate2 as _;

use eventfull_export_base::{
    ExportError, Format, FormatInfo, Head, Kind, Loss, LossKind, Options, Output, TableWriter, TimeForm, Uses, Wording, ratio_ends,
};

pub use workbook::{SHEET_ROWS_MAX, SHEETS_MAX};

/// An Excel workbook.
#[derive(Debug, Clone, Copy, Default)]
pub struct Xlsx;

static XLSX: FormatInfo = FormatInfo {
    id: "xlsx",
    label: "Excel",
    about: "A workbook with numbers as numbers and the parameters on a sheet of their own.",
    extension: "xlsx",
    uses: Uses {
        separator: false,
        decimal: false,
        line_end: false,
        units: true,
        time: true,
        decimals: true,
        provenance: true,
    },
};

impl Format for Xlsx {
    fn info(&self) -> &'static FormatInfo {
        &XLSX
    }

    fn losses(&self, head: &Head, options: &Options) -> Vec<Loss> {
        let words = Wording::new(head, *options);
        let columns = head.columns().iter().enumerate();
        columns
            .filter_map(|(n, column)| Some(Loss { column: Some(n), kind: loss(column.kind, &words)? }))
            .collect()
    }

    fn begin<'a>(&self, head: &'a Head, options: Options, out: Box<dyn Output + 'a>) -> Result<Box<dyn TableWriter + 'a>, ExportError> {
        Ok(Box::new(workbook::Workbook::begin(Wording::new(head, options), out)?))
    }
}

/// What a column of `kind` loses in a workbook. Decimals asked for only change how a cell is shown.
fn loss(kind: Kind, words: &Wording<'_>) -> Option<LossKind> {
    let long = LossKind::LongNumberAsText(cell::DIGITS_MAX);
    match kind {
        Kind::Int { min, max } => (!cell::fits(min) || !cell::fits(max)).then_some(long),
        Kind::Decimal { digits_max } => (digits_max > cell::DIGITS_MAX).then_some(long),
        Kind::Ratio { den } => (!den.is_power_of_two() && !ratio_ends(den)).then_some(LossKind::RatioToDouble),
        Kind::F32 | Kind::F64 => Some(LossKind::OutOfRangeAsText),
        Kind::Text { chars_max } => chars_max.is_none_or(|n| n > cell::TEXT_MAX).then_some(LossKind::TextCut(cell::TEXT_MAX)),
        Kind::Bytes { bytes_max } => bytes_max.is_none_or(|n| n > cell::TEXT_MAX / 2).then_some(LossKind::TextCut(cell::TEXT_MAX)),
        Kind::Time => match words.exact().time_loss() {
            Some(LossKind::RatioRounded) => Some(LossKind::RatioToDouble),
            None if words.time_form() == TimeForm::Absolute => Some(LossKind::DateAsText),
            loss => loss,
        },
        Kind::Bool => None,
    }
}
