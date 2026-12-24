//! The API bundles runs carry, decoded once each (TL-93).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_store::describe::Described;
use ww_self::ApiBundleOwned;

use super::Decoders;
use crate::known_types::KnownTypes;

/// Bundles kept decoded; one more lets them all go. A project's runs name a few, one per API build.
const KEPT_MAX: usize = 64;

/// Bundles of runs by ApiHash, decoded on first use.
#[derive(Default)]
pub(super) struct RunBundles(Mutex<BTreeMap<Vec<u8>, Kept>>);

/// A bundle's bytes as a run holds them, and what they decode to; None where they do not.
struct Kept {
    bytes: Arc<[u8]>,
    bundle: Option<Arc<ApiBundleOwned>>,
}

impl RunBundles {
    /// The bundle of ApiHash `hash` that a run with definitions `described` carries; None where it carries none, or
    /// one that does not decode. The types it leaves out are taken from `known`.
    pub(super) fn get(&self, described: &Described, hash: &[u8], known: &KnownTypes) -> Option<Arc<ApiBundleOwned>> {
        let bytes = described.bundles.get(hash)?;
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // the hash is what the run says: another run may give other bytes under it
        if let Some(k) = kept.get(hash).filter(|k| k.bytes == *bytes) {
            return k.bundle.clone();
        }
        if kept.len() >= KEPT_MAX {
            kept.clear();
        }
        let bundle = Decoders::decode_with(bytes, known).ok().map(Arc::new);
        kept.insert(hash.to_vec(), Kept { bytes: Arc::clone(bytes), bundle: bundle.clone() });
        bundle
    }
}
