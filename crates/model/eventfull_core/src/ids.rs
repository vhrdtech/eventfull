//! Identities: of tracks, types, runs, items and content.

use shrink_wrap::prelude::*;
#[cfg(feature = "std")]
use ww_tape::DimensionOwned;
use ww_tape::{Dimension, TrackKey, track_id};

use eventfull_time::ClockKey;

/// Which track this is, whatever run holds it: a stable key and declared dimensions.
///
/// The key comes from the name path of the track's resource in its API bundle (ww_tape's `track_key(api_root,
/// name_path)`, STD-125): identity names and keyed-array keys, so renumbered ids keep the key. Two variants of one track
/// coexist when their dimensions differ. A run is not part of the identity: "identity plus run" addresses one
/// stored track, and the current pointers pick the run a reader sees.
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
        TrackId(track_id(TrackKey::new(self.key), self.dimensions.iter().filter_map(Result::ok)).get())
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
    pub fn new(key: u64, dimensions: impl IntoIterator<Item = (String, String)>) -> Option<Self> {
        let mut dimensions: Vec<DimensionOwned> = dimensions.into_iter().map(|(name, value)| DimensionOwned { name, value }).collect();
        dimensions.sort_by(|a, b| a.name.cmp(&b.name));
        if dimensions.windows(2).any(|w| w.first().map(|d| &d.name) == w.get(1).map(|d| &d.name)) {
            return None;
        }
        Some(Self { key, dimensions })
    }

    /// The id of this identity.
    pub fn id(&self) -> TrackId {
        TrackId(
            track_id(
                TrackKey::new(self.key),
                self.dimensions.iter().map(|d| Dimension { name: &d.name, value: &d.value }),
            )
            .get(),
        )
    }

    /// The readable form: `label{name=value,...}`, the label alone without dimensions.
    pub fn display(&self, label: &str) -> String {
        if self.dimensions.is_empty() {
            return label.to_owned();
        }
        let dims: Vec<String> = self.dimensions.iter().map(|d| format!("{}={}", d.name, d.value)).collect();
        format!("{label}{{{}}}", dims.join(","))
    }
}

/// A hash of content: a finished run's bytes, a media file, a blob. BLAKE3, 32 bytes, computed by the writer
/// (ww_tape's finish block); this crate computes none.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ContentHash(pub [u8; 32]);

/// One producer run's output (R4): the first 16 bytes of SHA-256 over the shrink_wrap bytes of its
/// [RunRecord](crate::RunRecord), and a nonce.
///
/// The nonce is 0 in deterministic mode, so a seeded run gets the same id every time; otherwise it is unique to the
/// writer (random 64 bits), so two machines running the same record don't make one id with two contents.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct RunId {
    pub record: [u8; 16],
    pub nonce: u64,
}

impl RunId {
    /// Bytes of a run id: the record hash, then the nonce (u64 LE).
    pub const LEN: usize = 24;

    /// The id as ww_tape's opaque 32-byte owner id of a tape piece: [Self::LEN] bytes, then zeros.
    pub fn to_tape(&self) -> ww_tape::OwnerId {
        let mut b = [0u8; 32];
        let (record, rest) = b.split_at_mut(16);
        record.copy_from_slice(&self.record);
        if let Some(nonce) = rest.get_mut(..8) {
            nonce.copy_from_slice(&self.nonce.to_le_bytes());
        }
        ww_tape::OwnerId(b)
    }

    /// The id a tape piece names, None when its last 8 bytes are not zeros: not a run of this layout.
    pub fn from_tape(id: &ww_tape::OwnerId) -> Option<Self> {
        let (record, rest) = id.0.split_at(16);
        let (nonce, zeros) = rest.split_at(8);
        if zeros.iter().any(|b| *b != 0) {
            return None;
        }
        Some(Self {
            record: record.try_into().ok()?,
            nonce: u64::from_le_bytes(nonce.try_into().ok()?),
        })
    }
}

impl From<ww_tape::ContentHash> for ContentHash {
    fn from(h: ww_tape::ContentHash) -> Self {
        Self(h.0)
    }
}

/// One item of a stored track: its run, track and ordinal (0 is the first item). Stable while the run exists:
/// a deep link, a `based_on` reference, an anchor's optional exact item.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ItemRef {
    pub run: RunId,
    pub track: TrackId,
    pub ordinal: u64,
}

/// Content-addressed bytes in the store: a thumbnail strip, a marker's attachment.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct BlobRef {
    pub hash: ContentHash,
    pub len: u64,
}

/// A clock as something saved names it: its key, and a run that defines it.
///
/// Runs of a project may define one key as clocks of different rates or origins, and which of them the key alone means
/// changes with the runs the project knows. A clock that a run defines is saved with a run, always; one that no run
/// defines, that of the wall time for instance, is saved by its key alone, and so are all in files of older builds.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ClockRef {
    pub key: ClockKey,
    pub run: Option<RunId>,
}

impl From<ClockKey> for ClockRef {
    fn from(key: ClockKey) -> Self {
        Self { key, run: None }
    }
}
