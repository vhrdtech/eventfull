//! A field of a track's items: an item decoded from its type's API bundle by `ww_self`, a number read at the field's
//! path.

use std::collections::BTreeMap;
use std::sync::Arc;

use shrink_wrap::UNib32;
use ww_self::signature::Resolve;
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::known::{StoredAt, known_type};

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
    /// A name of the path is no field of the struct or the variant before it, and no variant of the enum before it; or
    /// the path ends at an enum, at a variant of named fields, of several unnamed ones or of none.
    NoField,
    /// The bundle leaves out a definition the item needs, known from another crate's API snapshot, and the resolver
    /// did not put it back: `exact_units`' `Fixed` for a quantity field.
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
    /// The field's type
    leaf: TypeOwned,
    steps: Vec<Step>,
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
    /// The value of the option at hand: an item without one holds no such field.
    Some,
}

/// What an item holds at a field's path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    /// The field's number; a quantity in its unit without a prefix; 1 for a true bool, 0 for a false one.
    Number(f64),
    /// The item is of another variant of an enum on the path, has none of an option's value there, or is of an older revision of its type that may lack the
    /// field: it holds no such field, as far as the file tells.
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
    /// An option stands for the value it may hold.
    pub fn new(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        Self::among(def, bundles, (&eventfull_core::SNAPSHOT_API_HASH, eventfull_core::SNAPSHOT_BUNDLE), path, resolve)
    }

    /// [Self::new] with `known`, a bundle at hand and its hash, in place of `eventfull_core`'s.
    fn among(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        known: (&[u8], &[u8]),
        path: &str,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        let (ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. }) = &def.items else {
            return Err(FieldError::Untyped);
        };
        let exact = bundles.get(&ty.bundle).map(|b| &**b).or_else(|| (ty.bundle == known.0).then_some(known.1));
        let mut bundle = ww_self::snapshot::decode(exact.unwrap_or(known.1)).map_err(|e| FieldError::Bundle(e.into()))?;
        // those left out are checked below: only the item's own need them
        let _left = ww_self::inline::inline_skipped(&mut bundle, resolve);
        // a field of a generic type (Fixed<Ratio, One, f32>) decodes once its uses are instantiated
        ww_self::generics::prepare(&mut bundle).map_err(|e| FieldError::Bundle(e.into()))?;
        let (index, stored_at) = match exact {
            Some(_) => (ww_self::inline::find_type(&bundle, &ty.krate, &ty.path).ok_or(FieldError::NoType)?, None),
            None => known_type(&bundle, ty).map(|(i, at)| (i, Some(at))).ok_or(FieldError::NoBundle)?,
        };
        let root = TypeOwned::OutOfLine { type_idx: UNib32(index) };
        let (leaf, steps) = walk(&bundle, &root, path, stored_at)?;
        if let Some(skipped) = ww_self::inline::skipped_reached(&root, &bundle) {
            return Err(FieldError::Skipped(skipped.to_string()));
        }
        Ok(Self { bundle, root, leaf, steps })
    }

    /// What the item `payload` holds at the field's path.
    pub fn read(&self, payload: &[u8]) -> Reading {
        let Ok(value) = ValueOwned::des_shrink_wrap_dyn(payload, &self.root, &self.bundle) else {
            return Reading::Unread;
        };
        let mut at = &value;
        for step in &self.steps {
            let next = match (step, at) {
                (Step::Some, ValueOwned::Option(None))
                | (Step::Field { held: false, .. }, ValueOwned::Struct { .. } | ValueOwned::Enum { .. }) => return Reading::Absent,
                (Step::Field { name, .. }, ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. }) => named(fields, name),
                (Step::Variant { name, .. }, ValueOwned::Enum { variant, .. }) if variant != name => return Reading::Absent,
                (Step::Variant { held: false, .. }, ValueOwned::Enum { .. }) => return Reading::Absent,
                (Step::Variant { into: false, .. }, ValueOwned::Enum { .. }) => Some(at),
                (Step::Some, ValueOwned::Option(Some(one))) => Some(&**one),
                (Step::Variant { into: true, .. }, ValueOwned::Enum { fields: FieldsValueOwned::Unnamed(one), .. }) => one.first(),
                _ => None,
            };
            let Some(next) = next else { return Reading::Unread };
            at = next;
        }
        let number = match at {
            ValueOwned::Numeric(n) => Some(n.to_f64()),
            ValueOwned::Bool(is) => Some(f64::from(u8::from(*is))),
            v => self
                .leaf
                .get_in_line(&self.bundle)
                .ok()
                .and_then(|ty| ww_quantity::DynQuantity::from_value(v, ty, &self.bundle))
                .map(|q| q.to_f64()),
        };
        number.map_or(Reading::Unread, Reading::Number)
    }
}

/// The value of the field `name` of `fields`, when they are named.
fn named<'v>(fields: &'v FieldsValueOwned, name: &str) -> Option<&'v ValueOwned> {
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

/// The type at `path` from `root`, and the steps there; `stored_at`: the file's revision where `bundle` is not its own.
fn walk(bundle: &ApiBundleOwned, root: &TypeOwned, path: &str, stored_at: Option<StoredAt>) -> Result<(TypeOwned, Vec<Step>), FieldError> {
    let mut leaf = root.clone();
    // the named fields of a variant just stepped into, which the next name picks from
    let mut in_variant: Option<(UNib32, Vec<FieldOwned>)> = None;
    let held = |owner, def: &FieldOwned| stored_at.is_none_or(|at| at.holds(owner, def));
    let mut steps = Vec::new();
    for name in path.split('.') {
        into_some(&mut leaf, &mut steps);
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
        let found = found.ok_or(FieldError::NoField)?;
        leaf = found.ty.clone();
        steps.push(Step::Field { name: name.to_owned(), held: held(owner, found) });
    }
    into_some(&mut leaf, &mut steps);
    if in_variant.is_some() || matches!(leaf.get_in_line(bundle), Ok(TypeOwned::Enum(_))) {
        return Err(FieldError::NoField);
    }
    Ok((leaf, steps))
}

#[cfg(test)]
mod tests;
