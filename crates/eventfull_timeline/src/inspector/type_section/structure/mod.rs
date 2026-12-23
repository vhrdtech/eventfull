//! The Structure tab over a type's definition: its fields with their units and texts, one item byte by byte, and what
//! the track keeps around the type.

use std::collections::BTreeSet;

use egui::{Align2, Color32, FontFamily, FontId, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use eventfull_view::amount;
use eventfull_view::group_digits;
use eventfull_view::inspect::contents::{EventsFigure, Figure, ProgressShown, Step};
use eventfull_view::inspect::type_tree::{
    FoundIn, PartRole, Place, Shape, Size, TREE_DEPTH_MAX, TREE_NODES_MAX, TREE_TEXT_BYTES_MAX, TreeField, TreeVariant, TypeNode, TypeTree,
};
use eventfull_view::inspect::words::plain_words;
use ww_tape::{Ends, TrackDefOwned, TrackKindOwned};

use super::{DASH, source_text};
use crate::cut::{self, Cut};
use crate::inspector::contents::{self, Count, CountAsk, Ink, Missing, values_ui};
use crate::inspector::parts::{self, Cell, Look, Row, RowRole, Table, TableClick};
use crate::theme::{FAMILY_MONO, Theme};

/// The most points a byte of the strip is wide.
const BYTE_MAX_PX: f32 = 42.0;
/// The least points from one byte number of the strip to the next.
const NUMBER_GAP_PX: f32 = 18.0;
/// The least points between the end of a byte number and the next one.
const NUMBER_SPACE_PX: f32 = 4.0;
/// The room of the byte numbers.
const NUMBERS_PX: f32 = 16.0;
/// The height of the fields in the strip.
const FIELDS_PX: f32 = 26.0;
/// The least room a field's name is written in.
const NAME_MIN_PX: f32 = 12.0;
/// How much of the track's colour fills a field of the strip.
const FILL: f32 = 0.16;
/// A field's values in this track, across and down.
const VALUES_PX: egui::Vec2 = vec2(150.0, 24.0);
/// Bits in a byte.
const BYTE_BITS: u64 = 8;

/// Where a row stands in the tree: the place among its siblings, level by level.
type Path = Vec<u32>;

/// Which part of the type a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct At {
    path: Path,
    /// The path its values are counted by, the names of fields and variants joined by dots; None under a list, whose
    /// elements are not counted.
    counted: Option<String>,
}

/// The fields shown, and which part each row of them is.
#[derive(Debug)]
struct Fields {
    table: Table,
    at: Vec<At>,
}

/// The page over one type.
#[derive(Debug)]
pub(super) struct StructurePage {
    tree: TypeTree,
    /// The rows that show what is in them.
    open: BTreeSet<Path>,
    /// None once a row opened or closed.
    fields: Option<Fields>,
    around: Table,
    /// What the track keeps apart from an item's fields, in words.
    apart: &'static str,
    /// Whether any part says since which wire version it exists.
    has_since: bool,
}

impl StructurePage {
    /// The page of `tree`, found as `found` says, of the items of `def`.
    pub(super) fn new(tree: TypeTree, (found, host): (FoundIn, &str), def: &TrackDefOwned) -> Self {
        Self {
            has_since: says_since(&tree.root),
            apart: apart_text(def),
            around: Table::new([""; 3], None, around_rows(def, Some((found, host)), tree.filled)),
            tree,
            open: BTreeSet::new(),
            fields: None,
        }
    }

