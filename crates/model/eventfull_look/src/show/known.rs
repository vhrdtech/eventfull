//! What the type of the items has, asked before any item is there.

use std::collections::{BTreeSet, HashSet};

use ww_self::visit::{self, Visit};
use ww_self::{ApiBundleOwned, FieldsOwned, ItemEnumOwned, ItemStructOwned, TypeOwned};

use super::place::{field_type, inline};

/// Whether some item of type `ty` has a field at `path`: of any variant, and any place in a list.
pub(super) fn has(ty: &TypeOwned, path: &[String], bundle: &ApiBundleOwned) -> bool {
    let mut at = vec![ty];
    for name in path {
        at = step(at, name, bundle);
    }
    !at.is_empty()
}

/// The path under which the fields of an item of type `ty` are listed, for the field at `path`: without the steps into a
/// struct that only gives its one field a type. `tag.0` is listed as `tag`.
pub(super) fn listed(ty: &TypeOwned, path: &[String], bundle: &ApiBundleOwned) -> String {
    let mut at = vec![ty];
    let mut kept = Vec::new();
    for name in path {
        if name != "0" || at.is_empty() || !at.iter().all(|ty| is_wrapper(ty, bundle)) {
            kept.push(name.as_str());
        }
        at = step(at, name, bundle);
    }
    kept.join(".")
}

/// Whether values of `ty` are structs of one field without a name, also in options and results.
fn is_wrapper(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    let mut at = inline(ty, bundle);
    while let Some(TypeOwned::Option { some_ty: inner } | TypeOwned::Result { ok_ty: inner, .. }) = at {
        at = inline(inner, bundle);
    }
    let Some(ty) = at else {
        return false;
    };
    match ty {
        TypeOwned::Struct(def) => wrapped(&def.fields).is_some() && !is_one_value(ty, bundle),
        _ => false,
    }
}

/// The type of the one field without a name, where `fields` are no more than it.
fn wrapped(fields: &FieldsOwned) -> Option<&TypeOwned> {
    match fields {
        FieldsOwned::Unnamed(_) if field_type(fields, "1").is_none() => field_type(fields, "0"),
        _ => None,
    }
}

/// The types that the field or the element `name` has in values of the types `from`, each once.
fn step<'a>(from: Vec<&'a TypeOwned>, name: &str, bundle: &'a ApiBundleOwned) -> Vec<&'a TypeOwned> {
    let mut found = Once::default();
    let mut seen = Once::default();
    let mut left = from;
    while let Some(ty) = left.pop() {
        let Some(ty) = inline(ty, bundle) else {
            continue;
        };
        if !seen.add(ty) {
            continue;
        }
        match ty {
            TypeOwned::Option { some_ty: inner } | TypeOwned::Result { ok_ty: inner, .. } => left.push(inner),
            TypeOwned::Struct(_) if is_one_value(ty, bundle) => {}
            TypeOwned::Struct(def) => {
                if let Some(ty) = field_type(&def.fields, name) {
                    found.add(ty);
                } else if let Some(only) = wrapped(&def.fields) {
                    left.push(only);
                }
            }
            TypeOwned::Enum(def) => {
                for ty in def.variants.iter().filter_map(|variant| field_type(&variant.fields, name)) {
                    found.add(ty);
                }
            }
            TypeOwned::Vec(ty) | TypeOwned::Series(ty) | TypeOwned::Array { ty, .. } if name.parse::<usize>().is_ok() => {
                found.add(ty);
            }
            TypeOwned::Tuple(types) => {
                if let Some(ty) = name.parse::<usize>().ok().and_then(|nth| types.get(nth)) {
                    found.add(ty);
                }
            }
            _ => {}
        }
    }
    found.types
}

/// Whether `ty` is a quantity, a code of one or an index: one value, whatever fields it is made of.
fn is_one_value(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    ww_quantity::is_quantity(ty, bundle) || ww_quantity::coded_of(ty, bundle).is_some() || ww_quantity::count_of(ty, bundle).is_some()
}

/// Types in the order they came, each definition once: a type that holds itself ends.
#[derive(Default)]
struct Once<'a> {
    types: Vec<&'a TypeOwned>,
    seen: HashSet<*const TypeOwned>,
}

impl<'a> Once<'a> {
    fn add(&mut self, ty: &'a TypeOwned) -> bool {
        let new = self.seen.insert(std::ptr::from_ref(ty));
        if new {
            self.types.push(ty);
        }
        new
    }
}

/// Whether values of `ty` reach a use of a generic type whose arguments are not filled in yet.
pub(super) fn has_generic_use(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    let mut uses = Uses::default();
    uses.visit_type(ty);
    while let Some(idx) = uses.left.pop() {
        if let Ok((ty, _)) = bundle.get_ty(idx) {
            uses.visit_type(ty);
        }
    }
    uses.generic
}

/// What a type refers to.
#[derive(Default)]
struct Uses {
    generic: bool,
    seen: BTreeSet<u32>,
    left: Vec<u32>,
}

impl<'ast> Visit<'ast> for Uses {
    fn visit_type(&mut self, node: &'ast TypeOwned) {
        match node {
            TypeOwned::Instance { .. } => self.generic = true,
            TypeOwned::OutOfLine { type_idx } => {
                if self.seen.insert(type_idx.0) {
                    self.left.push(type_idx.0);
                }
            }
            node => visit::visit_type(self, node),
        }
    }

    // only what its values hold: what an instance was made from stays generic when its arguments are filled in
    fn visit_item_struct(&mut self, node: &'ast ItemStructOwned) {
        self.visit_fields(&node.fields);
    }

    fn visit_item_enum(&mut self, node: &'ast ItemEnumOwned) {
        for variant in &node.variants {
            self.visit_fields(&variant.fields);
        }
    }
}
