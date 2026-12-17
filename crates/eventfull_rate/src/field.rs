//! The filter's field: an item decoded from its type's API bundle by `ww_self`, a number read at the field's path.

use std::collections::BTreeMap;
use std::sync::Arc;

use ww_self::signature::Resolve;
use ww_self::{ApiBundleOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::settings::FilterOwned;

/// Why a filter's field is not read from the input's items.
#[derive(Debug)]
pub enum FieldError {
    /// The input's items name no type: no field to read.
    Untyped,
    /// Neither the input's run nor `eventfull_core` holds the bundle the item type names.
    NoBundle,
    /// The bundle did not decode.
    Bundle(Box<dyn std::error::Error + Send + Sync>),
    /// The bundle does not define the item type.
    NoType,
    /// The type has no field of a name of the path, or a name of it is not of a struct with named fields.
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

/// A filter over the items of one track: their type, the path to the field and the range it passes in.
pub(crate) struct Field {
    filter: FilterOwned,
    bundle: ApiBundleOwned,
    /// The item's type
    root: TypeOwned,
    /// The field's type
    leaf: TypeOwned,
}

impl Field {
    /// The field of `filter` in the items of track `def`, their type defined by the bundle `bundles` hold by its hash,
    /// or by `eventfull_core`'s own; the definitions it leaves out, known from other crates' snapshots, put back
    /// through `resolve`.
    pub(crate) fn new(
        def: &TrackDefOwned,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        filter: FilterOwned,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, FieldError> {
        let (ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. }) = &def.items else {
            return Err(FieldError::Untyped);
        };
        let bytes: &[u8] = match bundles.get(&ty.bundle) {
            Some(b) => b,
            None if ty.bundle == eventfull_core::SNAPSHOT_API_HASH => eventfull_core::SNAPSHOT_BUNDLE,
            None => return Err(FieldError::NoBundle),
        };
        let mut bundle = ww_self::snapshot::decode(bytes).map_err(|e| FieldError::Bundle(e.into()))?;
        // those left out are checked below: only the item's own need them
        let _left = ww_self::inline::inline_skipped(&mut bundle, resolve);
        // a field of a generic type (Fixed<Ratio, One, f32>) decodes once its uses are instantiated
        ww_self::generics::prepare(&mut bundle).map_err(|e| FieldError::Bundle(e.into()))?;
        let index = ww_self::inline::find_type(&bundle, &ty.krate, &ty.path).ok_or(FieldError::NoType)?;
        let root = TypeOwned::OutOfLine { type_idx: shrink_wrap::UNib32(index) };
        let mut leaf = root.clone();
        for name in filter.path() {
            let Ok(TypeOwned::Struct(s)) = leaf.get_in_line(&bundle) else {
                return Err(FieldError::NoField);
            };
            let FieldsOwned::Named(fields) = &s.fields else {
                return Err(FieldError::NoField);
            };
            let found = fields.iter().find(|f| !f.is_flag() && f.ident.as_deref() == Some(name));
            leaf = found.ok_or(FieldError::NoField)?.ty.clone();
        }
        if let Some(skipped) = ww_self::inline::skipped_reached(&root, &bundle) {
            return Err(FieldError::Skipped(skipped.to_string()));
        }
        Ok(Self { filter, bundle, root, leaf })
    }

    /// Whether the item `payload` passes: its field is a number in the filter's range. None when the payload does not
    /// decode or holds no number there.
    pub(crate) fn passes(&self, payload: &[u8]) -> Option<bool> {
        let value = ValueOwned::des_shrink_wrap_dyn(payload, &self.root, &self.bundle).ok()?;
        let mut at = &value;
        for name in self.filter.path() {
            let ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) } = at else {
                return None;
            };
            at = fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)?;
        }
        let x = match at {
            ValueOwned::Numeric(n) => n.to_f64(),
            v => {
                let ty = self.leaf.get_in_line(&self.bundle).ok()?;
                ww_quantity::DynQuantity::from_value(v, ty, &self.bundle)?.to_f64()
            }
        };
        Some(self.filter.passes(x))
    }
}
