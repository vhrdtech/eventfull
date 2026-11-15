//! Identities: of tracks, types, results, items and content.

use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

/// A name and value that are part of a track's identity (`input=cam1`, `producer=vad`).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct Dimension<'i> {
    pub name: &'i str,
    pub value: &'i str,
}

/// Which track this is, whatever result holds it: a stable key and declared dimensions.
///
/// The key comes from the wire_weaver API path (ww_tape's `track_key(api_root, path)`). Two variants of one track
/// coexist when their dimensions differ. A result is not part of the identity: "identity plus result" addresses one
/// stored track, and the current pointers pick the result a reader sees.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackIdentity<'i> {
    pub key: u64,
    /// In ascending order of name, names unique ([is_canonical](Self::is_canonical)).
    pub dimensions: RefVec<'i, Dimension<'i>>,
}

/// The 64-bit id of a [TrackIdentity], the same as ww_tape's `track_id`: the key without dimensions, else FNV-1a of
/// the key (u64 LE) and of every dimension's name and value, each followed by a 0 byte.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct TrackId(pub u64);

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv1a(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// [TrackId] of a key and its dimensions, in the order given.
pub fn track_id<'a>(key: u64, dimensions: impl IntoIterator<Item = (&'a str, &'a str)>) -> TrackId {
    let mut h = None;
    for (name, value) in dimensions {
        let mut x = h.unwrap_or_else(|| fnv1a(FNV_OFFSET, &key.to_le_bytes()));
        x = fnv1a(fnv1a(x, name.as_bytes()), &[0]);
        x = fnv1a(fnv1a(x, value.as_bytes()), &[0]);
        h = Some(x);
    }
    TrackId(h.unwrap_or(key))
}

impl TrackIdentity<'_> {
    /// The id of this identity; a dimension that doesn't decode is left out.
    pub fn id(&self) -> TrackId {
        track_id(self.key, self.dimensions.iter().filter_map(Result::ok).map(|d| (d.name, d.value)))
    }

    /// Whether the dimensions are in ascending order of name, names unique, and all decode.
    pub fn is_canonical(&self) -> bool {
        let mut prev: Option<&str> = None;
        for d in self.dimensions.iter() {
            let Ok(d) = d else { return false };
            if prev.is_some_and(|p| p >= d.name) {
                return false;
            }
            prev = Some(d.name);
        }
        true
    }
}

#[cfg(feature = "std")]
impl TrackIdentityOwned {
    /// An identity with its dimensions sorted by name; `None` when a name repeats.
    pub fn new(key: u64, dimensions: impl IntoIterator<Item = (String, String)>) -> Option<TrackIdentityOwned> {
        let mut dimensions: Vec<DimensionOwned> = dimensions.into_iter().map(|(name, value)| DimensionOwned { name, value }).collect();
        dimensions.sort_by(|a, b| a.name.cmp(&b.name));
        if dimensions.windows(2).any(|w| w.first().map(|d| &d.name) == w.get(1).map(|d| &d.name)) {
            return None;
        }
        Some(TrackIdentityOwned { key, dimensions })
    }

    /// The id of this identity.
    pub fn id(&self) -> TrackId {
        track_id(self.key, self.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str())))
    }

    /// The readable form: `label{name=value,...}`, the label alone without dimensions.
    pub fn display(&self, label: &str) -> String {
        if self.dimensions.is_empty() {
            return label.to_string();
        }
        let dims: Vec<String> = self.dimensions.iter().map(|d| format!("{}={}", d.name, d.value)).collect();
        format!("{label}{{{}}}", dims.join(","))
    }
}

/// A type in an API bundle, as ww_tape's `TypeRef`: the bundle's hash, the crate the type is defined in and its path
/// in that crate (`RunRecord`, `units::Volt`). eventfull's own types name [API_HASH](crate::API_HASH) and
/// [crate_version](crate::crate_version), see [type_ref](crate::type_ref).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TypeRef<'i> {
    /// Hash of the bundle holding the definition; empty when not known.
    pub bundle: RefVec<'i, u8>,
    pub krate: FullVersion<'i>,
    /// Modules from the crate root and the type's name, `::` between them.
    pub path: &'i str,
}

/// A wire_weaver value of a type in a bundle, as ww_tape's `TypedItem`: settings, an application value, a payload.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TypedValue<'i> {
    pub ty: TypeRef<'i>,
    /// The value in its shrink_wrap encoding.
    pub value: RefVec<'i, u8>,
}

/// A hash of content: a finished result's bytes, a media file, a blob. BLAKE3, 32 bytes, computed by the writer
/// (ww_tape's finish block); this crate computes none.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ContentHash(pub [u8; 32]);

/// One producer run's output (R4): the first 16 bytes of SHA-256 over the shrink_wrap bytes of its
/// [RunRecord](crate::RunRecord), and a nonce.
///
/// The nonce is 0 in deterministic mode, so a seeded run gets the same id every time; otherwise it is unique to the
/// writer (random 64 bits), so two machines running the same record don't make one id with two contents.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ResultId {
    pub record: [u8; 16],
    pub nonce: u64,
}

/// One item of a stored track: its result, track and ordinal (0 is the first item). Stable while the result exists:
/// a deep link, a `based_on` reference, an anchor's optional exact item.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ItemRef {
    pub result: ResultId,
    pub track: TrackId,
    pub ordinal: u64,
}

/// Content-addressed bytes in the store: a thumbnail strip, a marker's attachment.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct BlobRef {
    pub hash: ContentHash,
    pub len: u64,
}