    /// Draws the page with the values `counted` of each field, and answers what was clicked of the count.
    pub(super) fn ui(&mut self, ui: &mut Ui, ink: Ink<'_>, mut counted: Result<&mut Count, Missing>) -> Option<CountAsk> {
        let theme = ink.theme;
        if let Ok(count) = &mut counted {
            contents::take(ui, theme, count);
        }
        let root = &self.tree.root;
        let owner = root.owner.as_ref().map_or_else(String::new, |o| match &o.wire {
            Some(wire) => format!("{}, wire {wire}", o.krate.crate_id),
            None => o.krate.crate_id.clone(),
        });
        parts::heading(ui, theme, &root.name, &owner);
        if !root.docs.is_empty() {
            ui.label(egui::RichText::new(paragraph(&root.docs)).font(theme.ui_font()).color(theme.colors.ink2));
            ui.add_space(theme.sizes.text_ui_px);
        }
        let Fields { table, at } = self.fields.get_or_insert_with(|| {
            let (rows, at) = rows_of(root, &self.open);
            let titles = ["field", "type", "unit", "what it is", "in this track"];
            Fields {
                table: Table::new(titles, Some(3), rows).with_drawn(VALUES_PX),
                at,
            }
        });
        if table.rows().is_empty() {
            parts::quiet(ui, theme, "The type has no fields: an item is only its time.");
        }
        let values = counted.as_ref().ok().and_then(|count| values_in(count));
        let click = table.show_with(ui, theme, "type-fields", |ui, i, cell| {
            let path = at.get(i).and_then(|at| at.counted.as_deref());
            if let Some(row) = values.zip(path).and_then(|(values, path)| values.field(path)) {
                values_ui(ui, ink, cell, row);
            }
        });
        if let Some(TableClick::Row(i)) = click
            && let Some(At { path, .. }) = at.get(i)
        {
            if !self.open.remove(path) {
                self.open.insert(path.clone());
            }
            self.fields = None;
            ui.ctx().request_repaint();
        }
        let asked = count_ui(ui, theme, &counted);
        parts::heading(ui, theme, "One item in the file", &item_text(self.tree.item, self.apart));
        strip_ui(ui, theme, (&self.tree, ink.colour));
        parts::heading(ui, theme, "Around the type", "");
        self.around.show(ui, theme, "type-around");
        if self.tree.cut {
            parts::quiet(ui, theme, &cut_text());
        } else if !self.has_since {
            parts::quiet(ui, theme, "No field says since which version it exists: all came with the type.");
        }
        asked
    }
}

/// That the page leaves parts of its type out, by which limits: any one of them may have cut it.
fn cut_text() -> String {
    format!(
        "The type is larger than this page, which shows at most {} parts, {TREE_DEPTH_MAX} deep, with {} bytes of text.",
        group_digits(TREE_NODES_MAX.into()),
        group_digits(TREE_TEXT_BYTES_MAX as u64)
    )
}

/// The fields' values as far as `count` has them.
fn values_in(count: &Count) -> Option<&EventsFigure> {
    match &count.figures().figure {
        Some(Figure::Events(values)) => Some(values),
        _ => None,
    }
}

/// How far the count of the values is, and what they lack. Answers what was clicked.
fn count_ui(ui: &mut Ui, theme: &Theme, counted: &Result<&mut Count, Missing>) -> Option<CountAsk> {
    let count = match counted {
        Ok(count) => count,
        // the column fills once it is read
        Err(Missing::Waiting(_)) => return None,
        Err(missing) => {
            missing.show(ui, theme);
            return None;
        }
    };
    let asked = contents::progress(ui, theme, count);
    let figures = count.figures();
    let empty = if figures.figure.is_none() {
        nothing(&figures.progress)
    } else {
        None
    };
    let says: Vec<&str> = figures.quiet.iter().map(String::as_str).chain(empty).collect();
    if !says.is_empty() {
        parts::quiet(ui, theme, &says.join(" "));
    }
    asked
}

/// What is said of the values of a count that found none.
fn nothing(progress: &ProgressShown) -> Option<&'static str> {
    if !progress.text.is_empty() {
        // it holds items: what became of them is said beside this
        return None;
    }
    match progress.step {
        Step::Done => Some("The track is empty: no field has a value in it."),
        Step::Following => Some("Nothing is written yet; the values come with the first items."),
        Step::Counting | Step::Cancelled | Step::Failed(_) => None,
    }
}

