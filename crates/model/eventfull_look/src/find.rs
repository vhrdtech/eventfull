//! The type of an item among the definitions it came with.

use ww_self::{ApiBundleOwned, TypeLocationOwned, TypeOwned};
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
