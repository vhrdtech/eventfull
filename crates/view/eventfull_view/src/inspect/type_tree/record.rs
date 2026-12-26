//! A type's entry in its bundle as `ww_self` keeps it: every name and number is the record's own.

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};

use eventfull_field::StreamItem;
use exact_units::{Count, units};
use shrink_wrap::ElementSize;
use ww_numeric::NumericAnyTypeOwned;
use ww_self::{ApiBundleOwned, FieldOwned, GenericArgOwned, GenericParamOwned, Length, Repr, TypeLocationOwned, TypeOwned};
use ww_version::{FullVersionOwned, VersionTriplet, WireVersion};

use super::layout::fields_of;
use super::{NAME_BYTES_MAX, name_of};

/// The most fields and variants of one [Record].
pub const RECORD_ROWS_MAX: usize = 4096;
/// The most bytes of a [RecordText].
pub const RECORD_TEXT_BYTES_MAX: usize = 1 << 20;
/// The most types written into one [Kept].
pub const KEPT_TYPES_MAX: usize = 256;
/// The most crates of an [Around].
pub const CRATES_MAX: usize = 1024;

/// The number of an entry in a bundle's list of types, by which other entries name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryNo(pub u32);

/// An entry of a bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Its number.
    pub no: EntryNo,
    /// The name the entry gives, its modules before it: `units::Second`.
    pub name: String,
    /// The number of its crate among [Around::crates].
    pub krate: u32,
    /// What is kept of it.
    pub kind: RecordKind,
    /// The entries its fields name, by number.
    pub names: Vec<NamedEntry>,
    /// Whether a limit left something out.
    pub cut: bool,
}

/// What is kept of an entry.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordKind {
    /// A struct's definition.
    Struct {
        /// How its size is kept inside another value.
        size: ElementSize,
        /// Whether its fields are slots, written only where they are set.
        sparse: bool,
        /// Whether it is written as its one field.
        transparent: bool,
        /// Its type and const parameters.
        generics: Vec<String>,
        /// Its fields in order.
        fields: Vec<RecordField>,
    },
    /// An enum's definition.
    Enum {
        /// How its size is kept inside another value.
        size: ElementSize,
        /// How its discriminants are written.
        repr: Repr,
        /// Its type and const parameters.
        generics: Vec<String>,
        /// Its variants in order.
        variants: Vec<RecordVariant>,
    },
    /// The name alone, and the signature a definition of it must have.
    NameOnly {
        /// The signature's bytes.
        signature: Vec<u8>,
    },
    /// A type that is no definition, which no well-formed bundle has.
    Other(Kept),
}

/// A field as it is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordField {
    /// Its name, where it has one.
    pub name: Option<String>,
    /// Its type as kept.
    pub kept: Kept,
    /// Its type as it reads in code.
    pub reads_as: String,
    /// Its default as kept.
    pub default: Option<String>,
    /// The wire version it exists since.
    pub since: Option<WireVersion>,
    /// Its slot in a sparse struct.
    pub slot: Option<u32>,
}

/// A variant as it is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordVariant {
    /// Its name.
    pub name: String,
    /// The number that tells it from the others.
    pub discriminant: u32,
    /// The wire version it exists since.
    pub since: Option<WireVersion>,
    /// Its fields in order.
    pub fields: Vec<RecordField>,
}

/// A type as the record writes it: `Instance 68 ⟨84⟨82, 83⟩, 70, F32, 71⟩`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Kept {
    /// Its text in pieces, so that a number can lead to its entry.
    pub parts: Vec<KeptPart>,
    /// Whether it goes on past [KEPT_TYPES_MAX] types.
    pub cut: bool,
}

/// A stream or property of an API as it is kept, the type of its items with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptItem {
    /// Its name.
    pub name: String,
    /// The type of its items as kept.
    pub kept: Kept,
    /// That type as it reads in code.
    pub reads_as: String,
}

/// A piece of a [Kept].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptPart {
    /// Text.
    Text(String),
    /// The number of an entry.
    Entry(EntryNo),
}

impl fmt::Display for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in &self.parts {
            match part {
                KeptPart::Text(text) => f.write_str(text)?,
                KeptPart::Entry(no) => write!(f, "{}", no.0)?,
            }
        }
        if self.cut { f.write_str("..") } else { Ok(()) }
    }
}

/// An entry another one names.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedEntry {
    /// Its number.
    pub no: EntryNo,
    /// Its name with its modules; None where the bundle has no such entry.
    pub name: Option<String>,
    /// The number of its crate among [Around::crates].
    pub krate: Option<u32>,
    /// The signature of an entry kept by name alone; None for one kept with its definition.
    pub signature: Option<Vec<u8>>,
}

