//! The workbook: its sheets written one after the other, then the parts that name them.

use std::fmt::Write as _;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_export_host::{ExportError, Output, Rows, TableWriter, Units, Value, Wording};
use zip::ZipWriter;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;

use crate::cell::{self, Style, letters, push_escaped, push_text};
use crate::gate::{Gate, ShutOnDrop};

/// Rows of a sheet, the names over them included.
pub const SHEET_ROWS_MAX: u32 = 1_048_576;
/// Sheets of one table.
pub const SHEETS_MAX: usize = 64;
/// Bytes of a sheet's XML before the next one starts: a spreadsheet refuses a part of 4 GiB.
const SHEET_BYTES_MAX: u64 = 3 << 30;
/// Characters of a sheet's name.
const NAME_MAX: usize = 31;
/// The sheet of the facts.
const FACTS: &str = "Parameters";
/// Widths of a column, in characters.
const WIDTH: (usize, usize) = (12, 60);

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const CONTENT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/// A workbook being written.
pub(crate) struct Workbook<'a> {
    words: Wording<'a>,
    /// Before the archive, so that it is dropped first.
    shut: ShutOnDrop,
    zip: ZipWriter<Gate<Box<dyn Output + 'a>>>,
    /// The names of the sheets begun.
    sheets: Vec<String>,
    /// Rows and bytes in the sheet being written.
    rows: u32,
    bytes: u64,
    /// The letters of each column.
    columns: Vec<String>,
    /// The row being made, kept for its room.
    line: String,
}

impl<'a> Workbook<'a> {
    /// Begins the first sheet of the table.
    pub(crate) fn begin(words: Wording<'a>, out: Box<dyn Output + 'a>) -> Result<Self, ExportError> {
        let shut = Arc::new(AtomicBool::new(false));
        let mut book = Self {
            words,
            zip: ZipWriter::new(Gate::new(out, Arc::clone(&shut))),
            shut: ShutOnDrop(shut),
            sheets: Vec::new(),
            rows: 0,
            bytes: 0,
            columns: (0..words.head().columns().len()).map(letters).collect(),
            line: String::new(),
        };
        book.table_sheet()?;
        Ok(book)
    }

    /// Begins the next sheet of the table: its names, and its units where they have a row.
    fn table_sheet(&mut self) -> Result<(), ExportError> {
        let words = self.words;
        let columns = words.head().columns();
        let names: Vec<String> = columns.iter().map(|column| words.name(column)).collect();
        let above = if words.options().units == Units::Row { 2 } else { 1 };
        let name = sheet_name(words.head().title(), self.sheets.len() + 1);
        self.sheet(name, names.iter().map(|name| name.chars().count() + 2), above)?;
        self.row(names.iter().map(|name| (name.as_str(), Style::Name)))?;
        if above == 2 {
            self.row(columns.iter().map(|column| (words.unit(column), Style::Grey)))?;
        }
        Ok(())
    }

    /// Begins the sheet `name` with columns of `widths` and `above` rows that stay in view.
    fn sheet(&mut self, name: String, widths: impl Iterator<Item = usize>, above: u32) -> Result<(), ExportError> {
        self.sheets.push(name);
        self.part(&format!("xl/worksheets/sheet{}.xml", self.sheets.len()))?;
        (self.rows, self.bytes) = (0, 0);
        let mut head = format!(
            "{XML}<worksheet xmlns=\"{MAIN}\"><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"{above}\" topLeftCell=\"A{}\" \
             activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews><cols>",
            above + 1
        );
        for (n, width) in (1..).zip(widths) {
            let width = width.clamp(WIDTH.0, WIDTH.1);
            write!(head, "<col min=\"{n}\" max=\"{n}\" width=\"{width}\" customWidth=\"1\"/>").expect("a String takes every write");
        }
        head.push_str("</cols><sheetData>");
        self.write(&head)
    }

    /// Ends the sheet being written.
    fn end_sheet(&mut self) -> Result<(), ExportError> {
        self.write("</sheetData></worksheet>")
    }

