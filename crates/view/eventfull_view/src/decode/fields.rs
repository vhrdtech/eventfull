//! The fields fallback (W1): a payload decoded from its type's API bundle by `ww_self` into a value tree, shown by
//! field name.
//!
//! A field of a quantity type (`exact_units::Fixed`, `ww_si::Quantity`, a `Point`) is written with its unit in the
//! lane's digits and an SI prefix where its unit and kind take one (TL-160): "12.5 mg", "0.81 g" for standard gravity.
//! No digit is finer than the field's resolution ([super::resolution], TL-173).

use std::fmt::{self, Display as _, Write as _};
use std::sync::Arc;

use eventfull_field::{StoredAt, StreamItem};
use exact_units::format::{Decimals, Field, Held, Value as Exact};
use exact_units::{DimOwned, Prefix};
use ww_self::{ApiBundleOwned, FieldsOwned, FieldsValueOwned, NumericBaseType, TypeOwned, ValueOwned, enum_set};

use super::ItemType;
use super::cells::Cells;
use super::fallback::{Hex, LABEL_CHARS_MAX};
use super::graph::GraphFields;
use super::lacking::leave_out_lacking;
use super::number::NumberField;
use super::packet::Packet;
use super::resolution::{Peers, Resolution, Written};
use super::tooltip::Tooltip;
use crate::series::{DisplayUnit, LaneUnit, UnitTree};
use crate::texts::Texts;
use crate::time_text::long_time;

/// Lines of fields in a tooltip; more are counted in a last line.
pub(super) const TOOLTIP_FIELDS_MAX: usize = 32;
/// Characters of one field's value in a tooltip.
const VALUE_CHARS_MAX: usize = 120;
/// Elements of a sequence shown before `..`.
const ELEMENTS_MAX: usize = 8;
/// Levels of nesting a tooltip names fields through; deeper values are shown in one line.
const DEPTH_MAX: usize = 6;

/// A type of an API bundle, its payloads decoded by field name.
#[derive(Clone)]
pub(super) struct Fields {
    bundle: Arc<ApiBundleOwned>,
    ty: TypeOwned,
    /// The type's path, or the name of the stream or property of a type without one.
    path: String,
    /// The revision the items are of, where `bundle` is not the one they name.
    stored_at: Option<StoredAt>,
}

impl Fields {
    pub(super) fn new(bundle: Arc<ApiBundleOwned>, ty: TypeOwned, path: &str, stored_at: Option<StoredAt>) -> Self {
        Self { bundle, ty, path: path.to_owned(), stored_at }
    }

    /// The items of the stream or property `item`, called by their type's name where it has one, else by its own.
    pub(super) fn of_stream(bundle: Arc<ApiBundleOwned>, item: StreamItem<'_>, stored_at: Option<StoredAt>) -> Self {
        let mut fields = Self::new(bundle, item.ty.clone(), item.name, stored_at);
        if let Some(ty) = fields.item_type() {
            ty.path().clone_into(&mut fields.path);
        }
        fields
    }

    /// The item type decoded, a struct or an enum the bundle defines; None for any other.
    pub(super) fn item_type(&self) -> Option<ItemType> {
        let (krate, path) = match self.ty.get_in_line(&self.bundle).ok()? {
            TypeOwned::Struct(s) => (s.crate_idx, s.qualified_name()),
            TypeOwned::Enum(e) => (e.crate_idx, e.qualified_name()),
            _ => return None,
        };
        Some(ItemType::new(&self.bundle.crate_version(krate.0).ok()?.crate_id, &path))
    }

    /// The type's name: the last segment of its path.
    fn name(&self) -> &str {
        self.path.rsplit("::").next().unwrap_or(&self.path)
    }

    /// The value of `payload`, without the fields an item of an older revision may lack.
    fn decode(&self, payload: &[u8]) -> Option<ValueOwned> {
        match ValueOwned::des_shrink_wrap_dyn(payload, &self.ty, &self.bundle) {
            Ok(ValueOwned::Opaque(_)) | Err(_) => None,
            Ok(mut v) => {
                if let Some(stored_at) = self.stored_at {
                    leave_out_lacking(&mut v, &self.ty, &self.bundle, stored_at);
                }
                Some(v)
            }
        }
    }

