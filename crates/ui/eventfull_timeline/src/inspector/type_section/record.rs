//! The `ww_self` tab: an entry of a type's definition as the file keeps it. Nothing in it is worded here: every name
//! and number is the record's own.

use std::fmt::Write as _;

use egui::{FontFamily, FontId, Frame, ScrollArea, Ui};
use eventfull_view::group_digits;
use eventfull_view::inspect::type_tree::{
    Around, CRATES_MAX, EntryNo, FieldAt, Kept, KeptPart, NamedEntry, RECORD_ROWS_MAX, RECORD_TEXT_BYTES_MAX, Record, RecordField,
    RecordKind, SavedType,
};
use ve_theme::segments::{Segment, Segments};

use super::DASH;
use crate::inspector::parts::{self, Cell, Look, Row, RowRole, Table, TableClick};
use crate::theme::{FAMILY_MONO, Theme};

/// The least width of each of the page's two columns; narrower, they stand one under the other.
const COLUMN_MIN_PX: f32 = 380.0;
/// Between the two columns.
const COLUMN_GAP_PX: f32 = 24.0;
/// The least width of the text of a field beside a wide table.
const TEXT_MIN_PX: f32 = 240.0;
/// The height of the text of a field.
const TEXT_PX: f32 = 420.0;
/// Around the text of a field.
const TEXT_PAD: i8 = 10;
/// The bytes of a signature shown at its start and at its end.
const SIGNATURE_ENDS: (usize, usize) = (4, 2);
/// The most entries a person can go back through.
const TRAIL_MAX: usize = 64;

/// The page over one entry of a definition.
#[derive(Debug)]
pub(super) struct RecordPage {
    /// The entries gone through to the one shown, the last one before it at the end.
    trail: Vec<(EntryNo, String)>,
    /// The stream or property whose path told the type; None for a type the track names.
    item: Option<(String, Table)>,
    around: Around,
    crates: Table,
    /// The entry shown; None where the definition has no such entry.
    shown: Option<Shown>,
}

/// An entry shown.
#[derive(Debug)]
struct Shown {
    record: Record,
    fields: Table,
    /// The field each row of [`Self::fields`] is.
    places: Vec<Option<FieldAt>>,
    names: Table,
    picked: Option<FieldAt>,
    /// What the text is of, and it, a string a line.
    text: (String, Vec<String>),
    /// Whether the text goes on past its limit.
    text_cut: bool,
}

/// What a click on the page goes to.
enum Go {
    To(EntryNo),
    Back,
}

impl RecordPage {
    /// The page of `saved`, at the type's own entry.
    pub(super) fn new(saved: &SavedType) -> Self {
        let around = saved.around();
        Self {
            trail: Vec::new(),
            crates: Table::new([""; 2], None, crate_rows(&around)),
            item: saved.item().map(|item| {
                let row = Row::plain([
                    Cell::new("kept as", Look::Words),
                    kept_cell(&item.kept),
                    Cell::new(item.reads_as, Look::Dim),
                ]);
                (item.name, Table::new([""; 3], None, vec![row]))
            }),
            shown: saved.entry().and_then(|no| Shown::new(saved, no, &around)),
            around,
        }
    }

