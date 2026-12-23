//! A stored type read by a definition at hand, where the bundle it names is not: the rule of
//! [reads_wire](eventfull_core::reads_wire) over API bundles, and the fields such a file may not hold.

use std::error::Error;

use eventfull_core::reads_wire;
use shrink_wrap::UNib32;
use ww_self::{ApiBundleOwned, FieldOwned, TypeLocationOwned, TypeOwned};
use ww_tape::{TypeRefOwned, WireVersion};
use ww_version::FullVersionOwned;

/// The index in `bundle` of the type a file names as `path` of crate `krate`.
///
/// A name without a module that no type at the crate's root has is the type of that name in any module, where there is
/// only one: a crate names a type it exports again at its root so.
pub fn find_stored(bundle: &ApiBundleOwned, krate: &FullVersionOwned, path: &str) -> Option<u32> {
    let exact = ww_self::inline::find_type(bundle, krate, path);
    if exact.is_some() || path.contains("::") {
        return exact;
    }
    let mut named = bundle.types.iter().zip(0_u32..).filter(|(kept, _)| {
        let TypeLocationOwned::InLine { ty, crate_idx } = kept else {
            return false;
        };
        let (ident, instance_of) = match ty {
            TypeOwned::Struct(def) => (&def.ident, def.instance_of.is_some()),
            TypeOwned::Enum(def) => (&def.ident, def.instance_of.is_some()),
            _ => return false,
        };
        ident == path && !instance_of && bundle.crate_version(crate_idx.0).is_ok_and(|of| of == krate)
    });
    let (_, index) = named.next()?;
    named.next().is_none().then_some(index)
}

/// Instantiates every use of a generic type in `bundle`, from a file or a device, so its values decode.
///
/// A bundle that holds instances already is taken too: a device's client instantiates the API it is given, and a program
/// may store it so. The whole bundle is checked before and after, also what each instance says it is made of.
///
/// # Errors
///
/// The bundle breaks a rule of [validate](ww_self::generics::validate), or its instances are too many.
pub fn instantiate(bundle: &mut ApiBundleOwned) -> Result<(), Box<dyn Error + Send + Sync>> {
    ww_self::generics::validate(bundle)?;
    ww_self::generics::instantiate(bundle)?;
    Ok(ww_self::generics::validate(bundle)?)
}

/// The definition of `ty` in `known`, a bundle of the crate defining it but not the one `ty` names: its index in
/// `known`, and the [StoredAt] that tells which of its fields the file holds.
///
/// None where `known` is of another crate, its wire version does not read the file's
/// ([reads_wire](eventfull_core::reads_wire)), or it holds no type at that path.
pub fn known_type(known: &ApiBundleOwned, ty: &TypeRefOwned) -> Option<(u32, StoredAt)> {
    let krate = known.crate_version(0).ok().filter(|k| k.crate_id == ty.krate.crate_id)?;
    let reads = known.crate_wire(0).filter(|&w| reads_wire(w, ty.wire))?;
    let index = find_stored(known, krate, &ty.path)?;
    Some((index, StoredAt::new(ty.wire?, reads)))
}

/// The revision of a crate a file's values are of, where they are read by the crate's own later definition.
///
/// The decoder gives a field missing at the end of its data its type's zero, as if it were stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredAt {
    file: WireVersion,
    reads: WireVersion,
}

impl StoredAt {
    /// Values of revision `file` read by the definition of revision `reads`.
    pub(crate) fn new(file: WireVersion, reads: WireVersion) -> Self {
        Self { file, reads }
    }

    /// Whether the file surely holds the field `def` of a type of crate `owner` of the bundle [known_type] took.
    ///
    /// A field with neither `#[since]` nor a default was there from the start. Another one of the crate is held at or
    /// after its `#[since]`, and at the definition's own revision. It can't be told for one with a default alone, or
    /// of another crate, whose revision the file does not state.
    pub fn holds(&self, owner: UNib32, def: &FieldOwned) -> bool {
        let of_the_crate = owner.0 == 0;
        match def.since {
            Some(since) if of_the_crate => since <= self.file,
            Some(_) => false,
            None => def.default.is_none() || (of_the_crate && self.file == self.reads),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The definitions of eventfull_core, with `rename` given each module path and name to change.
    fn bundle(rename: impl Fn(&mut Option<Vec<String>>, &mut String)) -> ApiBundleOwned {
        let mut bundle = ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE).expect("decodes");
        for kept in &mut bundle.types {
            if let TypeLocationOwned::InLine { ty: TypeOwned::Struct(def), .. } = kept {
                rename(&mut def.path, &mut def.ident);
            }
        }
        bundle
    }

    fn find(bundle: &ApiBundleOwned, path: &str) -> Option<u32> {
        find_stored(bundle, bundle.crate_version(0).expect("its crate"), path)
    }

    #[test]
    fn a_name_without_its_module_finds_the_only_type_of_that_name() {
        let moved = bundle(|path, ident| {
            if ident == "RunDescribe" {
                *path = Some(vec!["run".into()]);
            }
        });
        let index = find(&moved, "run::RunDescribe");
        assert!(index.is_some());
        assert_eq!(find(&moved, "RunDescribe"), index);
        assert_eq!(find(&moved, "other::RunDescribe"), None, "a module it names is meant");
        assert_eq!(find(&moved, "NoSuchType"), None);
    }

    #[test]
    fn a_name_of_two_modules_is_no_ones() {
        let twice = bundle(|path, ident| {
            if ident == "RunDescribe" || ident == "RunRecord" {
                *path = Some(vec![ident.to_lowercase()]);
                *ident = "Twice".into();
            }
        });
        assert!(find(&twice, "runrecord::Twice").is_some());
        assert_eq!(find(&twice, "Twice"), None);
    }
}