    /// Lists the labels of `payload`: the name with every field, with the first field, the name alone; floats to `digits`
    /// significant digits. An item that is a quantity itself has one label, the quantity. False when it does not decode.
    pub(super) fn labels(&self, payload: &[u8], digits: u8, out: &mut Texts) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        if let Some(q) = quantity(&v, Some(&self.ty), &self.bundle) {
            out.list_fmt(format_args!("{}", q.shown(digits, &Peers::default())));
            return true;
        }
        let (head, fields) = match &v {
            ValueOwned::Struct { fields } => (self.name(), Some(fields)),
            ValueOwned::Enum { variant, fields } => (variant.as_str(), Some(fields)),
            _ => (self.name(), None),
        };
        let count = match fields {
            Some(FieldsValueOwned::Named(f)) => f.len(),
            Some(FieldsValueOwned::Unnamed(f)) => f.len(),
            Some(FieldsValueOwned::Unit) => 0,
            None => 1,
        };
        let cx = Cx::new(&self.bundle, digits);
        let ty = Some(&self.ty);
        if count > 0 {
            out.list_fmt(format_args!(
                "{}",
                Capped(LABEL_CHARS_MAX, Labelled { head, value: (&v, ty), first_only: false, cx })
            ));
        }
        if count > 1 {
            out.list_fmt(format_args!(
                "{}",
                Capped(LABEL_CHARS_MAX, Labelled { head, value: (&v, ty), first_only: true, cx })
            ));
        }
        out.list_str(head);
        true
    }

    /// Adds to `out` every field of `payload` that reads as a number or a quantity, nested fields by their dotted
    /// path, the item itself by an empty one where it is a number.
    pub(super) fn numbers(&self, payload: &[u8], out: &mut Vec<NumberField>) {
        if let Some(v) = self.decode(payload) {
            numbers_in((&v, Some(&self.ty)), Cx::new(&self.bundle, 0), (&mut String::new(), 0), out);
        }
    }

    /// The number at `path` of `payload`: a field's names joined by dots, empty for the item itself, an element of an
    /// array or a tuple by its index. None where an `Option` on the way holds nothing.
    pub(super) fn number(&self, payload: &[u8], path: &str) -> Option<f64> {
        self.found(payload, path).map(|(x, _)| x)
    }

    /// The number at `path` of `payload` as [Self::number], and what it is: its unit where it has one. Reading a unit takes
    /// a while, so a lane asks for it once and for each further value by [Self::number].
    pub(super) fn number_with_unit(&self, payload: &[u8], path: &str) -> Option<(f64, NumberField)> {
        let (x, unit) = self.found(payload, path)?;
        Some((x, field_of(path, unit)))
    }

    /// The number at `path` of `payload`, with the symbol and the kind of its unit.
    fn found(&self, payload: &[u8], path: &str) -> Option<(f64, Option<Unit>)> {
        let root = self.decode(payload)?;
        let cx = Cx::new(&self.bundle, 0);
        let mut at = cx.filled((&root, Some(&self.ty)))?;
        for name in path.split('.').filter(|n| !n.is_empty()).take(DEPTH_MAX) {
            at = cx.filled(cx.part(at, name)?)?;
        }
        number_of(at.0, at.1, &self.bundle)
    }

    /// The numbers of the type that draw as graphs (TRK-9).
    pub(super) fn graphs(&self) -> GraphFields {
        GraphFields::of(&self.ty, &self.bundle)
    }

    /// Fills `out` with `payload` as a packet: the type's or variant's name, each top-level field by name with its
    /// value on one line, floats to `digits` significant digits, the payload's length. False when it does not decode.
    pub(super) fn packet(&self, payload: &[u8], digits: u8, out: &mut Packet) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        let is_quantity = quantity(&v, Some(&self.ty), &self.bundle).is_some();
        let (head, fields) = match &v {
            _ if is_quantity => (self.name(), None),
            ValueOwned::Struct { fields } => (self.name(), Some(fields)),
            ValueOwned::Enum { variant, fields } => (variant.as_str(), Some(fields)),
            _ => (self.name(), None),
        };
        out.set_name(format_args!("{head}"));
        out.set_len(u32::try_from(payload.len()).unwrap_or(u32::MAX));
        let cx = Cx::new(&self.bundle, digits);
        let defs = cx.fields_of(Some(&self.ty), variant_of(&v));
        let peers = fields.map_or_else(Peers::default, |f| field_peers(f, defs, &self.bundle));
        // a quantity's number in its prefix, the prefix and unit in the unit's column
        let field = |out: &mut Packet, name: &str, x: &ValueOwned, ty: Option<&TypeOwned>| match quantity(x, ty, &self.bundle) {
            Some(q) if long_time(q.x, &q.symbol).is_some() => {
                out.field(name, format_args!("{}", q.shown(digits, &peers)), "");
            }
            Some(q) => {
                let w = q.digits(digits, &peers);
                let number = w.digits.number_shown(q.x, q.unit());
                out.field(name, format_args!("{}{number}", w.mark()), &w.digits.unit_alone(q.unit()).to_string());
            }
            None => {
                out.field(name, format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(x, ty, cx.among(&peers)))), "");
            }
        };
        match fields {
            Some(FieldsValueOwned::Named(f)) => {
                for (name, x) in f {
                    field(out, name, x, named(defs, name));
                }
            }
            Some(FieldsValueOwned::Unnamed(f)) => {
                for (k, x) in f.iter().enumerate() {
                    field(out, &k.to_string(), x, unnamed(defs, k));
                }
            }
            Some(FieldsValueOwned::Unit) => {}
            None => field(out, "value", &v, Some(&self.ty)),
        }
        true
    }

    /// Fills `out` with the top-level fields of `payload` as table cells (AX-1): a quantity's number in its unit, an
    /// integer exact, a float, a flag, else the value on one line as text, floats in it to `digits` significant digits;
    /// an enum's variant first as the text cell `variant`. An item that is a quantity itself is the cell `value`. An
    /// absent option leaves its cell out. False when it does not decode.
    pub(super) fn cells(&self, payload: &[u8], digits: u8, out: &mut Cells) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        let cx = Cx::new(&self.bundle, digits);
        if let Some(q) = quantity(&v, Some(&self.ty), cx.bundle) {
            out.number("value", q.x, &q.symbol);
            return true;
        }
        let fields = match &v {
            ValueOwned::Struct { fields } => Some(fields),
            ValueOwned::Enum { variant, fields } => {
                out.text("variant", format_args!("{variant}"));
                Some(fields)
            }
            _ => None,
        };
        let defs = cx.fields_of(Some(&self.ty), variant_of(&v));
        match fields {
            Some(FieldsValueOwned::Named(f)) => {
                for (name, x) in f {
                    cell(out, name, x, named(defs, name), cx);
                }
            }
            Some(FieldsValueOwned::Unnamed(f)) => {
                for (k, x) in f.iter().enumerate() {
                    cell(out, &k.to_string(), x, unnamed(defs, k), cx);
                }
            }
            Some(FieldsValueOwned::Unit) => {}
            None => cell(out, "value", &v, Some(&self.ty), cx),
        }
        true
    }

    /// Adds the tooltip of `payload`: its type as the title, then each field by its dotted name, floats to `digits`
    /// significant digits; at most `most` fields, the others counted. False when it does not decode.
    pub(super) fn tooltip(&self, payload: &[u8], (digits, most): (u8, usize), out: &mut Tooltip) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        out.title(format_args!("{}", self.path), crate::card::Mark::None);
        walk((&v, Some(&self.ty)), Cx::new(&self.bundle, digits), most, out);
        true
    }
}