/// The bundle around its entries.
#[derive(Debug, Clone, PartialEq)]
pub struct Around {
    /// The version of `ww_self` that wrote it.
    pub ww_self: VersionTriplet,
    /// How many types it holds.
    pub types: Count<units::Item, u64>,
    /// The crates its types are of, in order: an entry names its crate by the place here.
    pub crates: Vec<KeptCrate>,
    /// Whether there are more than [CRATES_MAX].
    pub cut: bool,
}

/// A crate a bundle names.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptCrate {
    /// Its name and package version.
    pub krate: FullVersionOwned,
    /// The wire version of its types, where it states one.
    pub wire: Option<WireVersion>,
}

/// A field of a struct, or of one of an enum's variants, by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldAt {
    /// A field of a struct.
    Struct(usize),
    /// A field of a variant.
    Variant {
        /// The variant.
        variant: usize,
        /// The field in it.
        field: usize,
    },
}

/// A piece of the record as text, for a person to read and copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordText {
    /// The text, in Rust's debug form.
    pub text: String,
    /// Whether it goes on past [RECORD_TEXT_BYTES_MAX].
    pub cut: bool,
}

/// `kept` as text.
pub(super) fn text(kept: &dyn fmt::Debug) -> RecordText {
    let mut to = CutText { text: String::new(), max: RECORD_TEXT_BYTES_MAX, cut: false };
    // the only error is the cut's own
    let _cut = write!(to, "{kept:#?}");
    RecordText { text: to.text, cut: to.cut }
}

/// `value` on one line, at most `max` bytes.
pub(super) fn debug_text(value: &dyn fmt::Debug, max: usize) -> RecordText {
    let mut to = CutText { text: String::new(), max, cut: false };
    // the only error is the cut's own
    let _cut = write!(to, "{value:?}");
    RecordText { text: to.text, cut: to.cut }
}

struct CutText {
    text: String,
    max: usize,
    cut: bool,
}

impl fmt::Write for CutText {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = s.floor_char_boundary(self.max - self.text.len());
        self.text.push_str(s.get(..end).unwrap_or_default());
        self.cut |= end < s.len();
        if self.cut { Err(fmt::Error) } else { Ok(()) }
    }
}

/// The field `at` of entry `no`.
pub(super) fn field_at(bundle: &ApiBundleOwned, no: EntryNo, at: FieldAt) -> Option<&FieldOwned> {
    let TypeLocationOwned::InLine { ty, .. } = bundle.types.get(no.0 as usize)? else {
        return None;
    };
    match (ty, at) {
        (TypeOwned::Struct(def), FieldAt::Struct(field)) => fields_of(&def.fields).get(field),
        (TypeOwned::Enum(def), FieldAt::Variant { variant, field }) => fields_of(&def.variants.get(variant)?.fields).get(field),
        _ => None,
    }
}

pub(super) fn around(bundle: &ApiBundleOwned) -> Around {
    let crates = (0..).zip(&bundle.ext_crates).take(CRATES_MAX);
    Around {
        ww_self: bundle.ww_self_version,
        types: Count::new(bundle.types.len() as u64),
        crates: crates
            .map(|(index, krate)| KeptCrate { krate: krate.clone(), wire: bundle.crate_wire(index) })
            .collect(),
        cut: bundle.ext_crates.len() > CRATES_MAX,
    }
}

pub(super) fn item(bundle: &ApiBundleOwned, item: StreamItem<'_>) -> KeptItem {
    let mut reader = Reader {
        bundle,
        rows_left: RECORD_ROWS_MAX,
        names: BTreeSet::new(),
        cut: false,
    };
    KeptItem {
        name: item.name.to_owned(),
        kept: reader.kept(item.ty, &[]),
        reads_as: name_of(item.ty, bundle, &[]),
    }
}

pub(super) fn record(bundle: &ApiBundleOwned, no: EntryNo) -> Option<Record> {
    let mut reader = Reader {
        bundle,
        rows_left: RECORD_ROWS_MAX,
        names: BTreeSet::new(),
        cut: false,
    };
    let kept = bundle.types.get(no.0 as usize)?;
    let kind = match kept {
        TypeLocationOwned::SkippedFullVersion { signature, .. } => RecordKind::NameOnly { signature: signature.clone() },
        TypeLocationOwned::InLine { ty: TypeOwned::Struct(def), .. } => RecordKind::Struct {
            size: def.size,
            sparse: def.sparse,
            transparent: def.is_transparent(),
            generics: def.generics.iter().map(|param| param.ident.clone()).collect(),
            fields: reader.fields(fields_of(&def.fields), &def.generics),
        },
        TypeLocationOwned::InLine { ty: TypeOwned::Enum(def), .. } => RecordKind::Enum {
            size: def.size,
            repr: def.repr.clone(),
            generics: def.generics.iter().map(|param| param.ident.clone()).collect(),
            variants: reader.variants(def),
        },
        TypeLocationOwned::InLine { ty, .. } => RecordKind::Other(reader.kept(ty, &[])),
    };
    let (name, krate) = named(kept);
    let names = reader.names.iter().map(|&no| named_entry(bundle, no)).collect();
    Some(Record { no, name, krate, kind, names, cut: reader.cut })
}