/// What a track of `def` keeps apart from its items' fields.
fn apart_text(def: &TrackDefOwned) -> &'static str {
    match &def.kind {
        TrackKindOwned::Events(e) => match e.ends {
            Ends::Instants => "; its time is kept apart, as a column",
            Ends::Spans => "; start and end are kept apart, as columns",
            Ends::Unknown(_) => "",
        },
        _ => "",
    }
}

/// What a track keeps around the type of its items: how it keeps the items, and where the definition was
/// `found`, with the name of the program, and whether parts of it were `filled` in by the program.
pub(super) fn around_rows(def: &TrackDefOwned, found: Option<(FoundIn, &str)>, filled: bool) -> Vec<Row> {
    let row = |name: &str, text: &str, size: String| {
        Row::plain([
            Cell::new(name, Look::Words),
            Cell::new(text, Look::Words),
            Cell::new(size, Look::Name),
        ])
    };
    let mut rows = Vec::new();
    if let TrackKindOwned::Events(e) = &def.kind {
        let kind = match e.ends {
            Ends::Instants => "instants: each item has one time",
            Ends::Spans => "spans: each item has a start and an end",
            Ends::Unknown(_) => "events of a kind this build does not know",
        };
        rows.push(row("Kind", kind, String::new()));
        rows.push(row("Flags", if e.flags { "kept with each item" } else { "none in this track" }, String::new()));
    }
    if let Some((found, host)) = found {
        let size = match found {
            FoundIn::Project(size) => amount::Size(size.get()).to(3).to_string(),
            FoundIn::Known(_) => String::new(),
        };
        rows.push(row("Definition", &source_text(found, host), size));
        if filled && matches!(found, FoundIn::Project(_)) {
            let text = format!("Some types inside it are only named in this file. Their definitions are known to {host}.");
            rows.push(row("Parts", &text, String::new()));
        }
    }
    rows
}

/// The size of an item in words, and what is kept `apart` from it.
fn item_text(size: Size, apart: &str) -> String {
    match (size, size.bytes()) {
        (_, Some(bytes)) if bytes.get() == 1 => format!("1 byte before compression{apart}"),
        (_, Some(bytes)) => format!("{} bytes before compression{apart}", group_digits(bytes.get())),
        (Size::Varies, _) => format!("its length depends on its values{apart}"),
        (Size::Fixed(_) | Size::Unknown, _) => format!("its length is not known{apart}"),
    }
}

/// Docs as one paragraph of plain words; an empty line begins another.
fn paragraph(docs: &[String]) -> String {
    let mut out = String::new();
    for line in docs.iter().map(|l| l.trim()) {
        if line.is_empty() {
            out.push('\n');
        } else if !(out.is_empty() || out.ends_with('\n')) {
            out.push(' ');
        }
        out.push_str(line);
    }
    plain_words(out.trim())
}