/// Adds the fields of `v` of type `ty` to `out`, at most `most`, the others counted.
fn walk((v, ty): (&ValueOwned, Option<&TypeOwned>), cx: Cx<'_>, most: usize, out: &mut Tooltip) {
    let mut walk = Walk { out, name: String::new(), lines: 0, most, skipped: 0, cx };
    walk.value(v, ty, 0, Peers::NONE);
    if walk.skipped > 0 {
        let n = walk.skipped;
        walk.out.line("..", format_args!("{n} more fields"));
    }
}

/// A value's fields as tooltip lines by dotted name.
struct Walk<'o, 'b> {
    out: &'o mut Tooltip,
    name: String,
    lines: usize,
    most: usize,
    skipped: usize,
    cx: Cx<'b>,
}

impl Walk<'_, '_> {
    fn value(&mut self, v: &ValueOwned, ty: Option<&TypeOwned>, depth: usize, peers: &Peers) {
        if let Some(q) = quantity(v, ty, self.cx.bundle) {
            return self.leaf(format_args!("{}", q.shown(self.cx.digits, peers)));
        }
        let ty = self.cx.inline(ty);
        match v {
            ValueOwned::Struct { fields } if depth < DEPTH_MAX => self.fields(fields, self.cx.fields_of(ty, None), depth),
            ValueOwned::Enum { variant, fields } if depth < DEPTH_MAX => {
                self.leaf(format_args!("{variant}"));
                self.fields(fields, self.cx.fields_of(ty, Some(variant)), depth);
            }
            ValueOwned::Option(Some(inner)) if depth < DEPTH_MAX => {
                let some = match ty {
                    Some(TypeOwned::Option { some_ty }) => Some(&**some_ty),
                    _ => None,
                };
                self.value(inner, some, depth, peers);
            }
            _ => self.leaf(format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(v, ty, self.cx.among(peers))))),
        }
    }

    fn fields(&mut self, fields: &FieldsValueOwned, defs: Option<&FieldsOwned>, depth: usize) {
        let base = self.name.len();
        let peers = field_peers(fields, defs, self.cx.bundle);
        match fields {
            FieldsValueOwned::Named(f) => {
                for (name, v) in f {
                    self.enter(base, format_args!("{name}"));
                    self.value(v, named(defs, name), depth + 1, &peers);
                }
            }
            FieldsValueOwned::Unnamed(f) => {
                for (k, v) in f.iter().enumerate() {
                    self.enter(base, format_args!("{k}"));
                    self.value(v, unnamed(defs, k), depth + 1, &peers);
                }
            }
            FieldsValueOwned::Unit => {}
        }
        self.name.truncate(base);
    }

    fn enter(&mut self, base: usize, part: fmt::Arguments<'_>) {
        self.name.truncate(base);
        if base > 0 {
            self.name.push('.');
        }
        // a String takes every write
        let _infallible = self.name.write_fmt(part);
    }

    fn leaf(&mut self, value: fmt::Arguments<'_>) {
        if self.lines >= self.most {
            self.skipped += 1;
            return;
        }
        self.lines += 1;
        let name = if self.name.is_empty() { "value" } else { self.name.as_str() };
        self.out.line(name, value);
    }
}

