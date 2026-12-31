//! A field of a track's items: an item decoded from its type's API bundle by `ww_self`, a number read at the field's
//! path.

mod named;

use std::collections::BTreeMap;
use std::sync::Arc;

use shrink_wrap::UNib32;
use ww_self::signature::Resolve;
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, Length, TypeOwned, ValueOwned};
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::filter::PATH_SEGMENTS_MAX;
use crate::known::{StoredAt, find_stored, known_type};
use crate::units::{FieldUnit, Quantity, define_by_name, number_in, quantity_of};

/// The most fields listed of one type.
pub const FIELDS_MAX: usize = 1024;
/// The most elements of an array that are listed. A longer array holds data rather than fields; a path still names each.
pub const ELEMENTS_LISTED_MAX: usize = 16;

/// Why a filter's field is not read from the input's items.
#[derive(Debug)]
pub enum FieldError {
    /// The input's items name no type: no field to read.
    Untyped,
    /// Neither the input's run nor `eventfull_core` holds the bundle the item type names, and `eventfull_core`'s own
    /// does not read the type's wire version ([known_type]).
    NoBundle,
    /// The bundle did not decode.
    Bundle(Box<dyn std::error::Error + Send + Sync>),
    /// The bundle does not define the item type.
    NoType,
    /// A name of the path is no field of the struct or the variant before it, no variant of the enum and no place in the
    /// array or tuple before it; or the path ends at an enum, at a variant of named fields, of several unnamed ones or of none.
    NoField,
    /// The bundle leaves out a definition the item needs, known from another crate's API snapshot, and the resolver
    /// did not put it back. The numbers of `exact_units` need none: their names say how they are stored.
    Skipped(String),
}

impl core::fmt::Display for FieldError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Untyped => f.write_str("the input's items name no type"),
            Self::NoBundle => f.write_str("no bundle at hand defines the input's item type"),
            Self::Bundle(e) => write!(f, "the item type's bundle did not decode: {e}"),
            Self::NoType => f.write_str("the bundle does not define the input's item type"),
            Self::NoField => f.write_str("the item type has no such field"),
            Self::Skipped(name) => write!(f, "the item type's bundle leaves out {name}, and no snapshot at hand defines it"),
        }
    }
}

impl std::error::Error for FieldError {}

/// A field of the items of one track: their type and the steps of the path to the field.
pub struct Field {
    bundle: ApiBundleOwned,
    /// The item's type
    root: TypeOwned,
    leaf: Leaf,
    steps: Vec<Step>,
}

/// What stands at the end of a field's path.
#[derive(Debug, Clone, PartialEq)]
enum Leaf {
    Number,
    Bool,
    Quantity(Box<(TypeOwned, Quantity)>),
    /// Of another type: no number is in it, as far as its type tells.
    Other(Box<TypeOwned>),
}

impl Leaf {
    fn of(ty: TypeOwned, bundle: &ApiBundleOwned) -> Self {
        match ty.get_in_line(bundle) {
            Ok(TypeOwned::NumericAny(_)) => Self::Number,
            Ok(TypeOwned::Bool) => Self::Bool,
            _ => match quantity_of(&ty, bundle) {
                Some(quantity) => Self::Quantity((ty, quantity).into()),
                None => Self::Other(ty.into()),
            },
        }
    }

    /// The number of `value`, of this type.
    fn number(&self, value: &ValueOwned, bundle: &ApiBundleOwned) -> Option<f64> {
        let ty = match (value, self) {
            (ValueOwned::Numeric(n), _) => return Some(n.to_f64()),
            (ValueOwned::Bool(is), _) => return Some(f64::from(u8::from(*is))),
            (_, Self::Quantity(of)) => match &**of {
                (_, Quantity::Scaled(scale, _)) => return Some(number_in(value)? * scale.to_f64()),
                (ty, Quantity::Defined(_)) => ty,
            },
            (_, Self::Other(ty)) => ty,
            (_, Self::Number | Self::Bool) => return None,
        };
        Some(ww_quantity::DynQuantity::from_value(value, ty.get_in_line(bundle).ok()?, bundle)?.to_f64())
    }
}

