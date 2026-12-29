//! Types that are items of a track, and where an item lies in time.

use core::ops::Range;

use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_self::{TypeLocationOwned, TypeOwned};
use ww_tape::{FullVersionOwned, TypeRefOwned};
use ww_version::{VersionOwned, WireVersion};

/// A type whose values are items of a track. [items!](crate::items) implements it for the types of an author's crate.
pub trait Item: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + 'static {
    /// Which type it is, and its definition.
    fn ty() -> ItemType;
}

/// Where an item lies in time: a tick, or `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    /// Where it starts.
    pub start: Tick,
    /// Where it ends.
    pub end: Tick,
}

impl From<Tick> for When {
    fn from(at: Tick) -> Self {
        Self { start: at, end: at }
    }
}

impl From<Range<Tick>> for When {
    fn from(range: Range<Tick>) -> Self {
        Self { start: range.start, end: range.end }
    }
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
    /// The type as the definition of a track names it: by the path under which the definitions have it, which for a type
    /// of a private module is where the crate exports it again.
    pub fn reference(&self) -> TypeRefOwned {
        let mut parts = self.version.split(['.', '-', '+']).map(|part| part.parse().unwrap_or_default());
        let mut part = || parts.next().unwrap_or_default();
        let version = VersionOwned::new(part(), part(), part());
        let krate = FullVersionOwned { crate_id: self.krate.to_owned(), version };
        let path = self.path(&krate);
        TypeRefOwned { bundle: self.hash.to_vec(), krate, path, wire: self.wire }
    }

    /// The path under which the definitions have the type.
    fn path(&self, krate: &FullVersionOwned) -> String {
        // the crate's own name is not part of the path
        let modules = self.module.split_once("::").map(|(_, modules)| modules);
        let written = modules.map_or_else(|| self.name.to_owned(), |modules| format!("{modules}::{}", self.name));
        let Ok(bundle) = ww_self::snapshot::decode(self.bundle) else {
            return written;
        };
        let defined = bundle.types.iter().filter_map(|kept| {
            let TypeLocationOwned::InLine { ty, crate_idx } = kept else {
                return None;
            };
            let (ident, name) = match ty {
                TypeOwned::Struct(def) if def.instance_of.is_none() => (&def.ident, def.qualified_name()),
                TypeOwned::Enum(def) if def.instance_of.is_none() => (&def.ident, def.qualified_name()),
                _ => return None,
            };
            let is_own = bundle.crate_version(crate_idx.0).is_ok_and(|of| of == krate);
            (is_own && ident == self.name).then_some(name)
        });
        defined_as(written, defined)
    }
}

/// Which of the paths `defined` is that of the type `written` by the module it is in: the same one, else the only one.
fn defined_as(written: String, defined: impl Iterator<Item = String>) -> String {
    let mut defined: Vec<String> = defined.collect();
    if defined.len() == 1 && !defined.contains(&written) {
        defined.remove(0)
    } else {
        written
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

#[cfg(test)]
mod tests {
    use super::defined_as;

    fn chosen(defined: &[&str]) -> String {
        defined_as("bursts::Pulse".to_owned(), defined.iter().map(|path| (*path).to_owned()))
    }

    #[test]
    fn a_type_has_the_path_of_its_definition() {
        assert_eq!(chosen(&["Pulse"]), "Pulse", "exported again at the root");
        assert_eq!(chosen(&["bursts::Pulse"]), "bursts::Pulse", "in a public module");
        assert_eq!(chosen(&["Pulse", "bursts::Pulse"]), "bursts::Pulse", "two of one name");
        assert_eq!(chosen(&[]), "bursts::Pulse", "not defined");
    }
}