/// Adds field `name`, value `x` of type `ty`, to `out` as a cell: see [Fields::cells].
fn cell(out: &mut Cells, name: &str, x: &ValueOwned, ty: Option<&TypeOwned>, cx: Cx<'_>) {
    if let Some(q) = quantity(x, ty, cx.bundle) {
        return out.number(name, q.x, &q.symbol);
    }
    match x {
        ValueOwned::Bool(b) => out.flag(name, *b),
        ValueOwned::Numeric(n) => match n.to_i128().map(i64::try_from) {
            Some(Ok(i)) => out.int(name, i),
            // past i64: a number to sort and show by, its digits in full beside it
            Some(Err(_)) => {
                out.number(name, n.to_f64(), "");
                if let Some(i) = n.to_i128() {
                    out.in_full(format_args!("{i}"));
                }
            }
            None => out.number(name, n.to_f64(), ""),
        },
        ValueOwned::Option(None) => {}
        ValueOwned::Option(Some(inner)) => {
            let some = match cx.inline(ty) {
                Some(TypeOwned::Option { some_ty }) => Some(&**some_ty),
                _ => None,
            };
            cell(out, name, inner, some, cx);
        }
        _ => {
            out.text(name, format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(x, ty, cx))));
            out.in_full(format_args!("{}", Compact(x, ty, cx.in_full())));
        }
    }
}

/// What the walks of a value share: the bundle its type is of, the significant digits of a float or quantity, and
/// the neighbours of the value being written.
#[derive(Clone, Copy)]
struct Cx<'b> {
    bundle: &'b ApiBundleOwned,
    digits: u8,
    peers: &'b Peers,
    /// Writing a value in full: every element of a sequence, every byte.
    whole: bool,
}

impl<'b> Cx<'b> {
    fn new(bundle: &'b ApiBundleOwned, digits: u8) -> Self {
        Self { bundle, digits, peers: Peers::NONE, whole: false }
    }

    /// The same, writing values in full.
    fn in_full(self) -> Self {
        Self { whole: true, ..self }
    }

    fn elements_max(self) -> usize {
        if self.whole { usize::MAX } else { ELEMENTS_MAX }
    }

    /// The same, writing a value among `peers`.
    fn among<'p>(self, peers: &'p Peers) -> Cx<'p>
    where
        'b: 'p,
    {
        Cx {
            bundle: self.bundle,
            digits: self.digits,
            peers,
            whole: self.whole,
        }
    }

    /// The type `ty` stands for, out of line, through boxes and length caps; None where it does not resolve.
    fn inline<'t>(self, ty: Option<&'t TypeOwned>) -> Option<&'t TypeOwned>
    where
        'b: 't,
    {
        let mut ty = ty?.get_in_line(self.bundle).ok()?;
        for _ in 0..DEPTH_MAX {
            match ty {
                TypeOwned::Box(inner) | TypeOwned::MaxLen { ty: inner, .. } => ty = inner.get_in_line(self.bundle).ok()?,
                _ => return Some(ty),
            }
        }
        None
    }

    /// The field definitions of a struct `ty`, or of its `variant` where it is an enum.
    fn fields_of<'t>(self, ty: Option<&'t TypeOwned>, variant: Option<&str>) -> Option<&'t FieldsOwned>
    where
        'b: 't,
    {
        match (self.inline(ty)?, variant) {
            (TypeOwned::Struct(s), None) => Some(&s.fields),
            (TypeOwned::Enum(e), Some(name)) => e.variants.iter().find(|d| d.ident == name).map(|d| &d.fields),
            _ => None,
        }
    }

    /// `v` of type `ty`, or what the options around it hold; None where one is empty.
    fn filled<'t>(self, (mut v, mut ty): Typed<'t>) -> Option<Typed<'t>>
    where
        'b: 't,
    {
        for _ in 0..DEPTH_MAX {
            let ValueOwned::Option(held) = v else { return Some((v, ty)) };
            v = held.as_deref()?;
            ty = match self.inline(ty) {
                Some(TypeOwned::Option { some_ty }) => Some(some_ty),
                _ => None,
            };
        }
        None
    }

    /// The part `name` of `v` of type `ty`: a named field, or by its index an unnamed field or an element.
    fn part<'t>(self, (v, ty): Typed<'t>, name: &str) -> Option<Typed<'t>>
    where
        'b: 't,
    {
        let defs = self.fields_of(ty, variant_of(v));
        match v {
            ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. } => match fields {
                FieldsValueOwned::Named(f) => Some((&f.iter().find(|(n, _)| n == name)?.1, named(defs, name))),
                FieldsValueOwned::Unnamed(f) => {
                    let k = name.parse().ok()?;
                    Some((f.get(k)?, unnamed(defs, k)))
                }
                FieldsValueOwned::Unit => None,
            },
            ValueOwned::Array(e) => Some((e.get(name.parse::<usize>().ok()?)?, self.element_of(ty))),
            ValueOwned::Tuple(e) => {
                let k: usize = name.parse().ok()?;
                let ty = match self.inline(ty) {
                    Some(TypeOwned::Tuple(types)) => types.get(k),
                    _ => None,
                };
                Some((e.get(k)?, ty))
            }
            _ => None,
        }
    }

    /// The type of the elements of a sequence `ty`.
    fn element_of<'t>(self, ty: Option<&'t TypeOwned>) -> Option<&'t TypeOwned>
    where
        'b: 't,
    {
        match self.inline(ty)? {
            TypeOwned::Vec(inner) | TypeOwned::Series(inner) | TypeOwned::Array { ty: inner, .. } => Some(inner),
            _ => None,
        }
    }
}