/// The name of an entry with its modules, and the number of its crate.
fn named(kept: &TypeLocationOwned) -> (String, u32) {
    match kept {
        TypeLocationOwned::SkippedFullVersion { crate_idx, type_name, .. } => (type_name.clone(), crate_idx.0),
        TypeLocationOwned::InLine { ty, crate_idx } => match ty {
            TypeOwned::Struct(def) => (def.qualified_name(), def.crate_idx.0),
            TypeOwned::Enum(def) => (def.qualified_name(), def.crate_idx.0),
            _ => (super::NAME_UNREAD.to_owned(), crate_idx.0),
        },
    }
}

fn named_entry(bundle: &ApiBundleOwned, no: EntryNo) -> NamedEntry {
    let kept = bundle.types.get(no.0 as usize);
    let (name, krate) = kept.map(named).unzip();
    let signature = match kept {
        Some(TypeLocationOwned::SkippedFullVersion { signature, .. }) => Some(signature.clone()),
        Some(TypeLocationOwned::InLine { .. }) | None => None,
    };
    NamedEntry { no, name, krate, signature }
}

struct Reader<'a> {
    bundle: &'a ApiBundleOwned,
    rows_left: usize,
    names: BTreeSet<EntryNo>,
    cut: bool,
}

impl Reader<'_> {
    /// Whether there is room for one more row.
    fn row(&mut self) -> bool {
        let left = self.rows_left.checked_sub(1);
        self.cut |= left.is_none();
        self.rows_left = left.unwrap_or(0);
        left.is_some()
    }

    fn variants(&mut self, def: &ww_self::ItemEnumOwned) -> Vec<RecordVariant> {
        let mut variants = Vec::new();
        for variant in &def.variants {
            if !self.row() {
                break;
            }
            variants.push(RecordVariant {
                name: variant.ident.clone(),
                discriminant: variant.discriminant.0,
                since: variant.since,
                fields: self.fields(fields_of(&variant.fields), &def.generics),
            });
        }
        variants
    }

    fn fields(&mut self, of: &[FieldOwned], params: &[GenericParamOwned]) -> Vec<RecordField> {
        let mut fields = Vec::new();
        for field in of {
            if !self.row() {
                break;
            }
            fields.push(RecordField {
                name: field.ident.clone(),
                kept: self.kept(&field.ty, params),
                reads_as: name_of(&field.ty, self.bundle, params),
                default: field.default.as_ref().map(|value| {
                    let text = debug_text(value, NAME_BYTES_MAX);
                    self.cut |= text.cut;
                    text.text
                }),
                since: field.since,
                slot: field.slot.map(|slot| slot.0),
            });
        }
        fields
    }

    fn kept(&mut self, ty: &TypeOwned, params: &[GenericParamOwned]) -> Kept {
        let mut line = Line { kept: Kept::default(), types_left: KEPT_TYPES_MAX, params };
        // a number by itself says too little: `OutOfLine 5`, `Instance 68 ⟨..⟩`; inside another type it is enough
        match ty {
            TypeOwned::OutOfLine { .. } => {
                line.push("OutOfLine ");
                line.ty(ty);
            }
            TypeOwned::Instance { type_idx, args } => {
                line.push("Instance ");
                line.entry(EntryNo(type_idx.0));
                line.push(" ");
                line.args(args);
            }
            _ => line.ty(ty),
        }
        self.names.extend(line.kept.parts.iter().filter_map(|part| match part {
            KeptPart::Entry(no) => Some(*no),
            KeptPart::Text(_) => None,
        }));
        self.cut |= line.kept.cut;
        line.kept
    }
}

/// Writes one [Kept].
struct Line<'p> {
    kept: Kept,
    types_left: usize,
    params: &'p [GenericParamOwned],
}

