//! Identities: of tracks, types, results, items and content.

use shrink_wrap::prelude::*;
#[cfg(feature = "std")]
use ww_tape::DimensionOwned;
use ww_tape::{Dimension, track_id};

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

/// The 64-bit id of a [TrackIdentity]: ww_tape's [track_id] of its key and dimensions.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct TrackId(pub u64);

impl TrackIdentity<'_> {
    /// The id of this identity; a dimension that doesn't decode is left out.
    pub fn id(&self) -> TrackId {
        TrackId(track_id(self.key, self.dimensions.iter().filter_map(Result::ok)))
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
        TrackId(track_id(self.key, self.dimensions.iter().map(|d| Dimension { name: &d.name, value: &d.value })))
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