/// The number at `path` in `unit`, given by its symbol and its kind.
fn field_of(path: &str, unit: Option<Unit>) -> NumberField {
    match unit {
        Some((symbol, kind)) => NumberField::new(path, LaneUnit::new(symbol, kind.as_ref().map(DimOwned::as_dim))),
        None => NumberField::plain(path),
    }
}

/// Adds the numbers in `v` of type `ty` to `out`, at `path` and below, down to [DEPTH_MAX] levels.
fn numbers_in((v, ty): (&ValueOwned, Option<&TypeOwned>), cx: Cx<'_>, (path, depth): (&mut String, usize), out: &mut Vec<NumberField>) {
    if let Some((_, unit)) = number_of(v, ty, cx.bundle) {
        out.push(field_of(path, unit));
        return;
    }
    let (ValueOwned::Struct { fields: FieldsValueOwned::Named(f) } | ValueOwned::Enum { fields: FieldsValueOwned::Named(f), .. }) = v
    else {
        return;
    };
    if depth >= DEPTH_MAX {
        return;
    }
    let defs = cx.fields_of(ty, variant_of(v));
    for (name, x) in f {
        let len = path.len();
        if len > 0 {
            path.push('.');
        }
        path.push_str(name);
        numbers_in((x, named(defs, name)), cx, (path, depth + 1), out);
        path.truncate(len);
    }
}

/// A value and its type, where known.
type Typed<'t> = (&'t ValueOwned, Option<&'t TypeOwned>);

/// A quantity's unit: its symbol and, where known, its kind.
type Unit = (String, Option<DimOwned>);

/// `v` as a number, with its unit's symbol and kind where it is a quantity; None where it is neither.
fn number_of(v: &ValueOwned, ty: Option<&TypeOwned>, bundle: &ApiBundleOwned) -> Option<(f64, Option<Unit>)> {
    if let Some(q) = quantity(v, ty, bundle) {
        return Some((q.x, Some((q.symbol, q.kind))));
    }
    match v {
        ValueOwned::Numeric(n) => Some((n.to_f64(), None)),
        v => Some((eventfull_field::counter_in(v, ty?, bundle)?, None)),
    }
}

/// The variant a value of an enum is of.
fn variant_of(v: &ValueOwned) -> Option<&str> {
    match v {
        ValueOwned::Enum { variant, .. } => Some(variant),
        _ => None,
    }
}

/// The type of the field `name` of `defs`.
fn named<'t>(defs: Option<&'t FieldsOwned>, name: &str) -> Option<&'t TypeOwned> {
    match defs? {
        FieldsOwned::Named(d) => d.iter().find(|d| !d.is_flag() && d.ident.as_deref() == Some(name)).map(|d| &d.ty),
        _ => None,
    }
}

/// The type of the `k`th unnamed field of `defs`.
fn unnamed(defs: Option<&FieldsOwned>, k: usize) -> Option<&TypeOwned> {
    match defs? {
        FieldsOwned::Unnamed(d) => d.iter().filter(|d| !d.is_flag()).nth(k).map(|d| &d.ty),
        _ => None,
    }
}

/// The neighbours the fields `fields`, defined by `defs`, are to each other.
fn field_peers(fields: &FieldsValueOwned, defs: Option<&FieldsOwned>, bundle: &ApiBundleOwned) -> Peers {
    match fields {
        FieldsValueOwned::Named(f) => Peers::of(f.iter().map(|(n, v)| (v, named(defs, n))), bundle),
        FieldsValueOwned::Unnamed(f) => Peers::of(f.iter().enumerate().map(|(k, v)| (v, unnamed(defs, k))), bundle),
        FieldsValueOwned::Unit => Peers::default(),
    }
}

/// A value of a quantity type: its number in its unit, the unit's symbol, the kind of quantity it is and how finely it
/// is known.
struct Quantity {
    x: f64,
    symbol: String,
    kind: Option<DimOwned>,
    resolution: Resolution,
}

impl Quantity {
    /// Its unit, of its kind.
    fn unit(&self) -> DisplayUnit<'_> {
        DisplayUnit::new(&self.symbol, self.kind.as_ref().map(DimOwned::as_dim))
    }

    /// The lane's digits of the number among `peers`, in a prefix where the unit of its kind takes one.
    fn digits(&self, digits: u8, peers: &Peers) -> Written {
        self.resolution.digits(self.x, digits, self.unit(), peers)
    }

    /// The number and its unit with `digits` significant digits: "12.5 mg", "0.812 g", "≈0 mm".
    fn shown(&self, digits: u8, peers: &Peers) -> impl fmt::Display + '_ {
        let w = self.digits(digits, peers);
        let mark = w.mark();
        let value = w.digits.value_shown(self.x, self.unit());
        fmt::from_fn(move |f| write!(f, "{mark}{value}"))
    }
}

/// `v` as a quantity where `ty` is a quantity type of `bundle`: a `ww_si::Quantity`, an `exact_units::Fixed` or a
/// `Point`, read by `ww_quantity`. A `Point` (°C) has no kind: its symbol says how it reads.
fn quantity(v: &ValueOwned, ty: Option<&TypeOwned>, bundle: &ApiBundleOwned) -> Option<Quantity> {
    let q = dyn_quantity(v, ty, bundle)?;
    let kind = q.origin.is_none().then(|| q.unit.dim()).flatten();
    let resolution = Resolution::of(&q);
    Some(Quantity { x: q.to_f64(), symbol: q.symbol(), kind, resolution })
}

