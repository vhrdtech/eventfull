//! An item type read out of its saved API bundle, twice: [TypeTree] is its structure, for a person who reads the
//! items, and [Record] the `ww_self` entry as the file keeps it, for one who reads the file.
//!
//! [SavedType] finds the type: in the bundle its track names, else in one the program holds that reads the type's wire
//! version: `eventfull_core`'s own, or one of its [KnownTypes]. A bundle comes from a file, so nothing here trusts it: every walk ends at a named limit, and
//! what was left out is said (`cut`).

mod layout;
mod record;
mod structure;

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use eventfull_field::{StoredAt, find_stored, instantiate, known_type, stream_item};
use exact_units::Bytes;
use shrink_wrap::UNib32;
use ww_self::signature::Resolve;
use ww_self::{ApiBundleOwned, TypeLocationOwned, TypeOwned};
use ww_tape::{ItemsOwned, TypeRefOwned};

use crate::known_types::{CrateAt, Differs, KnownType, KnownTypes, NotKnown};

pub use layout::{Bits, LAYOUT_STEPS_MAX, Size};
pub use record::{
    Around, CRATES_MAX, EntryNo, FieldAt, KEPT_TYPES_MAX, Kept, KeptCrate, KeptItem, KeptPart, NamedEntry, RECORD_ROWS_MAX,
    RECORD_TEXT_BYTES_MAX, Record, RecordField, RecordKind, RecordText, RecordVariant,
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
    /// The project holds no bundle for the type, and the program does not know it.
    NoBundle,
    /// The project holds no bundle for the type, and the program knows its crate at other versions only.
    Differs(Box<Differs>),
    /// The bytes are not a `ww_self` API bundle, or its generic types do not resolve.
    Bundle(Box<dyn Error + Send + Sync>),
    /// The type's own bundle does not define it.
    NoType,
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Differs(d) => return d.fmt(f),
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
            Self::NoBundle | Self::Differs(_) | Self::NoType => None,
        }
    }
}

/// Where the definition of a [SavedType] was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FoundIn {
    /// In the project, in a bundle of this size.
    Project(Bytes<u64>),
    /// In the program, not in the project. Where it is a later definition that reads the type's wire version, the
    /// revision of the file, which may lack some of its fields.
    Known(Option<StoredAt>),
}

/// An item type and the bundle that defines it.
#[derive(Debug, Clone)]
pub struct SavedType {
    /// As decoded: entry numbers and skipped entries are the file's own.
    bundle: ApiBundleOwned,
    at: At,
    found: FoundIn,
}

/// Where in its bundle a [SavedType] stands.
#[derive(Debug, Clone)]
enum At {
    /// It is this entry.
    Entry(EntryNo),
    /// It is the type of the stream or property at this path of the API.
    Path(Vec<UNib32>),
}

