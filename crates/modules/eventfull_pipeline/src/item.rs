//! Types that are items of a track.

use shrink_wrap::prelude::*;
use ww_tape::{FullVersionOwned, TypeRefOwned};
use ww_version::{VersionOwned, WireVersion};

/// A type whose values are items of a track. [items!](crate::items) implements it for the types of an author's crate.
pub trait Item: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + 'static {
    /// Which type it is, and its definition.
    fn ty() -> ItemType;
}

/// The name and the definition of an item type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemType {
    /// The crate that defines it.
    pub krate: &'static str,
    /// The version of that crate.
    pub version: &'static str,
    /// The path of the module it is in, with the crate's name first, as `module_path!` gives it.
    pub module: &'static str,
    /// Its name.
    pub name: &'static str,
    /// The wire version of the crate. A stored type needs `w1.0` or later.
    pub wire: Option<WireVersion>,
    /// The hash of [bundle](Self::bundle).
    pub hash: &'static [u8],
    /// The `ww_self` bundle that defines it.
    pub bundle: &'static [u8],
}

impl ItemType {
    /// The type as the definition of a track names it.
    pub fn reference(&self) -> TypeRefOwned {
        let mut parts = self.version.split(['.', '-', '+']).map(|part| part.parse().unwrap_or_default());
        let mut part = || parts.next().unwrap_or_default();
        let version = VersionOwned::new(part(), part(), part());
        // the crate's own name is not part of the path
        let modules = self.module.split_once("::").map(|(_, modules)| modules);
        TypeRefOwned {
            bundle: self.hash.to_vec(),
            krate: FullVersionOwned { crate_id: self.krate.to_owned(), version },
            path: modules.map_or_else(|| self.name.to_owned(), |modules| format!("{modules}::{}", self.name)),
            wire: self.wire,
        }
    }
}

/// The name in the definitions of the type `written` in Rust: an owned form has that of the type it belongs to.
#[doc(hidden)]
pub const fn type_name(written: &'static str) -> &'static str {
    let Some(len) = written.len().checked_sub("Owned".len()) else {
        return written;
    };
    match written.split_at_checked(len) {
        Some((name, ending)) if matches!(ending.as_bytes(), b"Owned") && len > 0 => name,
        _ => written,
    }
}

/// Makes types of this crate items of a track, with their definitions made from the source: `items!(Burst, Pulse);`, in the
/// module that defines them, once in a crate.
///
/// The crate depends on `ww_api` and `ww_version` and has a wire version in `[package.metadata.wire_weaver]`, `w1.0` or
/// later: the items are saved data. Each type is shrink_wrap's, with its owned form. For a type that holds a text or a
/// list, `Name<'i>`, it is the owned form that is an item: `items!(NameOwned);`. Its definition is that of `Name`.
#[macro_export]
macro_rules! items {
    ($($name:ident),+ $(,)?) => {
        /// The definitions of the item types.
        mod item_types {
            ::ww_api::source_bundle!();
        }

        $(impl $crate::Item for $name {
            fn ty() -> $crate::ItemType {
                $crate::ItemType {
                    krate: ::core::env!("CARGO_PKG_NAME"),
                    version: ::core::env!("CARGO_PKG_VERSION"),
                    module: ::core::module_path!(),
                    name: $crate::type_name(::core::stringify!($name)),
                    wire: item_types::SOURCE_WIRE,
                    hash: &item_types::SOURCE_API_HASH,
                    bundle: item_types::SOURCE_BUNDLE,
                }
            }
        })+
    };
}
