//! CSV as RFC 4180 has it, and the same table with tabs for a clipboard.

use std::io::Write;

use crate::{
    ExportError, Fact, Format, FormatInfo, Head, Kind, Loss, LossKind, Options, Output, Rows, Separator, TableWriter, Units, Uses, Value,
    Wording, ratio_ends,
};

/// The cell of a value that was not recorded. A text of the same letters is written in quotes.
pub const NOT_RECORDED: &str = "n/a";
/// Characters a spreadsheet may take to start a formula, and the mark that stops it.
const FORMULA_STARTS: [char; 7] = ['=', '+', '-', '@', '\t', '\r', QUOTE];
const QUOTE: char = '\'';
/// What starts a line of facts above the table.
const FACT: char = '#';

/// Comma-separated values.
#[derive(Debug, Clone, Copy, Default)]
pub struct Csv;

/// Tab-separated values, which spreadsheets paste as cells.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tsv;

static CSV: FormatInfo = FormatInfo {
    id: "csv",
    label: "CSV",
    about: "Text, a line per row. Every spreadsheet and script reads it.",
    extension: "csv",
    uses: CSV_USES,
};

static TSV: FormatInfo = FormatInfo {
    id: "tsv",
    label: "Tab-separated text",
    about: "Text with tabs, which a spreadsheet pastes as cells.",
    extension: "tsv",
    uses: Uses { separator: false, ..CSV_USES },
};
const CSV_USES: Uses = Uses {
    separator: true,
    decimal: true,
    line_end: true,
    units: true,
    time: true,
    decimals: true,
    provenance: true,
};

impl Format for Csv {
    fn info(&self) -> &'static FormatInfo {
        &CSV
    }

    fn losses(&self, head: &Head, options: &Options) -> Vec<Loss> {
        losses(head, options)
    }

    fn begin<'a>(&self, head: &'a Head, options: Options, out: Box<dyn Output + 'a>) -> Result<Box<dyn TableWriter + 'a>, ExportError> {
        Ok(Box::new(Lines::begin(head, options, out)?))
    }
}

impl Format for Tsv {
    fn info(&self) -> &'static FormatInfo {
        &TSV
    }

    fn losses(&self, head: &Head, options: &Options) -> Vec<Loss> {
        losses(head, options)
    }

    fn begin<'a>(&self, head: &'a Head, options: Options, out: Box<dyn Output + 'a>) -> Result<Box<dyn TableWriter + 'a>, ExportError> {
        Ok(Box::new(Lines::begin(head, Options { separator: Separator::Tab, ..options }, out)?))
    }
}

/// What text does not hold exactly of a table under `head`.
fn losses(head: &Head, options: &Options) -> Vec<Loss> {
    let mut found = Vec::new();
    for (n, column) in head.columns().iter().enumerate() {
        found.extend(column_loss(column.kind, head, options).map(|kind| Loss { column: Some(n), kind }));
    }
    found
}

/// What text does not hold exactly of a column of `kind`.
fn column_loss(kind: Kind, head: &Head, options: &Options) -> Option<LossKind> {
    let rounded = options.decimals.map(LossKind::Decimals);
    match kind {
        Kind::Decimal { .. } | Kind::F32 | Kind::F64 => rounded,
        Kind::Bool | Kind::Int { .. } | Kind::Bytes { .. } | Kind::Ratio { den: 1 } => None,
        Kind::Ratio { den } => rounded.or_else(|| (!ratio_ends(den)).then_some(LossKind::RatioRounded)),
        Kind::Text { .. } => Some(LossKind::FormulaMark),
        Kind::Time => Wording::new(head, *options).time_loss(),
    }
}

/// A table being written as lines of cells.
struct Lines<'a> {
    words: Wording<'a>,
    out: Box<dyn Output + 'a>,
    /// The line being made, kept for its room.
    line: String,
}

impl<'a> Lines<'a> {
    /// Writes the facts, the names and the units.
    fn begin(head: &'a Head, options: Options, out: Box<dyn Output + 'a>) -> Result<Self, ExportError> {
        let words = Wording::new(head, options);
        let mut lines = Self { words, out, line: String::new() };
        if options.provenance {
            for fact in head.facts() {
                lines.fact(fact)?;
            }
        }
        lines.texts(head.columns().iter().map(|column| words.name(column)))?;
        if options.units == Units::Row {
            lines.texts(head.columns().iter().map(|column| words.unit(column).to_owned()))?;
        }
        Ok(lines)
    }

    /// Writes a fact as a line of its own, which a reader skips as a comment.
    fn fact(&mut self, fact: &'a Fact) -> Result<(), ExportError> {
        // A fact is as exact as it was given: the decimals asked for are the columns'.
        let value = self.words.exact().text(&fact.value).unwrap_or_else(|| NOT_RECORDED.to_owned());
        let unit = self.words.fact_unit(fact);
        let gap = if unit.is_empty() { "" } else { " " };
        let text = format!("{}: {value}{gap}{unit}", fact.name).replace(['\r', '\n'], " ");
        self.line.push(FACT);
        self.line.push(' ');
        self.line.push_str(&text);
        self.end_line()
    }

    /// Writes a line of text cells.
    fn texts(&mut self, cells: impl Iterator<Item = String>) -> Result<(), ExportError> {
        for (n, cell) in cells.enumerate() {
            if n > 0 {
                self.line.push(self.words.options().separator.char());
            }
            self.text(&cell);
        }
        self.end_line()
    }

    /// Adds `value` as a cell.
    fn cell(&mut self, value: &Value) {
        match value {
            Value::Text(text) if text.is_empty() => self.line.push_str("\"\""),
            Value::Text(text) => self.text(text),
            _ => self.line.push_str(self.words.text(value).as_deref().unwrap_or(NOT_RECORDED)),
        }
    }

    /// Adds `text` as a cell: marked where a spreadsheet would run it, in quotes where the line needs them.
    fn text(&mut self, text: &str) {
        let marked = text.starts_with(FORMULA_STARTS);
        let separator = self.words.options().separator.char();
        let quoted =
            text == NOT_RECORDED || text.starts_with([FACT, ' ']) || text.ends_with(' ') || text.contains(['"', '\r', '\n', separator]);
        if quoted {
            self.line.push('"');
        }
        if marked {
            self.line.push(QUOTE);
        }
        if quoted {
            self.line.push_str(&text.replace('"', "\"\""));
            self.line.push('"');
        } else {
            self.line.push_str(text);
        }
    }

    /// Writes the line made and starts the next.
    fn end_line(&mut self) -> Result<(), ExportError> {
        self.line.push_str(self.words.options().line_end.text());
        self.out.write_all(self.line.as_bytes())?;
        self.line.clear();
        Ok(())
    }
}

impl TableWriter for Lines<'_> {
    fn rows(&mut self, rows: &Rows) -> Result<(), ExportError> {
        for row in rows.iter() {
            for (n, value) in row.iter().enumerate() {
                if n > 0 {
                    self.line.push(self.words.options().separator.char());
                }
                self.cell(value);
            }
            self.end_line()?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), ExportError> {
        self.out.flush()?;
        Ok(())
    }
}