/// A field of a type that reads as a number, as [numbers_of] lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberAt {
    /// Its path, as [Field::new] takes it.
    pub path: String,
    /// The unit [Field::read] gives its number in; None for a plain number.
    pub unit: Option<FieldUnit>,
    /// Whether it is a bool: its numbers are 1 for true and 0 for false.
    pub is_bool: bool,
}

/// An item type with the bundle that defines it, ready to read values by.
struct Typed {
    bundle: ApiBundleOwned,
    root: TypeOwned,
    /// The file's revision, where the bundle is not its own
    stored_at: Option<StoredAt>,
}

impl Typed {
    /// The type of the items of `def`, by a bundle of `bundles`, else by `known`, a bundle at hand and its hash, else by
    /// the bundle `resolve` has of the very crate version the track names.
    fn of(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        known: (&[u8], &[u8]),
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        let ty = match &def.items {
            ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. } => ty,
            ItemsOwned::WireWeaver { bundle, path, item: None, .. } => {
                return Self::at_path(bundles.get(bundle).ok_or(FieldError::NoBundle)?, path, resolve);
            }
            _ => return Err(FieldError::Untyped),
        };
        let exact = bundles.get(&ty.bundle).map(|b| &**b).or_else(|| (ty.bundle == known.0).then_some(known.1));
        // a bundle without a wire version is its crate version's own; one with another reads the file's or does not
        let is_own = |b: &ApiBundleOwned| ty.wire.is_none() || b.crate_wire(0) == ty.wire;
        let resolved = if exact.is_some() { None } else { resolve(&ty.krate) };
        let own = exact.is_some() || resolved.is_some_and(is_own);
        let mut bundle = match resolved {
            Some(bundle) => bundle.clone(),
            None => ww_self::snapshot::decode(exact.unwrap_or(known.1)).map_err(|e| FieldError::Bundle(e.into()))?,
        };
        prepare(&mut bundle, resolve)?;
        let (index, stored_at) = if own {
            (find_stored(&bundle, &ty.krate, &ty.path).ok_or(FieldError::NoType)?, None)
        } else {
            known_type(&bundle, ty).map(|(i, at)| (i, Some(at))).ok_or(FieldError::NoBundle)?
        };
        let root = TypeOwned::OutOfLine { type_idx: UNib32(index) };
        Ok(Self { bundle, root, stored_at })
    }

    /// The type of the items of the stream or property at `path` of the API `saved`, whose track names no item type.
    fn at_path(saved: &[u8], path: &[UNib32], resolve: Resolve<'_, '_>) -> Result<Self, FieldError> {
        let mut bundle = ww_self::snapshot::decode(saved).map_err(|e| FieldError::Bundle(e.into()))?;
        prepare(&mut bundle, resolve)?;
        let root = crate::stream_item(&bundle, path).ok_or(FieldError::NoType)?.ty.clone();
        Ok(Self { bundle, root, stored_at: None })
    }

    /// Refuses a type that needs a definition the bundle leaves out: no value of it decodes.
    fn whole(self) -> Result<Self, FieldError> {
        match ww_self::inline::skipped_reached(&self.root, &self.bundle) {
            Some(skipped) => Err(FieldError::Skipped(skipped.to_string())),
            None => Ok(self),
        }
    }
}

/// Puts the definitions `bundle` leaves out back through `resolve`, and makes its generic types decode.
fn prepare(bundle: &mut ApiBundleOwned, resolve: Resolve<'_, '_>) -> Result<(), FieldError> {
    // those still left out are checked by the caller: only the item's own need them
    let _left = ww_self::inline::inline_skipped(bundle, resolve);
    define_by_name(bundle);
    // a field of a generic type (Fixed<Ratio, One, f32>) decodes once its uses are instantiated
    crate::known::instantiate(bundle).map_err(FieldError::Bundle)
}