/// `v` as `ww_quantity` reads it, where `ty` is a quantity type of `bundle`.
pub(super) fn dyn_quantity(v: &ValueOwned, ty: Option<&TypeOwned>, bundle: &ApiBundleOwned) -> Option<ww_quantity::DynQuantity> {
    let ty = ty?.get_in_line(bundle).ok()?;
    if !matches!(ty, TypeOwned::Struct(_)) || matches!(v, ValueOwned::Opaque(_)) {
        return None;
    }
    ww_quantity::DynQuantity::from_value(v, ty, bundle)
}

/// `head` and a value of a type of the bundle, its fields `name=value` with spaces between, or its first field only;
/// floats and quantities to the lane's digits.
struct Labelled<'v> {
    head: &'v str,
    value: (&'v ValueOwned, Option<&'v TypeOwned>),
    first_only: bool,
    cx: Cx<'v>,
}

impl fmt::Display for Labelled<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.head)?;
        let take = if self.first_only { 1 } else { usize::MAX };
        let (value, ty) = self.value;
        let cx = self.cx;
        match value {
            ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. } => {
                let defs = cx.fields_of(ty, variant_of(value));
                let peers = field_peers(fields, defs, cx.bundle);
                let cx = cx.among(&peers);
                match fields {
                    FieldsValueOwned::Named(v) => {
                        v.iter().take(take).try_for_each(|(n, v)| write!(f, " {n}={}", Compact(v, named(defs, n), cx)))
                    }
                    FieldsValueOwned::Unnamed(v) => v
                        .iter()
                        .enumerate()
                        .take(take)
                        .try_for_each(|(k, v)| write!(f, " {}", Compact(v, unnamed(defs, k), cx))),
                    FieldsValueOwned::Unit => Ok(()),
                }
            }
            v => write!(f, " {}", Compact(v, ty, cx)),
        }
    }
}

/// A value of a type of the bundle (None where it is not known) on one line: numbers, quantities with their unit,
/// quoted strings, `{a=1 b=2}`, `[1, 2, ..]`; floats and quantities to the lane's digits.
struct Compact<'v>(&'v ValueOwned, Option<&'v TypeOwned>, Cx<'v>);

impl fmt::Display for Compact<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(v, ty, cx) = *self;
        if let Some(q) = quantity(v, ty, cx.bundle) {
            return q.shown(cx.digits, cx.peers).fmt(f);
        }
        let ty = cx.inline(ty);
        let number = |(int, float): (Option<i128>, f64)| Number { int, float, digits: cx.digits };
        match v {
            ValueOwned::Bool(b) => write!(f, "{b}"),
            ValueOwned::Numeric(n) => write!(f, "{}", number((n.to_i128(), n.to_f64()))),
            ValueOwned::String(s) => write!(f, "{s:?}"),
            ValueOwned::Vec(v) | ValueOwned::Array(v) => Sequence(v, cx.element_of(ty), cx).fmt(f),
            ValueOwned::Tuple(v) => {
                let types = match ty {
                    Some(TypeOwned::Tuple(t)) => Some(t.as_slice()),
                    _ => None,
                };
                f.write_str("(")?;
                list(f, v, &|k| types.and_then(|t| t.get(k)), cx)?;
                f.write_str(")")
            }
            ValueOwned::Struct { fields } => Braced(fields, cx.fields_of(ty, None), cx).fmt(f),
            ValueOwned::Enum { variant, fields } => {
                f.write_str(variant)?;
                match fields {
                    FieldsValueOwned::Unit => Ok(()),
                    fields => Braced(fields, cx.fields_of(ty, Some(variant)), cx).fmt(f),
                }
            }
            ValueOwned::Option(None) => f.write_str("-"),
            ValueOwned::Option(Some(v)) => {
                let some = match ty {
                    Some(TypeOwned::Option { some_ty }) => Some(&**some_ty),
                    _ => None,
                };
                Compact(v, some, cx).fmt(f)
            }
            ValueOwned::Result(r) => {
                let (ok, err) = match ty {
                    Some(TypeOwned::Result { ok_ty, err_ty }) => (Some(&**ok_ty), Some(&**err_ty)),
                    _ => (None, None),
                };
                match r {
                    Ok(v) => Compact(v, ok, cx).fmt(f),
                    Err(e) => write!(f, "Err({})", Compact(e, err, cx)),
                }
            }
            ValueOwned::Range(r) => {
                let (a, b) = (number((r.start.to_i128(), r.start.to_f64())), number((r.end.to_i128(), r.end.to_f64())));
                write!(f, "{a}..{b}")
            }
            ValueOwned::RangeInclusive(r) => {
                let (a, b) = (number((r.start().to_i128(), r.start().to_f64())), number((r.end().to_i128(), r.end().to_f64())));
                write!(f, "{a}..={b}")
            }
            ValueOwned::Char(c) => write!(f, "{c:?}"),
            ValueOwned::EnumSet(mask) => EnumSet(*mask, ty, cx).fmt(f),
            ValueOwned::Opaque(o) => write!(f, "<{}: {}>", o.type_name, Hex::new(&o.bytes, cx.elements_max())),
            // the undecoded tail of a raw unsized field: its length, then its first bytes
            ValueOwned::Raw(bytes) if bytes.is_empty() => f.write_str("<0 bytes>"),
            ValueOwned::Raw(bytes) => write!(f, "<{} bytes: {}>", bytes.len(), Hex::new(bytes, cx.elements_max())),
        }
    }
}