/// Something a type is made of, as a row.
#[derive(Clone, Copy)]
enum Part<'t> {
    Field(&'t TreeField),
    Variant(&'t TreeVariant),
    Held(PartRole, &'t TypeNode),
}

/// What `node` is made of.
fn parts_of(node: &TypeNode) -> Vec<Part<'_>> {
    match &node.shape {
        Shape::Struct { fields } => fields.iter().map(Part::Field).collect(),
        Shape::Enum { variants } => variants.iter().map(Part::Variant).collect(),
        Shape::Holds(parts) => parts.iter().map(|(role, ty)| Part::Held(*role, ty)).collect(),
        Shape::Plain | Shape::Quantity { .. } | Shape::Recursive | Shape::NameOnly | Shape::Cut => Vec::new(),
    }
}

impl<'t> Part<'t> {
    fn ty(self) -> Option<&'t TypeNode> {
        match self {
            Self::Field(f) => Some(&f.ty),
            Self::Held(_, ty) => Some(ty),
            Self::Variant(_) => None,
        }
    }

    /// What it is made of in turn. An option of a plain number is made of nothing: its name says it all.
    fn parts(self) -> Vec<Self> {
        match self {
            Self::Variant(v) => v.fields.iter().map(Part::Field).collect(),
            Self::Field(TreeField { ty, .. }) | Self::Held(_, ty) => match &ty.shape {
                Shape::Holds(held) if !held.iter().any(|(_, ty)| says_more(ty)) => Vec::new(),
                _ => parts_of(ty),
            },
        }
    }

    /// The path its values are counted by, in the part whose values are counted by `outer`; `in_variant`: that part is a
    /// variant. The one unnamed field of a variant and the value of an option go by the path of what they are in.
    fn counted(self, outer: Option<&str>, in_variant: bool) -> Option<String> {
        let outer = outer?;
        let name = match self {
            Self::Field(f) if in_variant && f.name == "0" => return Some(outer.to_owned()),
            Self::Held(PartRole::Some, _) => return Some(outer.to_owned()),
            Self::Held(..) => return None,
            Self::Field(f) => &f.name,
            Self::Variant(v) => &v.name,
        };
        Some(if outer.is_empty() {
            name.clone()
        } else {
            format!("{outer}.{name}")
        })
    }

    fn since(self) -> Option<String> {
        match self {
            Self::Field(f) => f.since.as_ref(),
            Self::Variant(v) => v.since.as_ref(),
            Self::Held(..) => None,
        }
        .map(ToString::to_string)
    }

    fn name(self) -> String {
        match self {
            Self::Field(f) => f.name.clone(),
            Self::Variant(v) => v.name.clone(),
            Self::Held(role, _) => match role {
                PartRole::Some => "its value".to_owned(),
                PartRole::Ok => "where it went well".to_owned(),
                PartRole::Err => "where it failed".to_owned(),
                PartRole::Element => "each element".to_owned(),
                PartRole::Boxed => "what it holds".to_owned(),
                PartRole::Part(n) => format!("part {n}"),
            },
        }
    }

    /// Its texts: its own docs, else those of its type, then what the definition adds.
    fn about(self) -> Cell {
        let (own, ty) = match self {
            Self::Field(f) => (&f.docs, Some(&f.ty)),
            Self::Variant(v) => (&v.docs, None),
            Self::Held(_, ty) => (&ty.docs, Some(ty)),
        };
        let docs = if own.is_empty() { ty.map_or(own, |ty| &ty.docs) } else { own };
        let mut added = Vec::new();
        added.extend(self.since().map(|v| format!("Since wire {v}.")));
        if let Self::Field(f) = self {
            added.extend(f.default.as_ref().map(|d| format!("{d} where an item lacks it.")));
            if !f.held {
                added.push("The items of this file may lack it.".to_owned());
            }
        }
        added.extend(ty.and_then(why_closed).map(ToOwned::to_owned));
        let docs = paragraph(docs);
        let added = added.join(" ");
        let joint = if docs.is_empty() || added.is_empty() { "" } else { " " };
        Cell::new(docs, Look::Words).and(format!("{joint}{added}"), Look::Quiet)
    }
}

/// Whether a row of `ty` would say more than its name does.
fn says_more(ty: &TypeNode) -> bool {
    match &ty.shape {
        Shape::Struct { .. } | Shape::Enum { .. } => true,
        Shape::Holds(parts) => parts.iter().any(|(_, ty)| says_more(ty)),
        Shape::Plain | Shape::Quantity { .. } | Shape::Recursive | Shape::NameOnly | Shape::Cut => false,
    }
}

/// Why a row of `ty` opens to nothing where its name does not say it all: the type itself, or one it holds, has no parts
/// here.
fn why_closed(ty: &TypeNode) -> Option<&'static str> {
    match &ty.shape {
        Shape::Recursive => Some("The type it lies in: its parts are shown there."),
        Shape::NameOnly => Some("The file keeps its name alone, not its parts."),
        Shape::Cut => Some("Its parts are left out here."),
        Shape::Holds(parts) if !says_more(ty) => parts.iter().find_map(|(_, ty)| why_closed(ty)),
        Shape::Holds(_) | Shape::Struct { .. } | Shape::Enum { .. } | Shape::Plain | Shape::Quantity { .. } => None,
    }
}