/// The fields of the items of track `def` that read as numbers, in the order of their type.
///
/// Numbers, quantities and bools, through structs, enum variants, options, tuples and arrays of at most
/// [ELEMENTS_LISTED_MAX]: at most [FIELDS_MAX], none deeper than a filter's path may be ([PATH_SEGMENTS_MAX]). The
/// arguments are those of [Field::new], which reads each by its path.
pub fn numbers_of(
    def: &TrackDefOwned,
    bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
    resolve: Resolve<'_, '_>,
) -> Result<Vec<NumberAt>, FieldError> {
    let known: (&[u8], &[u8]) = (&eventfull_core::SNAPSHOT_API_HASH, eventfull_core::SNAPSHOT_BUNDLE);
    let typed = Typed::of(def, bundles, known, resolve)?.whole()?;
    let mut out = Vec::new();
    list(&typed.bundle, &typed.root, &mut Vec::new(), &mut out);
    Ok(out)
}

/// Adds to `out` the numbers in a value of `ty`, which stands at `path`.
fn list(bundle: &ApiBundleOwned, ty: &TypeOwned, path: &mut Vec<String>, out: &mut Vec<NumberAt>) {
    if out.len() >= FIELDS_MAX {
        return;
    }
    if let TypeOwned::Option { some_ty } = ty {
        return list(bundle, some_ty, path, out);
    }
    let (unit, is_bool) = match Leaf::of(ty.clone(), bundle) {
        Leaf::Number => (None, false),
        Leaf::Bool => (None, true),
        Leaf::Quantity(of) => match of.1 {
            Quantity::Defined(unit) | Quantity::Scaled(_, unit) => (unit, false),
        },
        Leaf::Other(_) => return list_within(bundle, ty, path, out),
    };
    if !path.is_empty() {
        out.push(NumberAt { path: path.join("."), unit, is_bool });
    }
}

/// [list] for each of `fields`, which have names.
fn list_named(bundle: &ApiBundleOwned, fields: &[FieldOwned], path: &mut Vec<String>, out: &mut Vec<NumberAt>) {
    for field in fields.iter().filter(|f| !f.is_flag()) {
        let Some(name) = &field.ident else { continue };
        path.push(name.clone());
        list(bundle, &field.ty, path, out);
        path.pop();
    }
}

/// [list] for each of `types` side by side, named by their places from 0.
fn list_elements<'t>(
    bundle: &ApiBundleOwned,
    types: impl IntoIterator<Item = &'t TypeOwned>,
    path: &mut Vec<String>,
    out: &mut Vec<NumberAt>,
) {
    for (k, ty) in types.into_iter().enumerate() {
        path.push(k.to_string());
        list(bundle, ty, path, out);
        path.pop();
    }
}

/// [list] for each part of `ty`: a struct, an enum, a tuple or an array.
fn list_within(bundle: &ApiBundleOwned, ty: &TypeOwned, path: &mut Vec<String>, out: &mut Vec<NumberAt>) {
    if path.len() >= PATH_SEGMENTS_MAX {
        return;
    }
    match ty.get_in_line(bundle) {
        Ok(TypeOwned::Struct(s)) => match &s.fields {
            FieldsOwned::Named(fields) => list_named(bundle, fields, path, out),
            FieldsOwned::Unnamed(fields) => list_elements(bundle, fields.iter().map(|f| &f.ty), path, out),
            FieldsOwned::Unit => {}
        },
        Ok(TypeOwned::Tuple(types)) => list_elements(bundle, types, path, out),
        Ok(TypeOwned::Array { len: Length::Fixed(n), ty }) if usize::try_from(n.0).is_ok_and(|n| n <= ELEMENTS_LISTED_MAX) => {
            list_elements(bundle, (0..n.0).map(|_| &**ty), path, out);
        }
        Ok(TypeOwned::Enum(e)) => {
            for variant in &e.variants {
                path.push(variant.ident.clone());
                match &variant.fields {
                    FieldsOwned::Named(fields) if path.len() < PATH_SEGMENTS_MAX => list_named(bundle, fields, path, out),
                    FieldsOwned::Unnamed(one) => {
                        if let [field] = one.as_slice() {
                            list(bundle, &field.ty, path, out);
                        }
                    }
                    FieldsOwned::Named(_) | FieldsOwned::Unit => {}
                }
                path.pop();
            }
        }
        _ => {}
    }
}