    /// Draws the page of `saved`.
    pub(super) fn ui(&mut self, ui: &mut Ui, theme: &Theme, saved: &SavedType) {
        let mut go = None;
        if let Some((no, name)) = self.trail.last() {
            ui.add_space(theme.sizes.text_ui_px);
            let back = Segment::text(format!("Back to {} {name}", no.0), "The entry shown before this one");
            let back = Segments::new("inspector-record-back").actions([((), back)]).look(theme.segment_look());
            go = back.show(ui).picked.map(|()| Go::Back);
        }
        if let Some((name, table)) = &mut self.item {
            parts::heading(ui, theme, name, "as its API keeps it");
            if let Some(TableClick::Link(no)) = table.show(ui, theme, "record-item") {
                go = Some(Go::To(EntryNo(no)));
            }
        }
        if let Some(shown) = &mut self.shown {
            let (title, beside) = title_of(&shown.record);
            parts::heading(ui, theme, &title, &beside);
            match shown.fields.show(ui, theme, "record-fields") {
                Some(TableClick::Link(no)) => go = Some(Go::To(EntryNo(no))),
                Some(TableClick::Row(i)) => {
                    let at = shown.places.get(i).copied().flatten();
                    shown.pick(saved, if at == shown.picked { None } else { at });
                }
                None => {}
            }
            let room = ui.available_width();
            let around = (&self.around, &mut self.crates);
            if room >= 2.0 * COLUMN_MIN_PX + COLUMN_GAP_PX {
                let each = (room - COLUMN_GAP_PX) / 2.0;
                ui.add_space(parts::HEADING_ABOVE_PX);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = COLUMN_GAP_PX;
                    let left = ui.vertical(|ui| {
                        ui.set_max_width(each);
                        let to = shown.names_ui(ui, theme);
                        around_ui(ui, theme, around);
                        to
                    });
                    go = left.inner.or(go.take());
                    ui.vertical(|ui| {
                        // a table wider than its half takes from the text, which scrolls
                        ui.set_max_width((room - left.response.rect.width() - COLUMN_GAP_PX).max(TEXT_MIN_PX));
                        shown.text_ui(ui, theme);
                    });
                });
            } else {
                go = shown.names_ui(ui, theme).or(go);
                shown.text_ui(ui, theme);
                around_ui(ui, theme, around);
            }
            if shown.record.cut {
                parts::quiet(ui, theme, &cut_text());
            }
        } else {
            let why = if self.item.is_some() && self.trail.is_empty() {
                "A built-in type: no entry defines it."
            } else {
                "The definition has no entry of this number."
            };
            parts::quiet(ui, theme, why);
            around_ui(ui, theme, (&self.around, &mut self.crates));
        }
        parts::quiet(ui, theme, "Every name and number here is the record's own. A number leads to its entry.");
        if let Some(go) = go {
            self.go(saved, &go);
            ui.ctx().request_repaint();
        }
    }

    fn go(&mut self, saved: &SavedType, go: &Go) {
        let to = match go {
            Go::To(no) => {
                if let Some(shown) = &self.shown {
                    if self.trail.len() == TRAIL_MAX {
                        self.trail.remove(0);
                    }
                    self.trail.push((shown.record.no, shown.record.name.clone()));
                }
                Some(*no)
            }
            Go::Back => self.trail.pop().map(|(no, _)| no),
        };
        if let Some(no) = to {
            self.shown = Shown::new(saved, no, &self.around);
        }
    }
}

impl Shown {
    fn new(saved: &SavedType, no: EntryNo, around: &Around) -> Option<Self> {
        let record = saved.record(no)?;
        let mut shown = Self {
            fields: Table::default(),
            places: Vec::new(),
            names: Table::new(
                ["", "name", "crate", "kept as", "signature"],
                None,
                record.names.iter().map(|n| name_row(n, around)).collect(),
            ),
            picked: None,
            text: (String::new(), Vec::new()),
            text_cut: false,
            record,
        };
        shown.pick(saved, None);
        Some(shown)
    }

    /// Picks the field `at`, or the whole entry.
    fn pick(&mut self, saved: &SavedType, at: Option<FieldAt>) {
        self.picked = at;
        let (rows, places) = field_rows(&self.record.kind, at);
        self.fields = Table::new(["field", "type as kept", "reads as", "default", "since", "slot"], Some(2), rows);
        self.places = places;
        let kept = match at {
            Some(at) => saved.field_text(self.record.no, at),
            None => saved.entry_text(self.record.no),
        };
        let name = self
            .places
            .iter()
            .position(|p| p.is_some() && *p == at)
            .and_then(|i| self.fields.rows().get(i)?.cells.first())
            .map_or_else(|| self.record.name.clone(), Cell::text);
        self.text_cut = kept.as_ref().is_some_and(|t| t.cut);
        self.text = (name, kept.map_or_else(Vec::new, |t| t.text.lines().map(ToOwned::to_owned).collect()));
    }

    /// The entries the fields name.
    fn names_ui(&mut self, ui: &mut Ui, theme: &Theme) -> Option<Go> {
        if self.names.rows().is_empty() {
            return None;
        }
        parts::heading(ui, theme, "Types it names", "");
        match self.names.show(ui, theme, "record-names") {
            Some(TableClick::Link(no)) => Some(Go::To(EntryNo(no))),
            _ => None,
        }
    }

