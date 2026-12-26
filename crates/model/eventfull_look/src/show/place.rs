//! A value within an item, with its type: where the path of a field leads.

use ww_quantity::{DynCount, DynQuantity};
use ww_self::generics::MAX_DEPTH;
use ww_self::{ApiBundleOwned, FieldsOwned, FieldsValueOwned, NumericBaseType, TypeOwned, ValueOwned, enum_set};

/// A value and its type, None where the bundle does not tell it.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    pub(super) value: &'a ValueOwned,
    pub(super) ty: Option<&'a TypeOwned>,
    pub(super) bundle: &'a ApiBundleOwned,
}

/// The definition that `ty` stands for: out of line, through boxes and caps of a length.
pub(super) fn inline<'a>(ty: &'a TypeOwned, bundle: &'a ApiBundleOwned) -> Option<&'a TypeOwned> {
    let mut ty = ty.get_in_line(bundle).ok()?;
    for _ in 0..MAX_DEPTH {
        match ty {
            TypeOwned::Box(inner) | TypeOwned::MaxLen { ty: inner, .. } => ty = inner.get_in_line(bundle).ok()?,
            _ => return Some(ty),
        }
    }
    None
}

/// The type of the field `name` of `fields`: by its name, or by its place where the fields have none.
pub(super) fn field_type<'a>(fields: &'a FieldsOwned, name: &str) -> Option<&'a TypeOwned> {
    // a flag is a part of another field on the wire, not a field of the value
    match fields {
        FieldsOwned::Named(defs) => defs.iter().find(|def| !def.is_flag() && def.ident.as_deref() == Some(name)).map(|def| &def.ty),
        FieldsOwned::Unnamed(defs) => defs.iter().filter(|def| !def.is_flag()).nth(name.parse().ok()?).map(|def| &def.ty),
        FieldsOwned::Unit => None,
    }
}

impl<'a> Place<'a> {
    pub(super) fn new(value: &'a ValueOwned, ty: Option<&'a TypeOwned>, bundle: &'a ApiBundleOwned) -> Self {
        let ty = ty.and_then(|ty| inline(ty, bundle));
        Self { value, ty, bundle }
    }

    fn inner(self, value: &'a ValueOwned, ty: Option<&'a TypeOwned>) -> Self {
        Self::new(value, ty, self.bundle)
    }

    /// The value as a quantity, where its type is one: a number with its unit.
    pub(super) fn quantity(self) -> Option<DynQuantity> {
        let ty = self.ty.filter(|ty| matches!(ty, TypeOwned::Struct(_)))?;
        if matches!(self.value, ValueOwned::Opaque(_)) {
            return None;
        }
        DynQuantity::from_value(self.value, ty, self.bundle)
    }

    /// The value as an index or a sequence number, where its type is one.
    pub(super) fn count(self) -> Option<DynCount> {
        let ty = self.ty.filter(|ty| matches!(ty, TypeOwned::Struct(_)))?;
        if matches!(self.value, ValueOwned::Opaque(_)) {
            return None;
        }
        DynCount::from_value(self.value, ty, self.bundle)
    }

    /// The value in an option that has one and in a result that is right. None where it is absent.
    fn present(self) -> Option<Self> {
        let mut at = self;
        loop {
            at = match (at.value, at.ty) {
                (ValueOwned::Option(None), _) => return None,
                (ValueOwned::Option(Some(value)), Some(TypeOwned::Option { some_ty })) => at.inner(value, Some(some_ty)),
                (ValueOwned::Result(Ok(value)), Some(TypeOwned::Result { ok_ty, .. })) => at.inner(value, Some(ok_ty)),
                (ValueOwned::Option(Some(value)) | ValueOwned::Result(Ok(value)), _) => at.inner(value, None),
                _ => return Some(at),
            }
        }
    }

