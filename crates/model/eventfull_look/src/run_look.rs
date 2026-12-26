//! A [Look] as a run keeps it, so the file alone says how its items are shown.

use shrink_wrap::prelude::*;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;
use ww_version::{FullVersion, WireVersion};

use crate::{Look, VERSION};
#[cfg(feature = "std")]
use crate::{LookError, LookOwned};

/// The path of [RunLook] in this crate, as a typed item names it.
pub const RUN_LOOK_PATH: &str = "RunLook";

/// The flag of an item that its look calls an error. Whoever writes an item by a look with severities sets it: a lane draws
/// red by the flags alone, which it has at any zoom without a read of the items.
pub const FLAG_ERROR: u32 = 1;

/// The flag of an item that its look calls a warning, beside [FLAG_ERROR].
pub const FLAG_WARNING: u32 = 2;

/// This crate at its version, as a typed item names it.
pub const CRATE: FullVersion<'static> = ww_api::full_version!();

/// How the items of one output of a run are shown. A run holds one for each output that says it, as a typed item.
///
/// Two outputs may give items of one type and show them in two ways, so it names the output beside the type. All tracks of
/// an output have one key.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RunLook<'i> {
    /// The run it is of, by the hash of its record.
    pub run_record: [u8; 16],
    /// What tells this run from others of the same record.
    pub run_nonce: u64,
    /// The name of the output: `bytes`.
    pub output: &'i str,
    /// The place of the output among those of its pipeline. The first counts where only the type of an item is known.
    pub place: u16,
    /// The key of the output's tracks.
    pub track_key: u64,
    /// The hash of the bundle that defines the type of the items.
    pub bundle: RefVec<'i, u8>,
    /// The crate that defines the type.
    pub krate: FullVersion<'i>,
    /// The path of the type in its crate.
    pub path: &'i str,
    /// How the items are shown.
    pub look: Look<'i>,
}

/// Whether a typed item of the type `path` of the crate `crate_id`, on the wire `wire`, is a [RunLook] that this crate reads.
/// A newer revision reads too, without what it adds.
pub fn is_run_look(crate_id: &str, path: &str, wire: Option<WireVersion>) -> bool {
    crate_id == CRATE.crate_id && path == RUN_LOOK_PATH && wire.is_some_and(|wire| wire.same_line(&VERSION))
}

#[cfg(feature = "std")]
impl RunLookOwned {
    /// Reads the value of a typed item that [is a look](is_run_look), and checks that an app can show items by it.
    ///
    /// # Errors
    ///
    /// It does not read, or its look does not pass [Look::check].
    pub fn read(value: &[u8]) -> Result<Self, LookError> {
        RunLook::from_ww_bytes(value)?.look.check()?;
        Ok(Self::from_ww_bytes_owned(value)?)
    }

    /// Whether it is of the run with this record hash and nonce.
    pub fn is_of(&self, record: &[u8; 16], nonce: u64) -> bool {
        self.run_record == *record && self.run_nonce == nonce
    }

    /// The look of the track with the key `track_key` whose items are of the type `path` of the bundle `bundle`, among
    /// `looks` of one run. None for a track that none of them names: its output states no look. A caller that knows only the
    /// type gives no key, and gets the look of the first output of the type.
    pub fn of_track<'a>(
        looks: impl IntoIterator<Item = &'a Self>,
        track_key: Option<u64>,
        (bundle, krate, path): (&[u8], &FullVersionOwned, &str),
    ) -> Option<&'a LookOwned> {
        let mut first: Option<&Self> = None;
        for look in looks {
            if look.path != path || look.krate.crate_id != krate.crate_id || look.bundle != bundle {
                continue;
            }
            if let Some(key) = track_key {
                if key == look.track_key {
                    return Some(&look.look);
                }
            } else if first.is_none_or(|first| look.place < first.place) {
                first = Some(look);
            }
        }
        first.map(|look| &look.look)
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use ww_version::VersionOwned;

    use super::*;
    use crate::LookPart;

    fn krate(id: &str) -> FullVersionOwned {
        FullVersionOwned::new(id.into(), VersionOwned::new(1, 0, 0))
    }

    /// The look of the output at `track_key`, which is its key too, with the line `line`.
    fn of(track_key: u16, line: &str) -> RunLookOwned {
        RunLookOwned {
            run_record: [7; 16],
            run_nonce: 3,
            output: format!("output {track_key}"),
            place: track_key,
            track_key: track_key.into(),
            bundle: vec![1; 8],
            krate: krate("uart"),
            path: "Byte".into(),
            look: LookOwned::line(line),
        }
    }

    #[test]
    fn a_look_reads_back_as_it_was_kept() {
        let look = of(5, "{value:x}");
        let bytes = look.to_ww_bytes_owned().expect("writes");
        assert_eq!(RunLookOwned::read(&bytes), Ok(look.clone()));
        assert!(look.is_of(&[7; 16], 3));
        assert!(!look.is_of(&[7; 16], 4), "another run of the same record");
        assert!(!look.is_of(&[8; 16], 3), "a run of another record");
    }

    #[test]
    fn a_look_that_nobody_could_show_is_refused() {
        let bytes = of(5, "{value").to_ww_bytes_owned().expect("writes");
        assert_eq!(RunLookOwned::read(&bytes), Err(LookError::Part(LookPart::Line)));
        assert!(
            matches!(RunLookOwned::read(bytes.get(..4).expect("longer")), Err(LookError::Malformed(_))),
            "cut short"
        );
    }

    #[test]
    fn a_typed_item_is_a_look_by_its_crate_path_and_line() {
        assert!(is_run_look("eventfull_look", "RunLook", Some(VERSION)));
        assert!(is_run_look("eventfull_look", "RunLook", Some(VERSION.next_revision())));
        assert!(!is_run_look("eventfull_look", "RunLook", Some(VERSION.next_line())));
        assert!(!is_run_look("eventfull_look", "RunLook", None), "no wire stated");
        assert!(!is_run_look("eventfull_look", "Look", Some(VERSION)));
        assert!(!is_run_look("other", "RunLook", Some(VERSION)));
    }

    #[test]
    fn a_track_is_shown_by_its_own_output_alone() {
        // a file gives them in any order
        let looks = [of(6, "second"), of(5, "first")];
        let uart = krate("uart");
        let line = |key, ty| RunLookOwned::of_track(&looks, key, ty).map(|look| look.line.as_str());
        let byte = (&[1; 8][..], &uart, "Byte");
        assert_eq!(line(Some(6), byte), Some("second"));
        assert_eq!(line(Some(9), byte), None, "a track whose output states no look");
        assert_eq!(line(None, byte), Some("first"), "only the type is known");
        assert_eq!(line(Some(6), (&[1; 8], &uart, "Frame")), None, "another type");
        assert_eq!(line(Some(6), (&[2; 8], &uart, "Byte")), None, "the type of another bundle");
        assert_eq!(line(Some(6), (&[1; 8], &krate("spi"), "Byte")), None, "the type of another crate");
    }
}