    /// The text of the field picked, or of the entry: its lines in sight.
    fn text_ui(&self, ui: &mut Ui, theme: &Theme) {
        let (name, lines) = &self.text;
        let about = if self.picked.is_some() {
            "one field of the entry"
        } else {
            "the whole entry; a click on a field shows it alone"
        };
        parts::heading(ui, theme, &format!("{name}, as text"), about);
        let copy = Segment::text("Copy all", "Copies the text, also what is out of sight");
        let copy = Segments::new("inspector-record-copy").actions([((), copy)]).look(theme.segment_look()).show(ui);
        if copy.picked.is_some() {
            ui.ctx().copy_text(lines.join("\n"));
        }
        ui.add_space(theme.sizes.text_ui_px / 2.0);
        let font = FontId::new(theme.sizes.text_label_px, FontFamily::Name(FAMILY_MONO.into()));
        let height = ui.painter().layout_no_wrap("0".to_owned(), font.clone(), theme.colors.ink2).size().y;
        Frame::new().fill(theme.colors.surface).inner_margin(TEXT_PAD).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::both()
                .id_salt(("inspector-record-text", self.record.no.0))
                .max_height(TEXT_PX)
                .min_scrolled_height(TEXT_PX)
                .auto_shrink([false, true])
                .show_rows(ui, height, lines.len(), |ui, seen| {
                    for line in lines.get(seen).unwrap_or_default() {
                        let text = egui::RichText::new(line).font(font.clone()).color(theme.colors.ink2);
                        ui.add(egui::Label::new(text).extend());
                    }
                });
        });
        if self.text_cut {
            let limit = eventfull_view::amount::Size(RECORD_TEXT_BYTES_MAX as u64);
            parts::quiet(ui, theme, &format!("The text is longer: this is its first {limit}."));
        }
    }
}

/// The definition the entries are in.
fn around_ui(ui: &mut Ui, theme: &Theme, (around, crates): (&Around, &mut Table)) {
    let v = &around.ww_self;
    let about = format!("ww_self {}.{}.{}, {} types", v.major.0, v.minor.0, v.patch.0, group_digits(around.types.get()));
    parts::heading(ui, theme, "The definition around it", &about);
    crates.show(ui, theme, "record-crates");
    if around.cut {
        parts::quiet(
            ui,
            theme,
            &format!("It names more crates: these are its first {}.", group_digits(CRATES_MAX as u64)),
        );
    }
}

/// An entry's number, kind and name, and beside them what it says of the type as a whole.
fn title_of(record: &Record) -> (String, String) {
    let generic = |g: &[String]| {
        if g.is_empty() {
            "no generics".to_owned()
        } else {
            format!("generics {}", g.join(", "))
        }
    };
    let no = record.no.0;
    let (name, krate) = (&record.name, record.krate);
    match &record.kind {
        RecordKind::Struct { size, sparse, transparent, generics, .. } => {
            let sparse = if *sparse { "sparse" } else { "not sparse" };
            let transparent = if *transparent { ", transparent" } else { "" };
            (
                format!("{no}  Struct {name}"),
                format!("size {size:?}, crate {krate}, {}, {sparse}{transparent}", generic(generics)),
            )
        }
        RecordKind::Enum { size, repr, generics, .. } => (
            format!("{no}  Enum {name}"),
            format!("size {size:?}, repr {repr:?}, crate {krate}, {}", generic(generics)),
        ),
        RecordKind::NameOnly { signature } => {
            (format!("{no}  {name}"), format!("crate {krate}, kept as name and signature {}", hex(signature)))
        }
        RecordKind::Other(_) => (format!("{no}  {name}"), "no definition".to_owned()),
    }
}

