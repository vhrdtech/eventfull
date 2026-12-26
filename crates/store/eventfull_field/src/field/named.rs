//! A list of named values in an item: the fields of a type whose producer names them as it runs, such as a script.
//!
//! The list is a named field of a struct. Each of its elements is a struct of a text `name` and a `value`; the value is a
//! number, a bool, or an enum whose variants hold one: alone, or as their field `value`.

use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};

use super::{Leaf, Reading, field_named};

/// The field of an element that names it.
const NAME: &str = "name";
/// The field of an element, and of a variant of its value, that holds the value.
const VALUE: &str = "value";

/// The first of `fields` that is a list of named values.
pub(super) fn list_in<'f>(fields: &'f [FieldOwned], bundle: &ApiBundleOwned) -> Option<&'f FieldOwned> {
    fields.iter().find(|field| !field.is_flag() && is_list(&field.ty, bundle))
}

/// Whether `ty` is a list of named values.
fn is_list(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    let element = match ty {
        TypeOwned::MaxLen { ty, .. } => return is_list(ty, bundle),
        TypeOwned::Vec(element) => element,
        _ => return false,
    };
    let Ok(TypeOwned::Struct(element)) = element.get_in_line(bundle) else {
        return false;
    };
    let FieldsOwned::Named(fields) = &element.fields else {
        return false;
    };
    let field = |name: &str| fields.iter().find(|field| !field.is_flag() && field.ident.as_deref() == Some(name));
    field(NAME).is_some_and(|name| is_text(&name.ty)) && field(VALUE).is_some_and(|value| may_hold_number(&value.ty, bundle))
}

fn is_text(ty: &TypeOwned) -> bool {
    match ty {
        TypeOwned::MaxLen { ty, .. } => is_text(ty),
        ty => matches!(ty, TypeOwned::String),
    }
}

/// Whether a value of `ty` is a number or a bool, or may hold one in a variant.
fn may_hold_number(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    let is_number = |ty: &TypeOwned| matches!(Leaf::of(ty.clone(), bundle), Leaf::Number | Leaf::Bool);
    let Ok(TypeOwned::Enum(value)) = ty.get_in_line(bundle) else {
        return is_number(ty);
    };
    value.variants.iter().any(|variant| match &variant.fields {
        FieldsOwned::Unnamed(one) => one.len() == 1 && one.first().is_some_and(|field| is_number(&field.ty)),
        FieldsOwned::Named(fields) => fields.iter().any(|field| field.ident.as_deref() == Some(VALUE) && is_number(&field.ty)),
        FieldsOwned::Unit => false,
    })
}

/// The number of the first value called `name` in `list`. An item without one holds no such field, nor does one whose
/// value is no number: a text.
pub(super) fn read(list: &ValueOwned, name: &str) -> Reading {
    if !matches!(list, ValueOwned::Vec(_)) {
        return Reading::Unread;
    }
    find(list, name).and_then(number).map_or(Reading::Absent, Reading::Number)
}

/// The first value called `name` in `list`.
pub(super) fn find<'v>(list: &'v ValueOwned, name: &str) -> Option<&'v ValueOwned> {
    let ValueOwned::Vec(elements) = list else { return None };
    elements.iter().find_map(|element| {
        let ValueOwned::Struct { fields } = element else { return None };
        let is_it = matches!(field_named(fields, NAME), Some(ValueOwned::String(called)) if called == name);
        is_it.then(|| field_named(fields, VALUE)).flatten()
    })
}

/// What `value` is, or its variant holds.
pub(super) fn held(value: &ValueOwned) -> Option<&ValueOwned> {
    match value {
        ValueOwned::Enum { fields: FieldsValueOwned::Unnamed(one), .. } => one.first(),
        ValueOwned::Enum { fields, .. } => field_named(fields, VALUE),
        value => Some(value),
    }
}

/// The number `value` is, or its variant holds.
fn number(value: &ValueOwned) -> Option<f64> {
    match held(value)? {
        ValueOwned::Numeric(number) => Some(number.to_f64()),
        ValueOwned::Bool(is) => Some(f64::from(u8::from(*is))),
        _ => None,
    }
}