/// The unit of a type: its own, or that of the one type it holds.
fn unit_of(ty: &TypeNode) -> Option<&str> {
    match &ty.shape {
        Shape::Quantity { unit, .. } => unit.as_deref(),
        Shape::Holds(parts) => match parts.as_slice() {
            [(_, ty)] => unit_of(ty),
            _ => None,
        },
        _ => None,
    }
}

/// The type as a row names it: a number with a unit by the number it is stored as, the unit having its own column.
fn type_text(ty: &TypeNode) -> &str {
    match &ty.shape {
        Shape::Quantity { stored, .. } => stored,
        _ => &ty.name,
    }
}

/// The rows of `root` with those of `open` opened, and which part each is. A type without parts is one row.
fn rows_of(root: &TypeNode, open: &BTreeSet<Path>) -> (Vec<Row>, Vec<At>) {
    let mut rows = Vec::new();
    let mut ats = Vec::new();
    let whole_at = At { path: Path::new(), counted: Some(String::new()) };
    // the deepest first: the parts yet to write, the next one last
    let mut left: Vec<(At, Part<'_>)> = under(&whole_at, false, parts_of(root));
    while let Some((at, part)) = left.pop() {
        let inside = part.parts();
        let is_open = open.contains(&at.path);
        let (ty, unit) = match part {
            Part::Variant(v) => (format!("= {}", v.discriminant), DASH.to_owned()),
            Part::Field(TreeField { ty, .. }) | Part::Held(_, ty) => (type_text(ty).to_owned(), unit_of(ty).unwrap_or(DASH).to_owned()),
        };
        rows.push(Row {
            cells: vec![
                Cell::new(part.name(), Look::Name),
                Cell::new(ty, Look::Dim),
                Cell::new(unit, Look::Dim),
                part.about(),
            ],
            depth: u16::try_from(at.path.len().saturating_sub(1)).unwrap_or(u16::MAX),
            role: if inside.is_empty() {
                RowRole::Plain
            } else {
                RowRole::Fold { open: is_open }
            },
        });
        if is_open {
            left.extend(under(&at, matches!(part, Part::Variant(_)), inside));
        }
        ats.push(at);
    }
    if rows.is_empty() && !matches!(root.shape, Shape::Struct { .. } | Shape::Enum { .. }) {
        let whole = Part::Held(PartRole::Some, root);
        rows.push(Row::plain([
            Cell::new(whole.name(), Look::Name),
            Cell::new(type_text(root), Look::Dim),
            Cell::new(unit_of(root).unwrap_or(DASH), Look::Dim),
            whole.about(),
        ]));
        ats.push(whole_at);
    }
    (rows, ats)
}

/// `parts` with where they are in the part at `outer`, a variant or not, the first one last.
fn under<'t>(outer: &At, in_variant: bool, parts: Vec<Part<'t>>) -> Vec<(At, Part<'t>)> {
    let at = |i: u32, part: Part<'_>| At {
        path: outer.path.iter().copied().chain([i]).collect(),
        counted: part.counted(outer.counted.as_deref(), in_variant),
    };
    let mut under: Vec<_> = (0..).zip(parts).map(|(i, part)| (at(i, part), part)).collect();
    under.reverse();
    under
}

/// Whether a part of `node` says since which wire version it exists.
fn says_since(node: &TypeNode) -> bool {
    let mut left = parts_of(node);
    while let Some(part) = left.pop() {
        if part.since().is_some() {
            return true;
        }
        left.extend(match part {
            Part::Variant(_) => part.parts(),
            _ => part.ty().map(parts_of).unwrap_or_default(),
        });
    }
    false
}