    /// Writes a row of text cells; an empty text is an empty cell.
    fn row<'t>(&mut self, cells: impl Iterator<Item = (&'t str, Style)>) -> Result<(), ExportError> {
        self.begin_row();
        for (n, (text, style)) in cells.enumerate() {
            if !text.is_empty() {
                push_text(&mut self.line, &format!("{}{}", letters(n), self.rows), text, style);
            }
        }
        self.end_row()
    }

    /// Writes a row of `values` of a table worded by `words`.
    fn values(&mut self, values: &[Value], words: &Wording<'_>) -> Result<(), ExportError> {
        self.begin_row();
        let mut place = String::new();
        for (letters, value) in self.columns.iter().zip(values) {
            place.clear();
            write!(place, "{letters}{}", self.rows).expect("a String takes every write");
            cell::push(&mut self.line, &place, value, words);
        }
        self.end_row()
    }

    fn begin_row(&mut self) {
        self.rows += 1;
        self.line.clear();
        write!(self.line, "<row r=\"{}\">", self.rows).expect("a String takes every write");
    }

    fn end_row(&mut self) -> Result<(), ExportError> {
        self.line.push_str("</row>");
        let line = core::mem::take(&mut self.line);
        let written = self.write(&line);
        self.line = line;
        written
    }

    /// Writes the sheet of the facts and of what each column is.
    fn facts_sheet(&mut self) -> Result<(), ExportError> {
        self.end_sheet()?;
        let head = self.words.head();
        // Columns A to C, and values with every digit: the decimals asked for are the table's.
        let words = self.words.exact();
        self.sheet(FACTS.to_owned(), [28, 40, 12].into_iter(), 1)?;
        self.row([("Name", Style::Name), ("Value", Style::Name), ("Unit", Style::Name)].into_iter())?;
        for fact in head.facts() {
            self.begin_row();
            push_text(&mut self.line, &format!("A{}", self.rows), &fact.name, Style::Plain);
            cell::push(&mut self.line, &format!("B{}", self.rows), &fact.value, &words);
            let unit = words.fact_unit(fact);
            if !unit.is_empty() {
                push_text(&mut self.line, &format!("C{}", self.rows), unit, Style::Plain);
            }
            self.end_row()?;
        }
        self.row(core::iter::empty())?;
        self.row([("Column", Style::Name), ("What it holds", Style::Name), ("Unit", Style::Name)].into_iter())?;
        for column in head.columns() {
            let cells = [column.name.as_str(), column.description.as_str(), words.unit(column)];
            self.row(cells.into_iter().map(|text| (text, Style::Plain)))?;
        }
        Ok(())
    }

    /// Writes the parts that name the sheets.
    fn frame(&mut self) -> Result<(), ExportError> {
        let (mut types, mut sheets, mut links) = (String::new(), String::new(), String::new());
        for (n, name) in (1..).zip(&self.sheets) {
            let add = |to: &mut String, text: core::fmt::Arguments<'_>| to.write_fmt(text).expect("a String takes every write");
            add(
                &mut types,
                format_args!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"{CONTENT}.worksheet+xml\"/>"),
            );
            sheets.push_str("<sheet name=\"");
            push_escaped(&mut sheets, name);
            add(&mut sheets, format_args!("\" sheetId=\"{n}\" r:id=\"rId{n}\"/>"));
            add(
                &mut links,
                format_args!("<Relationship Id=\"rId{n}\" Type=\"{RELATIONS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"),
            );
        }
        let styles_id = self.sheets.len() + 1;
        let parts = [
            (
                "xl/workbook.xml",
                format!("<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONS}\"><sheets>{sheets}</sheets></workbook>"),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships xmlns=\"{PACKAGE}/relationships\">{links}<Relationship Id=\"rId{styles_id}\" \
                     Type=\"{RELATIONS}/styles\" Target=\"styles.xml\"/></Relationships>"
                ),
            ),
            ("xl/styles.xml", styles(self.words.options().decimals)),
            (
                "_rels/.rels",
                format!(
                    "<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" \
                     Type=\"{RELATIONS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
                ),
            ),
            (
                "[Content_Types].xml",
                format!(
                    "<Types xmlns=\"{PACKAGE}/content-types\"><Default Extension=\"rels\" \
                     ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" \
                     ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" \
                     ContentType=\"{CONTENT}.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" \
                     ContentType=\"{CONTENT}.styles+xml\"/>{types}</Types>"
                ),
            ),
        ];
        for (name, text) in parts {
            self.part(name)?;
            self.write(XML)?;
            self.write(&text)?;
        }
        Ok(())
    }

    /// Begins the part `name` of the archive. Its date is the archive's first, so that equal tables give equal files.
    fn part(&mut self, name: &str) -> Result<(), ExportError> {
        let options = SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
        self.zip.start_file(name, options).map_err(refused)
    }

    fn write(&mut self, text: &str) -> Result<(), ExportError> {
        self.bytes += text.len() as u64;
        Ok(self.zip.write_all(text.as_bytes())?)
    }
}