impl SavedType {
    /// The type of a track's `items`, which [Self::read] finds by its name; where a stream or property names none, by
    /// its path in the bundle of its API. None for items without a type, and for a path no bundle of `bundles` tells
    /// the type of.
    ///
    /// # Errors
    ///
    /// As [Self::read]; for a path, only a bundle that does not read.
    pub fn of_items(items: &ItemsOwned, bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>, known: &KnownTypes) -> Result<Option<Self>, TypeError> {
        match items {
            ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. } | ItemsOwned::Numbers { unit: Some(ty), .. } => {
                Self::read(ty, bundles, known).map(Some)
            }
            ItemsOwned::WireWeaver { bundle, path, item: None, .. } => {
                let Some(saved) = bundles.get(bundle) else {
                    return Ok(None);
                };
                let found = FoundIn::Project(Bytes::new(saved.len() as u64));
                let bundle = decoded(saved)?;
                let is_told = stream_item(&bundle, path).is_some();
                Ok(is_told.then(|| Self { bundle, at: At::Path(path.clone()), found }))
            }
            _ => Ok(None),
        }
    }

    /// The type `ty` names, in `bundles`, the project's by their API hash, else as the program knows it: in
    /// `eventfull_core`'s own bundle or in `known`.
    ///
    /// # Errors
    ///
    /// The project's bundle does not read or lacks the type, or neither the project nor the program defines it.
    pub fn read(ty: &TypeRefOwned, bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>, known: &KnownTypes) -> Result<Self, TypeError> {
        if let Some(saved) = bundles.get(&ty.bundle) {
            let found = FoundIn::Project(Bytes::new(saved.len() as u64));
            return Self::exact(ty, decoded(saved)?, found);
        }
        if ty.krate.crate_id == eventfull_core::crate_version().crate_id {
            return Self::own(ty, known);
        }
        match known.find(ty) {
            Ok(KnownType { bundle, index, stored_at }) => Ok(Self {
                bundle: bundle.clone(),
                at: At::Entry(EntryNo(index)),
                found: FoundIn::Known(stored_at),
            }),
            Err(NotKnown::Nowhere) => Err(TypeError::NoBundle),
            Err(NotKnown::Differs(d)) => Err(TypeError::Differs(d)),
        }
    }

    /// The type `ty` of `eventfull_core`, which every program that reads a file has.
    fn own(ty: &TypeRefOwned, known: &KnownTypes) -> Result<Self, TypeError> {
        let bundle = decoded(eventfull_core::SNAPSHOT_BUNDLE)?;
        if ty.bundle == eventfull_core::SNAPSHOT_API_HASH {
            return Self::exact(ty, bundle, FoundIn::Known(None));
        }
        if let Some((index, at)) = known_type(&bundle, ty) {
            return Ok(Self {
                bundle,
                at: At::Entry(EntryNo(index)),
                found: FoundIn::Known(Some(at)),
            });
        }
        let here = bundle.crate_version(0).map_err(|e| TypeError::Bundle(e.into()))?;
        let here = CrateAt { version: here.version.clone(), wire: bundle.crate_wire(0) };
        Err(TypeError::Differs(known.differs(ty, here).into()))
    }

    /// The type `ty` in `bundle`, the one it names.
    fn exact(ty: &TypeRefOwned, bundle: ApiBundleOwned, found: FoundIn) -> Result<Self, TypeError> {
        let index = find_stored(&bundle, &ty.krate, &ty.path).ok_or(TypeError::NoType)?;
        Ok(Self { bundle, at: At::Entry(EntryNo(index)), found })
    }

    /// The type's own entry in the bundle, a generic type's for an instance of it. None for a built-in type, as a
    /// property of a plain number has.
    pub fn entry(&self) -> Option<EntryNo> {
        match &self.at {
            At::Entry(no) => Some(*no),
            At::Path(path) => match stream_item(&self.bundle, path)?.ty {
                TypeOwned::OutOfLine { type_idx } | TypeOwned::Instance { type_idx, .. } => Some(EntryNo(type_idx.0)),
                _ => None,
            },
        }
    }

    /// The stream or property whose path told the type, as it is kept. None for a type the track names.
    pub fn item(&self) -> Option<KeptItem> {
        let At::Path(path) = &self.at else {
            return None;
        };
        stream_item(&self.bundle, path).map(|item| record::item(&self.bundle, item))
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
        let entries = bundle.types.iter().zip(0_u32..);
        let named: BTreeSet<u32> = entries
            .filter_map(|(kept, no)| (!matches!(kept, TypeLocationOwned::InLine { .. })).then_some(no))
            .collect();
        // a type left out is a node by name alone, not an error
        let _left = ww_self::inline::inline_skipped(&mut bundle, resolve);
        instantiate(&mut bundle).map_err(TypeError::Bundle)?;
        let stored = match self.found {
            FoundIn::Known(at) => at,
            FoundIn::Project(_) => None,
        };
        let ty = match &self.at {
            At::Entry(no) => TypeOwned::OutOfLine { type_idx: UNib32(no.0) },
            // taken again: its generic type is an instance now
            At::Path(path) => stream_item(&bundle, path).ok_or(TypeError::NoType)?.ty.clone(),
        };
        Ok(structure::tree(&bundle, &ty, (stored, named)))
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