/// The rows of an entry with the field at `picked` picked, and which field each row is.
fn field_rows(kind: &RecordKind, picked: Option<FieldAt>) -> (Vec<Row>, Vec<Option<FieldAt>>) {
    let or_dash = |t: Option<String>| Cell::new(t.unwrap_or_else(|| DASH.to_owned()), Look::Dim);
    let field = |i: usize, f: &RecordField, at: FieldAt, depth: u16| Row {
        cells: vec![
            Cell::new(f.name.clone().unwrap_or_else(|| i.to_string()), Look::Name),
            kept_cell(&f.kept),
            Cell::new(&f.reads_as, Look::Dim),
            or_dash(f.default.clone()),
            or_dash(f.since.as_ref().map(ToString::to_string)),
            or_dash(f.slot.map(|s| s.to_string())),
        ],
        depth,
        role: RowRole::Pick { picked: picked == Some(at) },
    };
    let mut out = (Vec::new(), Vec::new());
    let mut push = |row: Row, at: Option<FieldAt>| {
        out.0.push(row);
        out.1.push(at);
    };
    match kind {
        RecordKind::Struct { fields, .. } => {
            for (i, f) in fields.iter().enumerate() {
                push(field(i, f, FieldAt::Struct(i), 0), Some(FieldAt::Struct(i)));
            }
        }
        RecordKind::Enum { variants, .. } => {
            for (variant, v) in variants.iter().enumerate() {
                let cells = [
                    Cell::new(&v.name, Look::Name),
                    Cell::new(format!("= {}", v.discriminant), Look::Dim),
                    Cell::default(),
                    Cell::default(),
                    or_dash(v.since.as_ref().map(ToString::to_string)),
                    Cell::default(),
                ];
                push(Row::plain(cells), None);
                for (i, f) in v.fields.iter().enumerate() {
                    let at = FieldAt::Variant { variant, field: i };
                    push(field(i, f, at, 1), Some(at));
                }
            }
        }
        RecordKind::NameOnly { .. } => {}
        RecordKind::Other(kept) => push(Row::plain([Cell::default(), kept_cell(kept)]), None),
    }
    out
}

/// A type as the record writes it, its numbers leading to their entries.
fn kept_cell(kept: &Kept) -> Cell {
    let cell = kept.parts.iter().fold(Cell::default(), |cell, part| match part {
        KeptPart::Text(text) => cell.and(text, Look::Name),
        KeptPart::Entry(no) => cell.and(no.0.to_string(), Look::Link(no.0)),
    });
    if kept.cut { cell.and("..", Look::Name) } else { cell }
}

/// An entry the shown one names.
fn name_row(n: &NamedEntry, around: &Around) -> Row {
    let krate = n.krate.map(|k| match around.crates.get(k as usize) {
        Some(c) => format!("{k} {}", c.krate.crate_id),
        None => k.to_string(),
    });
    let (kept, signature) = match (&n.name, &n.signature) {
        (None, _) => ("no such entry", String::new()),
        (_, Some(s)) => ("name and signature", short_hex(s)),
        (_, None) => ("definition", DASH.to_owned()),
    };
    Row::plain([
        Cell::new(n.no.0.to_string(), Look::Link(n.no.0)),
        Cell::new(n.name.as_deref().unwrap_or(DASH), Look::Name),
        Cell::new(krate.unwrap_or_else(|| DASH.to_owned()), Look::Name),
        Cell::new(kept, Look::Words),
        Cell::new(signature, Look::Dim),
    ])
}

fn crate_rows(around: &Around) -> Vec<Row> {
    let row = |(no, c): (usize, &eventfull_view::inspect::type_tree::KeptCrate)| {
        let v = &c.krate.version;
        let wire = c.wire.as_ref().map_or_else(String::new, |w| format!(", {w}"));
        let name = format!("{} {}.{}.{}{wire}", c.krate.crate_id, v.major.0, v.minor.0, v.patch.0);
        Row::plain([Cell::new(no.to_string(), Look::Dim), Cell::new(name, Look::Name)])
    };
    around.crates.iter().enumerate().map(row).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        // writing to a string does not fail
        let _ok = write!(out, "{b:02x}");
        out
    })
}

/// The ends of a signature: "04898ee6…1553".
fn short_hex(signature: &[u8]) -> String {
    let (head, tail) = SIGNATURE_ENDS;
    match (
        signature.get(..head),
        signature.len().checked_sub(tail).filter(|at| *at > head).and_then(|at| signature.get(at..)),
    ) {
        (Some(a), Some(b)) => format!("{}…{}", hex(a), hex(b)),
        _ => hex(signature),
    }
}

/// That the page leaves something of its entry out: rows, or the end of a long text.
fn cut_text() -> String {
    format!(
        "The entry is larger than this page, which shows at most its first {} rows and the start of long texts.",
        group_digits(RECORD_ROWS_MAX as u64)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry may be cut for one long text, with every row shown.
    #[test]
    fn an_entry_cut_short_names_both_limits() {
        let text = cut_text();
        assert!(text.contains("at most its first") && text.contains("long texts"), "{text:?}");
        assert!(text.contains(&group_digits(RECORD_ROWS_MAX as u64)));
    }
}