impl Line<'_> {
    fn push(&mut self, text: &str) {
        if self.kept.cut {
            return;
        }
        match self.kept.parts.last_mut() {
            Some(KeptPart::Text(last)) => last.push_str(text),
            _ => self.kept.parts.push(KeptPart::Text(text.to_owned())),
        }
    }

    /// Takes the room of one more type; none left ends the line.
    fn room(&mut self) -> bool {
        let left = self.types_left.checked_sub(1);
        self.kept.cut |= left.is_none();
        self.types_left = left.unwrap_or(0);
        left.is_some()
    }

    fn counted(&mut self, text: impl FnOnce() -> String) {
        if self.room() {
            self.push(&text());
        }
    }

    fn ty(&mut self, ty: &TypeOwned) {
        if !self.room() {
            return;
        }
        match ty {
            TypeOwned::OutOfLine { type_idx } => self.entry(EntryNo(type_idx.0)),
            TypeOwned::Instance { type_idx, args } => {
                self.entry(EntryNo(type_idx.0));
                self.args(args);
            }
            TypeOwned::Vec(inner) => self.list("Vec", [&**inner], None),
            TypeOwned::Series(inner) => self.list("Series", [&**inner], None),
            TypeOwned::EnumSet(inner) => self.list("EnumSet", [&**inner], None),
            TypeOwned::Box(inner) => self.list("Box", [&**inner], None),
            TypeOwned::Option { some_ty } => self.list("Option", [&**some_ty], None),
            TypeOwned::Result { ok_ty, err_ty } => self.list("Result", [&**ok_ty, &**err_ty], None),
            TypeOwned::Tuple(types) => self.list("Tuple", types, None),
            TypeOwned::Array { len, ty } => self.list("Array", [&**ty], Some(len)),
            TypeOwned::MaxLen { max_len, ty } => self.list("MaxLen", [&**ty], Some(max_len)),
            // a definition is an entry, never inside a field
            TypeOwned::Struct(def) => self.push(&format!("Struct {}", def.ident)),
            TypeOwned::Enum(def) => self.push(&format!("Enum {}", def.ident)),
            leaf => self.leaf(leaf),
        }
    }

    /// A type that holds no other.
    fn leaf(&mut self, ty: &TypeOwned) {
        match ty {
            TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base)) => self.push(&format!("{base:?}")),
            TypeOwned::NumericAny(NumericAnyTypeOwned::SubType { base, .. }) => self.push(&format!("SubType⟨{base:?}⟩")),
            TypeOwned::NumericAny(NumericAnyTypeOwned::ShiftScale { base, .. }) => self.push(&format!("ShiftScale⟨{base:?}⟩")),
            TypeOwned::Range(base) => self.push(&format!("Range⟨{base:?}⟩")),
            TypeOwned::RangeInclusive(base) => self.push(&format!("RangeInclusive⟨{base:?}⟩")),
            TypeOwned::Param(param) => self.push(&format!("Param {}", param.0)),
            // `Bool`, `Flag`, `String`, `Char`, `RawUnsized`: the record's own word
            plain => self.push(&debug_text(plain, NAME_BYTES_MAX).text),
        }
    }

    fn entry(&mut self, no: EntryNo) {
        self.kept.parts.push(KeptPart::Entry(no));
    }

    fn list<'t>(&mut self, name: &str, types: impl IntoIterator<Item = &'t TypeOwned>, len: Option<&Length>) {
        self.push(name);
        self.push("⟨");
        for (nth, ty) in types.into_iter().enumerate() {
            if self.kept.cut {
                return;
            }
            if nth > 0 {
                self.push(", ");
            }
            self.ty(ty);
        }
        if let Some(len) = len {
            self.push(", ");
            self.len(len);
        }
        self.push("⟩");
    }

    /// A length: its number, or the name of the parameter that gives it, cut at [NAME_BYTES_MAX].
    fn len(&mut self, len: &Length) {
        match len {
            Length::Fixed(len) => self.push(&len.0.to_string()),
            Length::Param(param) => match self.params.get(param.0 as usize) {
                Some(named) => {
                    let end = named.ident.floor_char_boundary(NAME_BYTES_MAX);
                    self.push(named.ident.get(..end).unwrap_or_default());
                }
                None => self.push(&format!("Param {}", param.0)),
            },
        }
    }

    fn args(&mut self, args: &[GenericArgOwned]) {
        self.push("⟨");
        for (nth, arg) in args.iter().enumerate() {
            if self.kept.cut {
                return;
            }
            if nth > 0 {
                self.push(", ");
            }
            match arg {
                GenericArgOwned::Type(ty) => self.ty(ty),
                // counted as a type is: an instance can have as many of either
                GenericArgOwned::Const(value) => self.counted(|| debug_text(value, NAME_BYTES_MAX).text),
                GenericArgOwned::ConstParam(param) => self.counted(|| format!("ConstParam {}", param.0)),
            }
        }
        self.push("⟩");
    }
}
