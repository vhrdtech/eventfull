//! Numbers of `exact_units`: their units, and those whose definition a file keeps by name alone, as every file of a
//! crate that uses them does.

use exact_units::{Magnitude, Prefix};
use shrink_wrap::{ElementSize, UNib32};
use ww_quantity::{DimOwned, DynPrefix, DynUnit};
use ww_self::{
    ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, GenericArgOwned, GenericParamKindOwned, GenericParamOwned,
    ItemStructExtraOwned, ItemStructOwned, TypeLocationOwned, TypeOwned, ValueOwned,
};
use ww_tape::TypeRefOwned;

/// The crate whose numbers are read by name where the file keeps no definition of them.
const UNITS_CRATE: &str = "exact_units";

/// The module the definitions of [define_by_name] stand in: `ww_self` checks one at the crate's root against its
/// bounds, which the bundle leaves out too.
const BY_NAME: &str = "by_name";

/// The bytes of a unit's name read at most.
const NAME_BYTES_MAX: usize = 512;

/// The unit a field's numbers are in, without a prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldUnit {
    /// Its symbol, never empty: `V`, `K·s`.
    pub symbol: String,
    /// The kind of quantity it is of; None where it is not known.
    pub kind: Option<DimOwned>,
}

impl FieldUnit {
    /// `unit` for a reader; None for a plain ratio.
    fn of(unit: DynUnit) -> Option<Self> {
        let unit = without_ratios(unit);
        let symbol = unit.named_symbol()?;
        Some(Self { symbol, kind: unit.dim() })
    }
}

/// What a type of `exact_units` or `ww_si` holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Quantity {
    /// `ww_quantity` reads it, in this unit.
    Defined(Option<FieldUnit>),
    /// The number stored, times this, is in this unit.
    Scaled(Box<Magnitude>, Option<FieldUnit>),
}

/// `ty` as a number with a unit, or as a count; None for any other type, or where its unit or scale is not known.
pub(crate) fn quantity_of(ty: &TypeOwned, bundle: &ApiBundleOwned) -> Option<Quantity> {
    if let Some((origin, _)) = ww_quantity::point_of(ty, bundle) {
        // a point's numbers count from its origin, 0 °C, so they have no kind to scale by
        let unit = (!origin.symbol.is_empty()).then(|| FieldUnit { symbol: origin.symbol.clone(), kind: None });
        return Some(Quantity::Defined(unit));
    }
    let fixed = ww_quantity::fixed_of(ty, bundle).or_else(|| ww_quantity::coded_of(ty, bundle).map(|c| c.linear));
    if let Some(fixed) = fixed {
        let unit = match fixed.unit {
            DynUnit::Unknown { name, .. } => named_unit(&name),
            unit => Some(unit),
        };
        return Some(Quantity::Defined(unit.and_then(FieldUnit::of)));
    }
    if let Some(unit) = ww_quantity::unit_of(ty, bundle) {
        return Some(Quantity::Defined(FieldUnit::of(unit)));
    }
    let (ident, args) = by_name(ty, bundle)?;
    if ident != "Fixed" {
        return Some(Quantity::Scaled(Magnitude::ONE.into(), None));
    }
    let mut names = args.iter().map(|arg| match arg {
        GenericArgOwned::Type(ty) => ty.human_name_bounded(false, bundle, &[], NAME_BYTES_MAX).ok(),
        _ => None,
    });
    let unit = names.next()??;
    let scale = named_prefix(&names.next()??)?.magnitude()?;
    Some(Quantity::Scaled(scale.into(), named_unit(&unit).and_then(FieldUnit::of)))
}

/// Whether `ty` only counts items: an `Index`, `IndexFrom1` or `Seq` of `exact_units`, a place or a running number. Its
/// value says which item it is, nothing that was measured.
pub fn is_counter(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    ww_quantity::count_of(ty, bundle).is_some() || by_name(ty, bundle).is_some_and(|(ident, _)| ident != "Fixed")
}

/// The number the counter `value` of type `ty` holds; None where `ty` is none ([is_counter]).
pub fn counter_in(value: &ValueOwned, ty: &TypeOwned, bundle: &ApiBundleOwned) -> Option<f64> {
    is_counter(ty, bundle).then(|| number_in(value))?
}

/// The name and arguments of `ty`, where [define_by_name] defined it.
fn by_name<'b>(ty: &'b TypeOwned, bundle: &'b ApiBundleOwned) -> Option<(&'b str, &'b [GenericArgOwned])> {
    let TypeOwned::Struct(concrete) = ty.get_in_line(bundle).ok()? else {
        return None;
    };
    let from = concrete.instance_of.as_ref()?;
    let Some(TypeLocationOwned::InLine { ty: TypeOwned::Struct(generic), .. }) = bundle.types.get(from.type_idx.0 as usize) else {
        return None;
    };
    let by_name =
        generic.path.as_deref().is_some_and(|path| path == [BY_NAME]) && bundle.crate_name(generic.crate_idx.0).ok()? == UNITS_CRATE;
    by_name.then_some((generic.ident.as_str(), from.args.as_slice()))
}