/// One name of a field's path, as the item's type reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A named field of the struct, or of the variant, at hand. `held`: the file surely holds it ([StoredAt::holds]);
    /// else the decoder's zero for a missing field may stand there.
    Field { name: String, held: bool },
    /// A variant of the enum at hand: an item of another variant holds no such field. `into` steps into its one
    /// unnamed field, `held` as for [Self::Field]; else the next name is one of its named fields.
    Variant { name: String, into: bool, held: bool },
    /// The value at this place, from 0, in the array, the tuple or the struct of unnamed fields at hand. `held` as for
    /// [Self::Field].
    Element { at: usize, held: bool },
    /// The value of the option at hand: an item without one holds no such field.
    Some,
    /// The value of this name in the list of named values at hand, the last step of a path: an item without it holds no
    /// such field.
    Named { name: String },
}

/// What an item holds at a field's path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    /// The field's number; a quantity in its unit without a prefix; 1 for a true bool, 0 for a false one.
    Number(f64),
    /// The item is of another variant of an enum on the path, has none of an option's value there, or is of an older
    /// revision of its type that may lack the field: it holds no such field, as far as the file tells.
    Absent,
    /// The payload did not decode, or holds no number at the path.
    Unread,
}

impl Field {
    /// The field at `path` in the items of track `def`, the names of a path joined by dots (`peak`, `frame.id.Standard`).
    /// Their type is defined by the bundle `bundles` hold by its hash, or by `eventfull_core`'s own: under its hash,
    /// else where its wire version reads the type's ([known_type]). The definitions it leaves out, known from other
    /// crates' snapshots, are put back through `resolve`.
    ///
    /// A name is a field of the struct before it, or a variant of the enum before it. A variant of one unnamed field
    /// stands for that field (`id.Standard`, an 11-bit ID); the names after a variant of named fields are its fields.
    /// An option stands for the value it may hold. In an array, a tuple or a struct of unnamed fields a name is a place
    /// from 0, in decimal (`q.0`).
    ///
    /// A struct may hold a list of named values: structs of a text `name` and a `value`, as a script writes the fields it
    /// chose. Where the struct has no field of a name, the rest of the path names such a value, dots included. The type
    /// does not tell those names, so the path is taken, and an item without the value holds no such field.
    pub fn new(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        Self::among(def, bundles, (&eventfull_core::SNAPSHOT_API_HASH, eventfull_core::SNAPSHOT_BUNDLE), path, resolve)
    }

    /// As [Self::new], for a field read as words ([Self::read_text]): the path may end at a text or at an enum, whose
    /// words are the variant's name. An empty path is the item itself.
    pub fn in_words(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        let known: (&[u8], &[u8]) = (&eventfull_core::SNAPSHOT_API_HASH, eventfull_core::SNAPSHOT_BUNDLE);
        Self::ending(def, bundles, (known, Ends::Words), path, resolve)
    }

    /// [Self::new] with `known`, a bundle at hand and its hash, in place of `eventfull_core`'s.
    fn among(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        known: (&[u8], &[u8]),
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        Self::ending(def, bundles, (known, Ends::Number), path, resolve)
    }

    /// [Self::among] at a path that ends as `ends` says.
    fn ending(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        (known, ends): ((&[u8], &[u8]), Ends),
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        let typed = Typed::of(def, bundles, known, resolve)?;
        let (leaf, steps) = if path.is_empty() && ends == Ends::Words {
            (typed.root.clone(), Vec::new())
        } else {
            walk((&typed.bundle, ends), &typed.root, path, typed.stored_at)?
        };
        let Typed { bundle, root, .. } = typed.whole()?;
        let leaf = Leaf::of(leaf, &bundle);
        Ok(Self { bundle, root, leaf, steps })
    }

    /// What the item `payload` holds at the field's path.
    pub fn read(&self, payload: &[u8]) -> Reading {
        let Some(value) = self.decoded(payload) else {
            return Reading::Unread;
        };
        match self.find(&value) {
            Ok(At::Value(at)) => self.leaf.number(at, &self.bundle).map_or(Reading::Unread, Reading::Number),
            Ok(At::Named(list, name)) => named::read(list, name),
            Err(reading) => reading,
        }
    }

