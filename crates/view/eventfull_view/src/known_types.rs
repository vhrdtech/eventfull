//! The types a program knows by itself (TL-358): the second place a type's definition is read from, after the file.
//!
//! A file names each of its types and holds the definitions of most. For one it only names, a program can hold the
//! definitions of the crates it was built with, as `ww_api::snapshot_set!` embeds them. [KnownTypes] is that set with
//! the program's name; [Decoders](crate::decode::Decoders) carry it, so every reader of a view asks the same one.
//!
//! The file's own definition always leads. The program's is taken only where the wire versions agree
//! ([eventfull_core::reads_wire]), or where it is of the very crate version the file names; else [NotKnown::Differs]
//! says both versions. Nothing is decoded before it is asked for.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_field::{StoredAt, find_stored, instantiate, known_type};
use ww_self::{ApiBundleOwned, MarkerDefOwned, TypeLocationOwned, TypeOwned};
use ww_snapshots::Set;
use ww_tape::{TypeRefOwned, WireVersion};
use ww_version::{FullVersionOwned, VersionOwned};

/// What a program without a name is called.
const UNNAMED: &str = "this program";
/// The crate whose units old files name by their symbol, `dB`, in place of the type's path.
const UNITS_CRATE: &str = "exact_units";

/// The crates' definitions a program holds, and what the program is called.
///
/// Its default knows none.
#[derive(Clone)]
pub struct KnownTypes {
    host: Arc<str>,
    set: Option<&'static Set>,
    /// The bundles made ready to decode values by, by crate version, shared by every clone; None for one that is not.
    ready: Arc<Mutex<HashMap<FullVersionOwned, Option<Arc<ApiBundleOwned>>>>>,
}

impl Default for KnownTypes {
    fn default() -> Self {
        Self { host: UNNAMED.into(), set: None, ready: Arc::default() }
    }
}

impl fmt::Debug for KnownTypes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownTypes")
            .field("host", &self.host)
            .field("set", &self.set.is_some())
            .finish_non_exhaustive()
    }
}

/// A definition a program holds.
#[derive(Debug, Clone, Copy)]
pub struct KnownType {
    /// The bundle that has it.
    pub bundle: &'static ApiBundleOwned,
    /// Its entry in the bundle.
    pub index: u32,
    /// The revision the file's values are of, where the definition is a later one.
    pub stored_at: Option<StoredAt>,
}

/// A crate's version, and its wire version where it states one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateAt {
    /// The crate's version.
    pub version: VersionOwned,
    /// Its wire version.
    pub wire: Option<WireVersion>,
}

impl fmt::Display for CrateAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = &self.version;
        write!(f, "{}.{}.{}", v.major.0, v.minor.0, v.patch.0)?;
        if let Some(pre) = &v.pre {
            write!(f, "-{pre}")?;
        }
        match self.wire {
            Some(wire) => write!(f, " (wire {wire})"),
            None => Ok(()),
        }
    }
}

/// A type whose crate a program knows, at versions that do not read the file's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differs {
    /// The crate that defines the type.
    pub krate: String,
    /// The version the file names.
    pub file: CrateAt,
    /// What the program is called.
    pub host: Arc<str>,
    /// The newest version the program knows.
    pub known: CrateAt,
}

impl fmt::Display for Differs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { krate, file, host, known } = self;
        write!(f, "the file names {krate} {file} without a definition, and {host} knows {known}, which may differ")
    }
}

/// Why a program holds no definition of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotKnown {
    /// It does not know the crate, or the crate has no such type.
    Nowhere,
    /// It knows the crate at other versions only.
    Differs(Box<Differs>),
}

impl KnownTypes {
    /// The definitions of `set`, held by the program called `host` as its windows name it.
    pub fn new(host: &str, set: &'static Set) -> Self {
        Self { host: host.into(), set: Some(set), ready: Arc::default() }
    }

