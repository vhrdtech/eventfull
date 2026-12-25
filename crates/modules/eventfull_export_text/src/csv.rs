//! CSV as RFC 4180 has it, and the same table with tabs for a clipboard.

use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, ColumnOwned, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, Kind, Place, Preview, RequestOwned, ShapeKind,
    ShapeOwned, Takes, VerdictOwned,
};
use eventfull_export_module::settings::{
    CsvSettings, DecimalSign, Group as _, OriginSettings, Separator, TextSettings, Units, ValueSettings, read, refused,
};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, unfit};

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

impl Format for Csv {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "csv".to_owned(),
            label: "CSV".to_owned(),
            about: "Text, a line per row. Every spreadsheet and script reads it.".to_owned(),
            extensions: vec!["csv".to_owned()],
            media_type: "text/csv".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Table, tracks_max: 1 }],
            preview: Preview::Rows,
            settings: [CsvSettings::ID, TextSettings::ID, ValueSettings::ID, OriginSettings::ID]
                .map(str::to_owned)
                .to_vec(),
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        verdict(request, separator(request)?, "csv")
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let separator = separator(&request)?;
        Ok(Box::new(Lines::begin(request, separator, files.file(0))?))
    }
}

impl Format for Tsv {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "tsv".to_owned(),
            label: "Tab-separated text".to_owned(),
            about: "Text with tabs, which a spreadsheet pastes as cells.".to_owned(),
            extensions: vec!["tsv".to_owned()],
            media_type: "text/tab-separated-values".to_owned(),
            settings: [TextSettings::ID, ValueSettings::ID, OriginSettings::ID].map(str::to_owned).to_vec(),
            ..Csv.info()
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        verdict(request, Separator::Tab, "tsv")
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        Ok(Box::new(Lines::begin(request, Separator::Tab, files.file(0))?))
    }
}

/// The separator set for a CSV file.
fn separator(request: &RequestOwned) -> Result<Separator> {
    Ok(read::<CsvSettings>(request)?.separator)
}

/// What text does not hold exactly of the table of `request`.
fn verdict(request: &RequestOwned, separator: Separator, extension: &str) -> Result<VerdictOwned> {
    let table = Table::of(request.clone(), separator)?;
    let loss = |(part, column): (u16, &ColumnOwned)| {
        let place = Place::Part { track: 0, part };
        match column.kind {
            Kind::Text { .. } => Some(losses::formula_mark(place)),
            kind => table.words.loss(kind, place),
        }
    };
    Ok(VerdictOwned {
        losses: (0..).zip(&table.columns).filter_map(loss).collect(),
        files: vec![FilePlanOwned { suffix: String::new(), extension: extension.to_owned() }],
        about: Vec::new(),
    })
}

/// The table of a request and how it is written.
struct Table {
    columns: Vec<ColumnOwned>,
    /// The facts of the whole export, then those of the table, whose times lie on its clock.
    export_facts: Vec<FactOwned>,
    facts: Vec<FactOwned>,
    words: Wording,
    separator: char,
    line_end: &'static str,
    units: Units,
    with_facts: bool,
}

impl Table {
    fn of(request: RequestOwned, separator: Separator) -> Result<Self> {
        let text: TextSettings = read(&request)?;
        let values: ValueSettings = read(&request)?;
        let origin: OriginSettings = read(&request)?;
        if separator == Separator::Comma && text.decimal_sign == DecimalSign::Comma {
            let reason = "A comma cannot be both the separator and the decimal sign.";
            return Err(refused::<TextSettings>("decimal_sign", reason));
        }
        let Some(track) = request.tracks.into_iter().next() else {
            return Err(unfit(Place::Export, "There is no table to write."));
        };
        let ShapeOwned::Table { columns, .. } = track.shape else {
            return Err(unfit(Place::Track(0), "The track is no table."));
        };
        Ok(Self {
            columns,
            export_facts: request.facts,
            facts: track.facts,
            words: Wording::new(track.clock, values, text.decimal_sign),
            separator: separator.char(),
            line_end: text.line_end.text(),
            units: values.units,
            with_facts: origin.facts,
        })
    }
}