    /// What the item `payload` holds at the field's path, in words: a text as it is, an enum's variant by its name, a
    /// number in decimal, a bool as `true` or `false`.
    ///
    /// None where the item holds no such field, the payload does not decode or what is there has no words, as a struct.
    pub fn read_text(&self, payload: &[u8]) -> Option<String> {
        let value = self.decoded(payload)?;
        match self.find(&value).ok()? {
            At::Value(at) => self.words(at),
            At::Named(list, name) => named::find(list, name).and_then(|value| match value {
                ValueOwned::Enum { .. } => self.words(named::held(value)?),
                value => self.words(value),
            }),
        }
    }

    fn decoded(&self, payload: &[u8]) -> Option<ValueOwned> {
        ValueOwned::des_shrink_wrap_dyn(payload, &self.root, &self.bundle).ok()
    }

    /// The words of `value`.
    fn words(&self, value: &ValueOwned) -> Option<String> {
        match value {
            ValueOwned::String(text) => Some(text.clone()),
            ValueOwned::Char(one) => Some(one.to_string()),
            ValueOwned::Bool(is) => Some(is.to_string()),
            ValueOwned::Enum { variant, .. } => Some(variant.clone()),
            ValueOwned::Option(Some(one)) => self.words(one),
            value => self.leaf.number(value, &self.bundle).map(|number| number.to_string()),
        }
    }

    /// Where in the item `value` the path ends; what to answer where it holds no such field.
    fn find<'v>(&'v self, value: &'v ValueOwned) -> Result<At<'v>, Reading> {
        let mut at = value;
        for step in &self.steps {
            if let Step::Named { name } = step {
                return Ok(At::Named(at, name));
            }
            let next = match (step, at) {
                (Step::Some, ValueOwned::Option(None))
                | (Step::Field { held: false, .. }, ValueOwned::Struct { .. } | ValueOwned::Enum { .. })
                | (Step::Element { held: false, .. }, ValueOwned::Struct { .. }) => return Err(Reading::Absent),
                (
                    Step::Element { at: k, .. },
                    ValueOwned::Array(list) | ValueOwned::Tuple(list) | ValueOwned::Struct { fields: FieldsValueOwned::Unnamed(list) },
                ) => list.get(*k),
                (Step::Field { name, .. }, ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. }) => field_named(fields, name),
                (Step::Variant { name, .. }, ValueOwned::Enum { variant, .. }) if variant != name => return Err(Reading::Absent),
                (Step::Variant { held: false, .. }, ValueOwned::Enum { .. }) => return Err(Reading::Absent),
                (Step::Variant { into: false, .. }, ValueOwned::Enum { .. }) => Some(at),
                (Step::Some, ValueOwned::Option(Some(one))) => Some(&**one),
                (Step::Variant { into: true, .. }, ValueOwned::Enum { fields: FieldsValueOwned::Unnamed(one), .. }) => one.first(),
                _ => None,
            };
            at = next.ok_or(Reading::Unread)?;
        }
        Ok(At::Value(at))
    }
}

/// Where a path ends in an item.
enum At<'v> {
    /// At this value.
    Value(&'v ValueOwned),
    /// In this list of named values, at the one of this name.
    Named(&'v ValueOwned, &'v str),
}

/// What a path may end at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// A number, or a type that may read as one.
    Number,
    /// Whatever has words: an enum too.
    Words,
}

impl Ends {
    /// Whether a path may end at a value of type `leaf`.
    fn may_be(self, leaf: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
        self == Self::Words || !matches!(leaf.get_in_line(bundle), Ok(TypeOwned::Enum(_)))
    }
}

/// The value of the field `name` of `fields`, when they are named.
fn field_named<'v>(fields: &'v FieldsValueOwned, name: &str) -> Option<&'v ValueOwned> {
    let FieldsValueOwned::Named(fields) = fields else { return None };
    fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

/// Where `leaf` is an option, step to what it may hold.
fn into_some(leaf: &mut TypeOwned, steps: &mut Vec<Step>) {
    while let TypeOwned::Option { some_ty } = leaf {
        *leaf = TypeOwned::clone(some_ty);
        steps.push(Step::Some);
    }
}