/// A set of enum variants (`ValueOwned::EnumSet`'s mask), `[Red, Blue]`; a bit no variant of `.1`'s enum has is
/// named like a newer variant decoded by a future-version reader: `[<unknown 7>]`. The mask alone where `.1` isn't
/// the set's own `TypeOwned::EnumSet`.
struct EnumSet<'v>(u32, Option<&'v TypeOwned>, Cx<'v>);

impl fmt::Display for EnumSet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(mask, ty, cx) = *self;
        let Some(TypeOwned::EnumSet(item)) = ty else {
            return write!(f, "{mask:#b}");
        };
        let Ok(variants) = enum_set::enum_set_variants(item, cx.bundle) else {
            return write!(f, "{mask:#b}");
        };
        let (names, unknown) = enum_set::enum_set_names(&variants, mask);
        f.write_str("[")?;
        let unknown_names: Vec<String> = enum_set::unknown_bits(unknown).map(enum_set::unknown_bit_name).collect();
        for (i, name) in names.iter().copied().chain(unknown_names.iter().map(String::as_str)).enumerate() {
            write!(f, "{}{name}", if i > 0 { ", " } else { "" })?;
        }
        f.write_str("]")
    }
}

/// A sequence of elements of type `.1`: bytes in hex, else `[a, b, ..]`.
struct Sequence<'v>(&'v [ValueOwned], Option<&'v TypeOwned>, Cx<'v>);

impl fmt::Display for Sequence<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let byte = |v: &ValueOwned| match v {
            ValueOwned::Numeric(n) if n.ty() == NumericBaseType::U8 => n.to_i128(),
            _ => None,
        };
        if !self.0.is_empty() && self.0.iter().all(|v| byte(v).is_some()) {
            f.write_str("[")?;
            for (i, b) in self.0.iter().filter_map(byte).take(self.2.elements_max()).enumerate() {
                write!(f, "{}{b:02X}", if i > 0 { " " } else { "" })?;
            }
            if self.0.len() > self.2.elements_max() {
                write!(f, " .. {} B", self.0.len())?;
            }
            return f.write_str("]");
        }
        f.write_str("[")?;
        list(f, self.0, &|_| self.1, self.2)?;
        f.write_str("]")
    }
}

/// The values `v` with commas between, the `k`th of type `ty(k)`.
fn list<'v>(f: &mut fmt::Formatter<'_>, v: &'v [ValueOwned], ty: &dyn Fn(usize) -> Option<&'v TypeOwned>, cx: Cx<'v>) -> fmt::Result {
    let peers = Peers::of(v.iter().enumerate().map(|(k, x)| (x, ty(k))), cx.bundle);
    let cx = cx.among(&peers);
    for (i, x) in v.iter().take(cx.elements_max()).enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        Compact(x, ty(i), cx).fmt(f)?;
    }
    if v.len() > cx.elements_max() {
        write!(f, ", .. {} items", v.len())?;
    }
    Ok(())
}

/// A struct's or variant's fields, defined by `.1`, in braces.
struct Braced<'v>(&'v FieldsValueOwned, Option<&'v FieldsOwned>, Cx<'v>);

impl fmt::Display for Braced<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(fields, defs, cx) = *self;
        let peers = field_peers(fields, defs, cx.bundle);
        let cx = cx.among(&peers);
        match fields {
            FieldsValueOwned::Named(v) => {
                f.write_str("{")?;
                for (i, (n, x)) in v.iter().enumerate() {
                    write!(f, "{}{n}={}", if i > 0 { " " } else { "" }, Compact(x, named(defs, n), cx))?;
                }
                f.write_str("}")
            }
            FieldsValueOwned::Unnamed(v) => {
                f.write_str("(")?;
                list(f, v, &|k| unnamed(defs, k), cx)?;
                f.write_str(")")
            }
            FieldsValueOwned::Unit => Ok(()),
        }
    }
}

/// An integer: every digit, no prefix.
const WHOLE: Field = Field::still(Decimals::Places(0)).prefix(Prefix::Unit);

/// A number: integers exact, a thin space between thousands ("1 200"); floats to `digits` significant digits as
/// [super::float] writes them: "0.561", "1", "561e−9".
struct Number {
    int: Option<i128>,
    float: f64,
    digits: u8,
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut whole = |x: Exact| write!(f, "{}", WHOLE.show(&mut Held::new(), Some(x), &UnitTree::None).number());
        match self.int {
            Some(i) => match (i64::try_from(i), u64::try_from(i)) {
                (Ok(i), _) => whole(i.into()),
                (_, Ok(i)) => whole(i.into()),
                // more digits than an exact number has
                _ => write!(f, "{i}"),
            },
            None => write!(f, "{}", super::float(self.float, self.digits)),
        }
    }
}

/// What `.1` formats, cut to `.0` characters, ending in `..` when cut.
struct Capped<T>(usize, T);