    /// The value in a struct of one field without a name, which only gives it a type. A quantity is none of these.
    fn wrapped(self) -> Option<Self> {
        let ValueOwned::Struct { fields: FieldsValueOwned::Unnamed(values) } = self.value else {
            return None;
        };
        let [value] = values.as_slice() else {
            return None;
        };
        if self.quantity().is_some() || self.count().is_some() {
            return None;
        }
        Some(self.inner(value, self.fields(None).and_then(|fields| field_type(fields, "0"))))
    }

    /// The value itself, out of options, results and structs that only give it a type. None where it is absent.
    pub(super) fn open(self) -> Option<Self> {
        let mut at = self.present()?;
        while let Some(inner) = at.wrapped() {
            at = inner.present()?;
        }
        Some(at)
    }

    /// The definitions of the fields of a struct, or of `variant` of an enum.
    fn fields(self, variant: Option<&str>) -> Option<&'a FieldsOwned> {
        match (self.ty?, variant) {
            (TypeOwned::Struct(def), None) => Some(&def.fields),
            (TypeOwned::Enum(def), Some(name)) => def.variants.iter().find(|v| v.ident == name).map(|v| &v.fields),
            _ => None,
        }
    }

    /// The field or the element `name` of the value. None where the value has none.
    fn step(self, name: &str) -> Option<Self> {
        let mut at = self.present()?;
        // the one field of a wrapping struct is its field 0, any other name is looked for in it
        while name != "0"
            && let Some(inner) = at.wrapped()
        {
            at = inner.present()?;
        }
        if at.quantity().is_some() || at.count().is_some() {
            return None;
        }
        if let Some(values) = at.elements() {
            let nth: usize = name.parse().ok()?;
            return Some(at.inner(values.get(nth)?, at.element_type(nth)));
        }
        at.children().into_iter().find(|(own, _)| own == name).map(|(_, child)| child)
    }

    /// Where `path` leads, out of options and wrapping structs. None where there is nothing.
    pub(super) fn at(self, path: &[String]) -> Option<Self> {
        path.iter().try_fold(self, |at, name| at.step(name))?.open()
    }

    /// The fields of a struct or a variant with their names, a place where they have none. Nothing for another value.
    pub(super) fn children(self) -> Vec<(String, Self)> {
        let (variant, fields) = match self.value {
            ValueOwned::Struct { fields } => (None, fields),
            ValueOwned::Enum { variant, fields } => (Some(variant.as_str()), fields),
            _ => return Vec::new(),
        };
        let defs = self.fields(variant);
        let child = |name: String, value| {
            let ty = defs.and_then(|defs| field_type(defs, &name));
            (name, self.inner(value, ty))
        };
        match fields {
            FieldsValueOwned::Named(fields) => fields.iter().map(|(name, value)| child(name.clone(), value)).collect(),
            FieldsValueOwned::Unnamed(values) => values.iter().enumerate().map(|(k, value)| child(k.to_string(), value)).collect(),
            FieldsValueOwned::Unit => Vec::new(),
        }
    }

    /// The elements of a list, an array or a tuple.
    pub(super) fn elements(self) -> Option<&'a [ValueOwned]> {
        match self.value {
            ValueOwned::Vec(values) | ValueOwned::Array(values) | ValueOwned::Tuple(values) => Some(values),
            _ => None,
        }
    }

    fn element_type(self, nth: usize) -> Option<&'a TypeOwned> {
        match self.ty? {
            TypeOwned::Vec(ty) | TypeOwned::Series(ty) | TypeOwned::Array { ty, .. } => Some(ty),
            TypeOwned::Tuple(types) => types.get(nth),
            _ => None,
        }
    }

    /// The first `most` elements of a list, an array or a tuple.
    pub(super) fn element_places(self, most: usize) -> impl Iterator<Item = Self> {
        let values = self.elements().unwrap_or_default();
        values.iter().take(most).enumerate().map(move |(k, value)| self.inner(value, self.element_type(k)))
    }

    /// The error of a result that is one.
    pub(super) fn failure(self) -> Option<Self> {
        let ValueOwned::Result(Err(value)) = self.value else {
            return None;
        };
        let ty = match self.ty {
            Some(TypeOwned::Result { err_ty, .. }) => Some(&**err_ty),
            _ => None,
        };
        Some(self.inner(value, ty))
    }

    /// The bytes of a value that is a run of them.
    pub(super) fn bytes(self) -> Option<Vec<u8>> {
        let values = match self.value {
            ValueOwned::Raw(bytes) => return Some(bytes.clone()),
            ValueOwned::Vec(values) | ValueOwned::Array(values) => values,
            _ => return None,
        };
        if values.is_empty() {
            let of_bytes = self.ty.is_some_and(|ty| ty.is_byte_slice(self.bundle).unwrap_or(false));
            return of_bytes.then(Vec::new);
        }
        let byte = |value: &ValueOwned| match value {
            // the type is asked of a number that has one: UN and IN are no whole numbers yet
            ValueOwned::Numeric(n) => n.to_i128().filter(|_| n.ty() == NumericBaseType::U8).and_then(|n| u8::try_from(n).ok()),
            _ => None,
        };
        values.iter().map(byte).collect()
    }

    /// The names of the variants in a set, one that the enum lacks as `<unknown 7>`. None where the enum is not known.
    pub(super) fn set_names(self) -> Option<Vec<String>> {
        let (ValueOwned::EnumSet(mask), Some(TypeOwned::EnumSet(item))) = (self.value, self.ty) else {
            return None;
        };
        let variants = enum_set::enum_set_variants(item, self.bundle).ok()?;
        let (names, unknown) = enum_set::enum_set_names(&variants, *mask);
        let unknown = enum_set::unknown_bits(unknown).map(enum_set::unknown_bit_name);
        Some(names.into_iter().map(str::to_owned).chain(unknown).collect())
    }

    /// Whether the value, as a class or a severity names it, is `text`: a variant, `true`, `7`, a text. A set is each of
    /// its variants, a quantity its number in its unit, a result that is wrong `Err`.
    pub(super) fn is(self, text: &str) -> bool {
        if let Some(q) = self.quantity() {
            return is_number((None, q.to_f64()), is_single(q.value.is_float(), || q.value.ty()), text);
        }
        if let Some(count) = self.count() {
            return is_number((count.value.to_i128(), count.value.to_f64()), false, text);
        }
        match self.value {
            ValueOwned::Bool(on) => text == if *on { "true" } else { "false" },
            ValueOwned::Numeric(n) => is_number((n.to_i128(), n.to_f64()), is_single(n.is_float(), || n.ty()), text),
            ValueOwned::String(own) => own == text,
            ValueOwned::Char(own) => text.chars().eq([*own]),
            ValueOwned::Enum { variant, .. } => variant == text,
            ValueOwned::EnumSet(_) => self.set_names().is_some_and(|names| names.iter().any(|name| name == text)),
            ValueOwned::Result(Err(_)) => text == "Err",
            _ => false,
        }
    }
}

/// Whether a number is stored in an f32. Its type is asked of a float only: that of some others is not known.
fn is_single(is_float: bool, ty: impl FnOnce() -> NumericBaseType) -> bool {
    is_float && ty() == NumericBaseType::F32
}

/// Whether `text` is this number. One stored in an f32 is compared as an f32: 0.1 has other digits there.
fn is_number((whole, number): (Option<i128>, f64), is_single: bool, text: &str) -> bool {
    match (whole, text.parse::<i128>()) {
        (Some(own), Ok(asked)) => own == asked,
        _ if is_single => text.parse::<f32>().is_ok_and(|asked| asked == number as f32),
        _ => text.parse::<f64>().is_ok_and(|asked| asked == number),
    }
}