/// Draws the bytes of one item with the fields that lie at the same place in each; nothing where none does.
fn strip_ui(ui: &mut Ui, theme: &Theme, (tree, ink): (&TypeTree, Color32)) {
    let Shape::Struct { fields } = &tree.root.shape else { return };
    let placed: Vec<(&TreeField, Place)> = fields.iter().filter_map(|f| Some((f, f.place?))).filter(|(_, p)| p.len.get() > 0).collect();
    let Some(end) = placed.iter().map(|(_, p)| p.start.get() + p.len.get()).max() else {
        return;
    };
    let bytes = tree.item.bytes().map_or(end.div_ceil(BYTE_BITS), |b| b.get()).max(1);
    #[expect(clippy::cast_precision_loss, reason = "a place on the screen")]
    let points = |bits: u64, px: f32| bits as f32 / BYTE_BITS as f32 * px;
    let byte_px = (ui.available_width() / points(bytes * BYTE_BITS, 1.0)).min(BYTE_MAX_PX);
    let size = vec2(points(bytes * BYTE_BITS, byte_px), NUMBERS_PX + FIELDS_PX);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    let c = &theme.colors;
    let label = theme.label_font();
    // the last number is the widest
    let widest = ui.painter().layout_no_wrap(group_digits(bytes - 1), label.clone(), c.ink4).size().x;
    let step = number_step(byte_px, widest);
    let mut n = 0;
    while n < bytes {
        let middle = r.min.x + points(n * BYTE_BITS, byte_px) + byte_px / 2.0;
        ui.painter().text(pos2(middle, r.min.y), Align2::CENTER_TOP, group_digits(n), label.clone(), c.ink4);
        n += step;
    }
    let font = FontId::new(theme.sizes.text_label_px, FontFamily::Name(FAMILY_MONO.into()));
    let mut cuts = Vec::new();
    for (field, place) in placed {
        let from = r.min.x + points(place.start.get(), byte_px);
        let cell = Rect::from_min_max(pos2(from, r.min.y + NUMBERS_PX), pos2(from + points(place.len.get(), byte_px), r.max.y))
            .shrink2(vec2(theme.sizes.hairline_px / 2.0, theme.sizes.hairline_px / 2.0));
        ui.painter().rect_filled(cell, 0.0, ink.gamma_multiply(FILL));
        ui.painter().rect_stroke(cell, 0.0, Stroke::new(theme.sizes.hairline_px, ink), StrokeKind::Inside);
        let room = cell.width() - 2.0 * theme.sizes.hairline_px;
        let shown = if room < NAME_MIN_PX {
            String::new()
        } else {
            cut::fit(ui.painter(), &field.name, &font, room).0
        };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, &shown, font.clone(), c.ink);
        cuts.push(Cut {
            rect: cell,
            shown,
            full: format!("{}: {}", field.name, place_text(place)),
        });
    }
    cut::show(ui, &cuts);
}

/// How many bytes from one number over the strip to the next, a power of two: none touches its neighbour where a byte is
/// `byte_px` wide and the widest number `widest`.
fn number_step(byte_px: f32, widest: f32) -> u64 {
    let apart = NUMBER_GAP_PX.max(widest + NUMBER_SPACE_PX);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number of bytes from 1 to one a power of two still fits after"
    )]
    let bytes = (apart / byte_px).ceil().clamp(1.0, 1e15) as u64;
    bytes.next_power_of_two()
}

/// Where a field lies, in words: "bytes 4 to 7", "bit 3 of byte 20".
fn place_text(place: Place) -> String {
    let (start, len) = (place.start.get(), place.len.get());
    let (first, last) = (start / BYTE_BITS, (start + len).saturating_sub(1) / BYTE_BITS);
    let n = group_digits;
    if start.is_multiple_of(BYTE_BITS) && len.is_multiple_of(BYTE_BITS) {
        return if first == last {
            format!("byte {}", n(first))
        } else {
            format!("bytes {} to {}", n(first), n(last))
        };
    }
    let bit = |at: u64| format!("bit {} of byte {}", at % BYTE_BITS, n(at / BYTE_BITS));
    if len <= 1 {
        bit(start)
    } else {
        format!("{} to {}", bit(start), bit(start + len - 1))
    }
}

#[cfg(test)]
mod tests;