/// A table being written as lines of cells.
struct Lines {
    words: Wording,
    kinds: Vec<Kind>,
    separator: char,
    line_end: &'static str,
    out: OutFile,
    /// The lines of a block, kept for their room.
    text: String,
}

impl Lines {
    /// Writes the facts, the names and the units.
    fn begin(request: RequestOwned, separator: Separator, out: OutFile) -> Result<Self> {
        let table = Table::of(request, separator)?;
        let mut lines = Self {
            words: table.words,
            kinds: table.columns.iter().map(|column| column.kind).collect(),
            separator: table.separator,
            line_end: table.line_end,
            out,
            text: String::new(),
        };
        if table.with_facts {
            for fact in &table.export_facts {
                lines.fact(fact, &Wording::of_export());
            }
            for fact in &table.facts {
                // A fact is as exact as it was given: the decimals asked for are the columns'.
                lines.fact(fact, &table.words.exact());
            }
        }
        lines.texts(table.columns.iter().map(|column| table.words.name(column)));
        if table.units == Units::Row {
            lines.texts(table.columns.iter().map(|column| table.words.unit(column).to_owned()));
        }
        lines.write()?;
        Ok(lines)
    }

    /// Adds a fact as a line of its own, which a reader skips as a comment.
    fn fact(&mut self, fact: &FactOwned, words: &Wording) {
        let value = words.text(Cell::from(&fact.value)).unwrap_or_else(|| NOT_RECORDED.to_owned());
        let unit = words.fact_unit(fact);
        let gap = if unit.is_empty() { "" } else { " " };
        let text = format!("{}: {value}{gap}{unit}", fact.name).replace(['\r', '\n'], " ");
        self.text.push(FACT);
        self.text.push(' ');
        self.text.push_str(&text);
        self.text.push_str(self.line_end);
    }

    /// Adds a line of text cells.
    fn texts(&mut self, cells: impl Iterator<Item = String>) {
        for (n, cell) in cells.enumerate() {
            if n > 0 {
                self.text.push(self.separator);
            }
            self.quoted(&cell);
        }
        self.text.push_str(self.line_end);
    }

    /// Adds `cell`.
    fn cell(&mut self, cell: Cell<'_>) {
        match cell {
            Cell::Text("") => self.text.push_str("\"\""),
            Cell::Text(text) => self.quoted(text),
            _ => {
                if !self.words.write(cell, &mut self.text) {
                    self.text.push_str(NOT_RECORDED);
                }
            }
        }
    }

    /// Adds `text` as a cell: marked where a spreadsheet would run it, in quotes where the line needs them.
    fn quoted(&mut self, text: &str) {
        let marked = text.starts_with(FORMULA_STARTS);
        let quoted = text == NOT_RECORDED
            || text.starts_with([FACT, ' '])
            || text.ends_with(' ')
            || text.contains(['"', '\r', '\n', self.separator]);
        if quoted {
            self.text.push('"');
        }
        if marked {
            self.text.push(QUOTE);
        }
        if quoted {
            self.text.push_str(&text.replace('"', "\"\""));
            self.text.push('"');
        } else {
            self.text.push_str(text);
        }
    }

    /// Writes the lines made and starts the next.
    fn write(&mut self) -> Result<()> {
        self.out.write_all(self.text.as_bytes()).map_err(failed)?;
        self.text.clear();
        Ok(())
    }
}

impl Writer for Lines {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Table(columns) = block.data else {
            return Err(bad_block("Not a block of a table."));
        };
        let kinds = core::mem::take(&mut self.kinds);
        for row in 0..columns.first().map_or(0, |cells| cells.values.len()) {
            for (n, (kind, cells)) in kinds.iter().zip(&columns).enumerate() {
                if n > 0 {
                    self.text.push(self.separator);
                }
                self.cell(Cell::of(*kind, cells, row));
            }
            self.text.push_str(self.line_end);
        }
        self.kinds = kinds;
        self.write()
    }

    fn end(&mut self) -> Result<End> {
        Ok(End::Done { losses: vec![] })
    }
}
