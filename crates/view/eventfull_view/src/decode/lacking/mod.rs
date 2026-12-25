//! The fields an item of an older revision may lack, taken out of its decoded value: the decoder puts a zero there,
//! which a lane would show as stored.

use eventfull_field::StoredAt;
use shrink_wrap::UNib32;
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};

/// Takes every field `stored_at` can't tell to be stored out of `value`, of type `ty` of `bundle`, at any depth.
///
/// Unnamed fields are told apart by position, so those after a lacking one go too.
pub(super) fn leave_out_lacking(value: &mut ValueOwned, ty: &TypeOwned, bundle: &ApiBundleOwned, stored_at: StoredAt) {
    let mut left = vec![(value, ty)];
    while let Some((value, ty)) = left.pop() {
        let Ok(ty) = ty.get_in_line(bundle) else { continue };
        match (value, ty) {
            (value, TypeOwned::Box(inner) | TypeOwned::MaxLen { ty: inner, .. }) => left.push((value, inner)),
            (ValueOwned::Struct { fields }, TypeOwned::Struct(s)) => keep_held(fields, (s.crate_idx, &s.fields), stored_at, &mut left),
            (ValueOwned::Enum { variant, fields }, TypeOwned::Enum(e)) => {
                if let Some(def) = e.variants.iter().find(|v| v.ident == *variant) {
                    keep_held(fields, (e.crate_idx, &def.fields), stored_at, &mut left);
                }
            }
            (ValueOwned::Option(Some(inner)), TypeOwned::Option { some_ty }) => left.push((inner, some_ty)),
            (ValueOwned::Result(Ok(inner)), TypeOwned::Result { ok_ty: ty, .. })
            | (ValueOwned::Result(Err(inner)), TypeOwned::Result { err_ty: ty, .. }) => left.push((inner, ty)),
            (
                ValueOwned::Vec(items) | ValueOwned::Array(items),
                TypeOwned::Vec(ty) | TypeOwned::Series(ty) | TypeOwned::Array { ty, .. },
            ) => {
                left.extend(items.iter_mut().map(|v| (v, &**ty)));
            }
            (ValueOwned::Tuple(items), TypeOwned::Tuple(types)) => left.extend(items.iter_mut().zip(types)),
            _ => {}
        }
    }
}

/// Keeps the fields of `fields` that `stored_at` tells to be stored, by their definitions `defs` in a type of crate
/// `owner`, and adds those kept to `left`.
fn keep_held<'v>(
    fields: &'v mut FieldsValueOwned,
    (owner, defs): (UNib32, &'v FieldsOwned),
    stored_at: StoredAt,
    left: &mut Vec<(&'v mut ValueOwned, &'v TypeOwned)>,
) {
    let held = |def: &&FieldOwned| stored_at.holds(owner, def);
    match (fields, defs) {
        (FieldsValueOwned::Named(fields), FieldsOwned::Named(defs)) => {
            let def_of = |name: &str| defs.iter().find(|d| !d.is_flag() && d.ident.as_deref() == Some(name));
            fields.retain(|(name, _)| def_of(name).as_ref().is_none_or(held));
            left.extend(fields.iter_mut().filter_map(|(name, v)| Some((v, &def_of(name)?.ty))));
        }
        (FieldsValueOwned::Unnamed(fields), FieldsOwned::Unnamed(defs)) => {
            let defs = || defs.iter().filter(|d| !d.is_flag());
            fields.truncate(defs().take_while(held).count());
            left.extend(fields.iter_mut().zip(defs().map(|d| &d.ty)));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
