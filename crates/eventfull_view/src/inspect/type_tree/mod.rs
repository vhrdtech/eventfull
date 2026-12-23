//! An item type read out of its saved API bundle, twice: [TypeTree] is its structure, for a person who reads the
//! items, and [Record] the `ww_self` entry as the file keeps it, for one who reads the file.
//!
//! [SavedType] finds the type: in the bundle its track names, else in `eventfull_core`'s own where that reads the
//! type's wire version. A bundle comes from a file, so nothing here trusts it: every walk ends at a named limit, and
//! what was left out is said (`cut`).

mod layout;
mod record;
mod structure;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use eventfull_field::{StoredAt, known_type};
use exact_units::Bytes;
use ww_self::ApiBundleOwned;
use ww_self::signature::Resolve;
use ww_tape::TypeRefOwned;

pub use layout::{Bits, LAYOUT_STEPS_MAX, Size};
pub use record::{
    Around, CRATES_MAX, EntryNo, FieldAt, KEPT_TYPES_MAX, Kept, KeptCrate, KeptPart, NamedEntry, RECORD_ROWS_MAX, RECORD_TEXT_BYTES_MAX,
    Record, RecordField, RecordKind, RecordText, RecordVariant,
};
pub use structure::{
    Owner, PartRole, Place, Shape, TREE_DEPTH_MAX, TREE_NODES_MAX, TREE_TEXT_BYTES_MAX, TreeField, TreeVariant, TypeNode, TypeTree,
};
pub use ww_self::signature::no_resolve;

/// The most bytes of a type's name; a longer one shows as [NAME_UNREAD].
pub const NAME_BYTES_MAX: usize = 1024;

/// What stands for a name that can't be told: longer than [NAME_BYTES_MAX], or of an entry the bundle lacks.
pub const NAME_UNREAD: &str = "?";

/// Why a type has no definition to show.
#[derive(Debug)]
pub enum TypeError {
    /// The project holds no bundle for the type, and the one of this build does not read it.
    NoBundle,
    /// The bytes are not a `ww_self` API bundle, or its generic types do not resolve.
    Bundle(Box<dyn Error + Send + Sync>),
    /// The type's own bundle does not define it.
    NoType,
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoBundle => "the project holds no definition of the type",
            Self::Bundle(_) => "not an API bundle, or one whose generic types do not resolve",
            Self::NoType => "the saved definition does not name the type",
        })
    }
}

impl Error for TypeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bundle(e) => Some(e.as_ref()),
            Self::NoBundle | Self::NoType => None,
        }
    }
}

/// Where the definition of a [SavedType] was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FoundIn {
    /// In the project, in a bundle of this size.
    Project(Bytes<u64>),
    /// In this build, which has the very bundle the type names; the project does not hold it.
    Build,
    /// In this build, whose later definition reads the type's wire version. The file may lack some of its fields.
    LaterBuild(StoredAt),
}

/// An item type and the bundle that defines it.
#[derive(Debug, Clone)]
pub struct SavedType {
    /// As decoded: entry numbers and skipped entries are the file's own.
    bundle: ApiBundleOwned,
    entry: EntryNo,
    found: FoundIn,
}

impl SavedType {
    /// The type `ty` names, in `bundles`, the project's by their API hash, else in `eventfull_core`'s.
    pub fn read(ty: &TypeRefOwned, bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>) -> Result<Self, TypeError> {
        let own = || decoded(eventfull_core::SNAPSHOT_BUNDLE);
        let (bundle, found) = if let Some(saved) = bundles.get(&ty.bundle) {
            (decoded(saved)?, FoundIn::Project(Bytes::new(saved.len() as u64)))
        } else if ty.bundle == eventfull_core::SNAPSHOT_API_HASH {
            (own()?, FoundIn::Build)
        } else {
            let bundle = own()?;
            let (index, at) = known_type(&bundle, ty).ok_or(TypeError::NoBundle)?;
            return Ok(Self { bundle, entry: EntryNo(index), found: FoundIn::LaterBuild(at) });
        };
        let index = ww_self::inline::find_type(&bundle, &ty.krate, &ty.path).ok_or(TypeError::NoType)?;
        Ok(Self { bundle, entry: EntryNo(index), found })
    }

    /// The type's own entry in the bundle.
    pub fn entry(&self) -> EntryNo {
        self.entry
    }

    /// Where its definition was found.
    pub fn found(&self) -> FoundIn {
        self.found
    }

    /// The type as a tree of fields and variants.
    ///
    /// `resolve` gives the bundles of other crates at hand: a type the file keeps by name and signature alone gets its
    /// fields from there. One that is found nowhere is [Shape::NameOnly].
    pub fn structure(&self, resolve: Resolve<'_, '_>) -> Result<TypeTree, TypeError> {
        let mut bundle = self.bundle.clone();
        // a type left out is a node by name alone, not an error
        let _left = ww_self::inline::inline_skipped(&mut bundle, resolve);
        ww_self::generics::prepare(&mut bundle).map_err(|e| TypeError::Bundle(e.into()))?;
        let stored = match self.found {
            FoundIn::LaterBuild(at) => Some(at),
            FoundIn::Project(_) | FoundIn::Build => None,
        };
        Ok(structure::tree(&bundle, self.entry, stored))
    }

    /// Entry `no` of the bundle as it is kept. None where the bundle has no such entry.
    pub fn record(&self, no: EntryNo) -> Option<Record> {
        record::record(&self.bundle, no)
    }

    /// The bundle around the entries: its format, how many types it holds, and their crates.
    pub fn around(&self) -> Around {
        record::around(&self.bundle)
    }

    /// The whole of entry `no` as text.
    pub fn entry_text(&self, no: EntryNo) -> Option<RecordText> {
        self.bundle.types.get(no.0 as usize).map(|kept| record::text(kept))
    }

    /// One field of entry `no` as text.
    pub fn field_text(&self, no: EntryNo, at: FieldAt) -> Option<RecordText> {
        record::field_at(&self.bundle, no, at).map(|field| record::text(field))
    }
}

fn decoded(bytes: &[u8]) -> Result<ApiBundleOwned, TypeError> {
    ww_self::snapshot::decode(bytes).map_err(|e| TypeError::Bundle(e.into()))
}

/// The name of `ty` as `ww_self` writes it, [NAME_UNREAD] where it can't.
fn name_of(ty: &ww_self::TypeOwned, bundle: &ApiBundleOwned, params: &[ww_self::GenericParamOwned]) -> String {
    // the reason (too long, no such entry) shows in the record's own numbers
    ty.human_name_bounded(false, bundle, params, NAME_BYTES_MAX)
        .unwrap_or_else(|_| NAME_UNREAD.to_owned())
}