impl TableWriter for Workbook<'_> {
    fn rows(&mut self, rows: &Rows) -> Result<(), ExportError> {
        let words = self.words;
        for row in rows.iter() {
            if self.rows == SHEET_ROWS_MAX || self.bytes >= SHEET_BYTES_MAX {
                if self.sheets.len() == SHEETS_MAX {
                    return Err(ExportError::TooLarge("64 sheets of 1048576 rows"));
                }
                self.end_sheet()?;
                self.table_sheet()?;
            }
            self.values(row, &words)?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), ExportError> {
        if self.words.options().provenance {
            self.facts_sheet()?;
        }
        self.end_sheet()?;
        self.frame()?;
        let Self { shut, zip, .. } = *self;
        zip.finish().map_err(refused)?;
        drop(shut);
        Ok(())
    }
}

/// The error of the archive as an export's: a refused write stays one.
fn refused(error: ZipError) -> ExportError {
    match error {
        ZipError::Io(error) => ExportError::Write(error),
        other => ExportError::Encode(Box::new(other)),
    }
}

/// The name of sheet `n` of the table `title`: without the characters a sheet's name may not have, at most
/// [NAME_MAX] long, and never that of the facts.
fn sheet_name(title: &str, n: usize) -> String {
    let clean: String = title.chars().map(|c| if c.is_control() || "[]:*?/\\".contains(c) { ' ' } else { c }).collect();
    // A name may not start or end with an apostrophe, and one is reserved.
    let clean = clean.trim_matches([' ', '\'']);
    let taken = clean.is_empty() || clean.eq_ignore_ascii_case(FACTS) || clean.eq_ignore_ascii_case("History");
    let base = if taken { "Table" } else { clean };
    let tail = if n == 1 { String::new() } else { format!(" {n}") };
    let mut name = String::new();
    let mut units = tail.len();
    for c in base.chars() {
        units += c.len_utf16();
        if units > NAME_MAX {
            break;
        }
        name.push(c);
    }
    name.truncate(name.trim_end_matches([' ', '\'']).len());
    name + &tail
}

/// The styles, in the order of [Style].
fn styles(decimals: Option<u8>) -> String {
    let shown = match decimals {
        None | Some(0) => "0".to_owned(),
        Some(n) => format!("0.{}", "0".repeat(usize::from(n))),
    };
    let font = |bold: &str, colour: &str| format!("<font>{bold}<sz val=\"11\"/>{colour}<name val=\"Calibri\"/></font>");
    let look = |format: u32, font: u32| {
        format!(
            "<xf numFmtId=\"{format}\" fontId=\"{font}\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\" applyFont=\"1\"/>"
        )
    };
    format!(
        "<styleSheet xmlns=\"{MAIN}\"><numFmts count=\"1\"><numFmt numFmtId=\"164\" formatCode=\"{shown}\"/></numFmts>\
         <fonts count=\"3\">{}{}{}</fonts>\
         <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
         <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
         <cellXfs count=\"5\">{}{}{}{}{}</cellXfs></styleSheet>",
        font("", ""),
        font("<b/>", ""),
        font("", "<color rgb=\"FF808080\"/>"),
        look(0, 0),
        look(0, 1),
        look(0, 2),
        look(1, 0),
        look(164, 0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_has_a_name_a_spreadsheet_takes() {
        assert_eq!(sheet_name("Spectrum", 1), "Spectrum");
        assert_eq!(sheet_name("a/b: [c]?", 2), "a b   c 2");
        assert_eq!(sheet_name("parameters", 1), "Table");
        assert_eq!(sheet_name("''", 1), "Table");
        assert_eq!(sheet_name(&"x".repeat(40), 12), format!("{} 12", "x".repeat(28)));
        assert_eq!(sheet_name(&"🎵".repeat(40), 1).encode_utf16().count(), 30);
    }
}