    /// What the program is called: `Scopewright`, or "this program".
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The bundle of exactly the crate version `version`: a [Resolve](ww_self::signature::Resolve) of the types a
    /// file's bundle leaves out.
    pub fn resolve(&self, version: &FullVersionOwned) -> Option<&'static ApiBundleOwned> {
        self.set?.get(version)
    }

    /// The definition of the type `ty` names. Decodes the bundles it looks into, so call it off a frame.
    ///
    /// # Errors
    ///
    /// The program has none that reads the file's values.
    pub fn find(&self, ty: &TypeRefOwned) -> Result<KnownType, NotKnown> {
        let exact = self.resolve(&ty.krate).filter(|b| ty.wire.is_none() || b.crate_wire(0) == ty.wire);
        if let Some(bundle) = exact
            && let Some(index) = find_stored(bundle, &ty.krate, &ty.path).or_else(|| unit_by_symbol(bundle, ty))
        {
            return Ok(KnownType { bundle, index, stored_at: None });
        }
        let mut newest = None;
        for version in self.versions_of(&ty.krate.crate_id) {
            let Some(bundle) = self.resolve(&version) else { continue };
            if let Some((index, at)) = known_type(bundle, ty) {
                return Ok(KnownType { bundle, index, stored_at: Some(at) });
            }
            newest.get_or_insert_with(|| CrateAt { version: version.version, wire: bundle.crate_wire(0) });
        }
        // the very version the file names has no such type: no other version is to blame
        match newest {
            Some(known) if exact.is_none() => Err(NotKnown::Differs(self.differs(ty, known).into())),
            _ => Err(NotKnown::Nowhere),
        }
    }

    /// That the program knows the crate of `ty` at `known` at most.
    pub(crate) fn differs(&self, ty: &TypeRefOwned, known: CrateAt) -> Differs {
        Differs {
            krate: ty.krate.crate_id.clone(),
            file: CrateAt { version: ty.krate.version.clone(), wire: ty.wire },
            host: Arc::clone(&self.host),
            known,
        }
    }

    /// [Self::find] with the bundle made ready to decode values by ([ready]), each once.
    pub(crate) fn find_ready(&self, ty: &TypeRefOwned) -> Option<(Arc<ApiBundleOwned>, u32, Option<StoredAt>)> {
        let KnownType { bundle, index, stored_at } = self.find(ty).ok()?;
        let version = bundle.crate_version(0).ok()?;
        let mut kept = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = if let Some(ready) = kept.get(version) {
            ready.clone()
        } else {
            // as many as the program embeds, so it needs no limit of its own
            let made = ready(bundle.clone(), self).ok().map(Arc::new);
            kept.insert(version.clone(), made.clone());
            made
        };
        Some((ready?, index, stored_at))
    }

    /// The versions known of the crate `id`, the newest first.
    fn versions_of(&self, id: &str) -> Vec<FullVersionOwned> {
        let all = self.set.into_iter().flat_map(Set::versions);
        let mut of: Vec<_> = all.filter(|v| v.crate_id == id).collect();
        let order = |v: &VersionOwned| (v.major.0, v.minor.0, v.patch.0, v.pre.is_none());
        of.sort_by_key(|v| std::cmp::Reverse(order(&v.version)));
        of
    }
}

/// `bundle` ready to decode values by: the types it leaves out put back where `known` has them, and every use of a
/// generic type instantiated. The entries keep their numbers.
pub(crate) fn ready(mut bundle: ApiBundleOwned, known: &KnownTypes) -> Result<ApiBundleOwned, Box<dyn Error + Send + Sync>> {
    // one left out is refused by the values that need it
    let _left = ww_self::inline::inline_skipped(&mut bundle, &|version| known.resolve(version));
    instantiate(&mut bundle)?;
    Ok(bundle)
}

/// The unit of `bundle` that `ty` names by its symbol, as files written before AX-41 do. Of several with one symbol
/// (`dB`) the one of the shortest name, which is the plain unit.
fn unit_by_symbol(bundle: &ApiBundleOwned, ty: &TypeRefOwned) -> Option<u32> {
    if ty.krate.crate_id != UNITS_CRATE {
        return None;
    }
    let named = bundle.types.iter().zip(0_u32..).filter_map(|(kept, index)| {
        let TypeLocationOwned::InLine { ty: TypeOwned::Struct(def), .. } = kept else {
            return None;
        };
        let Some(MarkerDefOwned::Unit(unit)) = def.extra.as_ref()?.marker.as_ref() else {
            return None;
        };
        (unit.names.symbol == ty.path).then_some((def.ident.len(), index))
    });
    named.min().map(|(_, index)| index)
}