/// The type of the element `name` counts to in `ty`, an array, a tuple or a struct of unnamed fields, and the step to it.
/// None where `ty` is none of them, or has no such place.
fn element(ty: &TypeOwned, name: &str, (bundle, stored_at): (&ApiBundleOwned, Option<StoredAt>)) -> Option<(TypeOwned, Step)> {
    let at: usize = name.parse().ok()?;
    // one way to write each place, as a path is compared as text
    if at.to_string() != name {
        return None;
    }
    let (ty, held) = match ty.get_in_line(bundle).ok()? {
        TypeOwned::Array { len: Length::Fixed(n), ty } => (usize::try_from(n.0).is_ok_and(|n| at < n).then_some(&**ty)?, true),
        TypeOwned::Tuple(types) => (types.get(at)?, true),
        TypeOwned::Struct(s) => {
            let FieldsOwned::Unnamed(fields) = &s.fields else { return None };
            let field = fields.get(at)?;
            (&field.ty, stored_at.is_none_or(|stored| stored.holds(s.crate_idx, field)))
        }
        _ => return None,
    };
    Some((ty.clone(), Step::Element { at, held }))
}

/// The type at `path` from `root`, and the steps there; `stored_at`: the file's revision where `bundle` is not its own.
fn walk(
    (bundle, ends): (&ApiBundleOwned, Ends),
    root: &TypeOwned,
    path: &str,
    stored_at: Option<StoredAt>,
) -> Result<(TypeOwned, Vec<Step>), FieldError> {
    let mut leaf = root.clone();
    // the named fields of a variant just stepped into, which the next name picks from
    let mut in_variant: Option<(UNib32, Vec<FieldOwned>)> = None;
    let held = |owner, def: &FieldOwned| stored_at.is_none_or(|at| at.holds(owner, def));
    let mut steps = Vec::new();
    let mut rest = path;
    for name in path.split('.') {
        let from_here = rest;
        rest = rest.get(name.len() + 1..).unwrap_or_default();
        into_some(&mut leaf, &mut steps);
        if in_variant.is_none()
            && let Some((element, step)) = element(&leaf, name, (bundle, stored_at))
        {
            leaf = element;
            steps.push(step);
            continue;
        }
        let (owner, fields) = match in_variant.take() {
            Some(fields) => fields,
            None => match leaf.get_in_line(bundle) {
                Ok(TypeOwned::Struct(s)) => match &s.fields {
                    FieldsOwned::Named(fields) => (s.crate_idx, fields.clone()),
                    _ => return Err(FieldError::NoField),
                },
                Ok(TypeOwned::Enum(e)) => {
                    let variant = e.variants.iter().find(|v| v.ident == name).ok_or(FieldError::NoField)?;
                    let into = match &variant.fields {
                        FieldsOwned::Unnamed(one) if one.len() == 1 => one.first(),
                        FieldsOwned::Named(fields) => {
                            in_variant = Some((e.crate_idx, fields.clone()));
                            None
                        }
                        _ => return Err(FieldError::NoField),
                    };
                    steps.push(Step::Variant {
                        name: name.to_owned(),
                        into: into.is_some(),
                        held: into.is_none_or(|f| held(e.crate_idx, f)),
                    });
                    if let Some(ty) = into.map(|f| f.ty.clone()) {
                        leaf = ty;
                    }
                    continue;
                }
                _ => return Err(FieldError::NoField),
            },
        };
        let found = fields.iter().find(|f| !f.is_flag() && f.ident.as_deref() == Some(name));
        let Some(found) = found else {
            let list = named::list_in(&fields, bundle).ok_or(FieldError::NoField)?;
            let ident = list.ident.clone().ok_or(FieldError::NoField)?;
            steps.push(Step::Field { name: ident, held: held(owner, list) });
            steps.push(Step::Named { name: from_here.to_owned() });
            return Ok((list.ty.clone(), steps));
        };
        leaf = found.ty.clone();
        steps.push(Step::Field { name: name.to_owned(), held: held(owner, found) });
    }
    into_some(&mut leaf, &mut steps);
    if in_variant.is_some() || !ends.may_be(&leaf, bundle) {
        return Err(FieldError::NoField);
    }
    Ok((leaf, steps))
}

#[cfg(test)]
mod tests;