impl<T: fmt::Display> fmt::Display for Capped<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_capped(f, self.0, &self.1).map(drop)
    }
}

/// [Capped], saying in `.2` whether it cut.
pub(super) struct Noted<'a, T>(pub(super) usize, pub(super) T, pub(super) &'a std::cell::Cell<bool>);

impl<T: fmt::Display> fmt::Display for Noted<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.2.set(write_capped(f, self.0, &self.1)?);
        Ok(())
    }
}

/// Writes `value` up to `left` characters, then `..`; true where it cut.
fn write_capped(f: &mut fmt::Formatter<'_>, left: usize, value: &dyn fmt::Display) -> Result<bool, fmt::Error> {
    let mut w = CapWriter { f, left, cut: false };
    // a cut ends the writes with an error the cap made, not the formatter
    let written = write!(w, "{value}");
    if w.cut {
        w.f.write_str("..")?;
        return Ok(true);
    }
    written.map(|()| false)
}

struct CapWriter<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
    left: usize,
    cut: bool,
}

impl fmt::Write for CapWriter<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.cut {
            return Err(fmt::Error);
        }
        match s.char_indices().nth(self.left) {
            None => {
                self.left -= s.chars().count();
                self.f.write_str(s)
            }
            Some((at, _)) => {
                self.f.write_str(s.get(..at).unwrap_or_default())?;
                self.cut = true;
                Err(fmt::Error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use shrink_wrap::prelude::{ElementSize, UNib32};
    use ww_self::{ItemEnumOwned, Repr, VariantOwned};

    use super::*;

    fn compact(v: &ValueOwned) -> String {
        let bundle = super::super::Decoders::decode_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
        Compact(v, None, Cx::new(&bundle, 3)).to_string()
    }

    #[test]
    fn fields_past_the_limit_given_are_counted() {
        let bundle = super::super::Decoders::decode_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
        let fields = (0..40).map(|k| (format!("f{k}"), ValueOwned::Bool(true))).collect();
        let v = ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) };
        let lines = |most| {
            let mut out = Tooltip::default();
            walk((&v, None), Cx::new(&bundle, 3), most, &mut out);
            let lines = out.items().flat_map(|i| i.lines().map(|(n, t)| format!("{n}: {t}")).collect::<Vec<_>>());
            lines.collect::<Vec<_>>()
        };
        assert_eq!(lines(1_024).len(), 40, "settings show all of them");
        let tip = lines(TOOLTIP_FIELDS_MAX);
        assert_eq!((tip.len(), tip.last().map(String::as_str)), (TOOLTIP_FIELDS_MAX + 1, Some("..: 8 more fields")));
    }

    /// An inline `enum Modifier { Shift, Ctrl }`, discriminants 0 and 1.
    fn modifier_enum_set_ty() -> TypeOwned {
        TypeOwned::EnumSet(Box::new(TypeOwned::Enum(ItemEnumOwned {
            instance_of: None,
            future_version: None,
            size: ElementSize::Unsized,
            repr: Repr::UNib32,
            crate_idx: UNib32(0),
            docs: vec![],
            ident: "Modifier".into(),
            path: None,
            generics: vec![],
            variants: vec![
                VariantOwned {
                    docs: vec![],
                    ident: "Shift".into(),
                    fields: FieldsOwned::Unit,
                    discriminant: UNib32(0),
                    since: None,
                },
                VariantOwned {
                    docs: vec![],
                    ident: "Ctrl".into(),
                    fields: FieldsOwned::Unit,
                    discriminant: UNib32(1),
                    since: None,
                },
            ],
        })))
    }

    #[test]
    fn raw_bytes_are_shown_by_their_length_and_first_bytes_in_hex() {
        assert_eq!(compact(&ValueOwned::Raw(vec![0x0A, 0xFF, 0x00])), "<3 bytes: 0A FF 00>", "all of a short one");
        let long = ValueOwned::Raw((0..20).collect());
        assert_eq!(
            compact(&long),
            "<20 bytes: 00 01 02 03 04 05 06 07 ..>",
            "{ELEMENTS_MAX} bytes of a long one, then its length tells the rest"
        );
        assert_eq!(compact(&ValueOwned::Raw(Vec::new())), "<0 bytes>", "an empty one");
    }

    #[test]
    fn a_char_is_shown_quoted_like_rust_debug() {
        assert_eq!(compact(&ValueOwned::Char('a')), "'a'");
        assert_eq!(compact(&ValueOwned::Char('λ')), "'λ'", "beyond ASCII");
    }

    #[test]
    fn an_enum_set_without_its_type_is_shown_as_the_bare_mask() {
        assert_eq!(compact(&ValueOwned::EnumSet(0b101)), "0b101");
    }

    #[test]
    fn an_enum_set_is_shown_by_its_variants_names_an_unknown_bit_named_like_a_future_variant() {
        let bundle = super::super::Decoders::decode_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
        let ty = modifier_enum_set_ty();
        let shown = Compact(&ValueOwned::EnumSet(0b101), Some(&ty), Cx::new(&bundle, 3)).to_string();
        assert_eq!(shown, "[Shift, <unknown 2>]", "bit 0 is Shift, bit 2 has no variant");
    }
}