/// The number a transparent type holds as its one field.
pub(crate) fn number_in(value: &ValueOwned) -> Option<f64> {
    let ValueOwned::Struct { fields } = value else { return None };
    let one = match fields {
        FieldsValueOwned::Named(fields) => fields.first().map(|(_, v)| v),
        FieldsValueOwned::Unnamed(fields) => fields.first(),
        FieldsValueOwned::Unit => None,
    };
    match one? {
        ValueOwned::Numeric(n) => Some(n.to_f64()),
        _ => None,
    }
}

/// Defines the numbers of `exact_units` that `bundle` keeps by name alone: each is stored as its number.
pub(crate) fn define_by_name(bundle: &mut ApiBundleOwned) {
    for at in 0..bundle.types.len() {
        let Some(TypeLocationOwned::SkippedFullVersion { crate_idx, type_name, .. }) = bundle.types.get(at) else {
            continue;
        };
        let crate_idx = *crate_idx;
        // the parameters, and which of them is the number stored
        let (params, stored): (&[&str], u32) = match type_name.as_str() {
            "Fixed" => (&["U", "P", "T", "B"], 2),
            "Index" | "IndexFrom1" => (&["Of", "T", "B"], 1),
            "Seq" => (&["Of", "T"], 1),
            _ => continue,
        };
        if !bundle.crate_name(crate_idx.0).is_ok_and(|name| name == UNITS_CRATE) {
            continue;
        }
        let ty = TypeOwned::Struct(transparent(type_name.clone(), crate_idx, (params, stored)));
        if let Some(location) = bundle.types.get_mut(at) {
            *location = TypeLocationOwned::InLine { ty, crate_idx };
        }
    }
}

/// The struct `ident` of one field, its parameter number `stored` of `params`.
fn transparent(ident: String, crate_idx: UNib32, (params, stored): (&[&str], u32)) -> ItemStructOwned {
    let field = FieldOwned {
        ident: Some("value".into()),
        default: None,
        since: None,
        ty: TypeOwned::Param(UNib32(stored)),
        docs: Vec::new(),
        slot: None,
        series_opaque: false,
    };
    let param = |name: &&str| GenericParamOwned { ident: (*name).to_owned(), kind: GenericParamKindOwned::Type };
    ItemStructOwned {
        size: ElementSize::UnsizedFinalStructure,
        crate_idx,
        docs: Vec::new(),
        ident,
        generics: params.iter().map(param).collect(),
        fields: FieldsOwned::Named(vec![field]),
        sparse: false,
        path: Some(vec![BY_NAME.to_owned()]),
        instance_of: None,
        extra: Some(ItemStructExtraOwned { transparent: true, marker: None }.into()),
    }
}

/// The symbol of the unit `ty` names, `dB` for `units::Decibel`; the last name of its path where it is no unit known by
/// name, which is how files of before AX-41 give the symbol itself.
pub fn unit_symbol(ty: &TypeRefOwned) -> String {
    let known = named_unit(&ty.path).and_then(|unit| unit.named_symbol());
    known.unwrap_or_else(|| ty.path.rsplit("::").next().unwrap_or(&ty.path).to_owned())
}

/// The unit a marker's name says: `units::Times<units::Ratio, units::Second>`.
pub fn named_unit(name: &str) -> Option<DynUnit> {
    DynUnit::from_name(&name.replace("units::", "")).ok()
}

/// The prefix a scale's name says: `prefix::Milli`; `prefix::One` is none.
pub fn named_prefix(name: &str) -> Option<DynPrefix> {
    match name.strip_prefix("prefix::").unwrap_or(name) {
        "One" => Some(DynPrefix::UNIT),
        name => Prefix::ALL.into_iter().find(|prefix| prefix.name() == name).map(DynPrefix::Si),
    }
}

/// `unit` without the factors that have no symbol: a ratio times a second is a second.
pub fn without_ratios(unit: DynUnit) -> DynUnit {
    match unit {
        DynUnit::Times(a, b) => {
            let (a, b) = (without_ratios(*a), without_ratios(*b));
            match (a.symbol().is_empty(), b.symbol().is_empty()) {
                (true, _) => b,
                (_, true) => a,
                _ => DynUnit::Times(a.into(), b.into()),
            }
        }
        DynUnit::Per(a, b) => {
            let (a, b) = (without_ratios(*a), without_ratios(*b));
            if b.symbol().is_empty() {
                a
            } else {
                DynUnit::Per(a.into(), b.into())
            }
        }
        unit => unit,
    }
}

#[cfg(test)]
mod tests {
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;

    #[test]
    fn a_unit_is_shown_by_its_symbol_however_the_file_names_it() {
        let symbol = |path: &str| {
            unit_symbol(&TypeRefOwned {
                bundle: Vec::new(),
                krate: FullVersionOwned::new(UNITS_CRATE.into(), VersionOwned::new(0, 2, 0)),
                path: path.into(),
                wire: None,
            })
        };
        assert_eq!([symbol("units::Decibel"), symbol("dB")], ["dB", "dB"]);
        assert_eq!([symbol("units::Hertz"), symbol("Hz")], ["Hz", "Hz"]);
        assert_eq!(symbol("units::Parrot"), "Parrot");
    }
}
