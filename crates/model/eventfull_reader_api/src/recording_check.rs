//! What the recordings of a file must be, and what of them can be asked for.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_feed_api::{BUNDLES_BYTES_MAX, BUNDLES_MAX, BundleOwned, TRACKS_MAX};
use eventfull_look::{ShowError, Shower, find_stored};
use eventfull_module_api::misleads;
use eventfull_table_api::{Breach, NAME_MAX, Tally, What, at_most, require};
use eventfull_time::Clock;
use shrink_wrap::prelude::*;
use ww_self::TypeOwned;
use ww_tape::bank::LevelsDefOwned;
use ww_tape::levels::{BankError, BankShape};
use ww_tape::{ClockNum, Describe, DescribeOwned, ItemsOwned, TrackKind, TrackKindOwned, TypeRefOwned, TypedItemOwned};

use crate::{
    ABOUT_BYTES_MAX, Amount, DateTime, FoundClockOwned, FoundOwned, FoundTrackOwned, RecordingOwned, SIGNAL_TEXT_MAX, StartOwned,
    WantedOwned, WantedRecordingOwned,
};

/// The nanoseconds of a day.
const DAY: u64 = 86_400_000_000_000;

impl RecordingOwned {
    /// Whether it can be a recording: every number, text, type and definition of it.
    pub(crate) fn check(&self, tally: &mut Tally) -> Result<(), Breach> {
        named(tally, What::Recording, &self.name)?;
        tally.conditions(&self.conditions)?;
        if let Some(start) = &self.start {
            start.check(tally)?;
        }
        let clocks = check_clocks(tally, &self.clocks)?;
        let bundles = check_bundles(&self.bundles)?;
        if let Some(about) = &self.about {
            check_about(about, &self.bundles)?;
        }
        self.check_tracks(tally, &clocks, &bundles)
    }

    fn check_tracks(&self, tally: &mut Tally, clocks: &BTreeSet<ClockNum>, bundles: &BTreeSet<&[u8]>) -> Result<(), Breach> {
        require(!self.tracks.is_empty(), Breach::TooFew(What::Track))?;
        at_most(What::Track, self.tracks.len(), TRACKS_MAX)?;
        let (mut numbers, mut ids) = (BTreeSet::new(), BTreeSet::new());
        for track in &self.tracks {
            named(tally, What::Track, &track.def.label)?;
            require(numbers.insert(track.def.number), Breach::Twice(What::Track))?;
            require(ids.insert(track.check()?), Breach::Twice(What::Track))?;
            require(clocks.contains(&track.def.clock), Breach::NoPlace(What::Clock))?;
            require(track.bundle().is_none_or(|hash| bundles.contains(hash)), Breach::NoPlace(What::Bundle))?;
        }
        Ok(())
    }
}

/// Counts a text that may be empty: then there is none.
fn named(tally: &mut Tally, what: What, name: &str) -> Result<(), Breach> {
    if name.is_empty() {
        Ok(())
    } else {
        tally.text(what, name, NAME_MAX)
    }
}

impl StartOwned {
    fn check(&self, tally: &mut Tally) -> Result<(), Breach> {
        match self {
            Self::Utc { .. } => Ok(()),
            Self::Local { date_time: DateTime { time, .. }, zone } => {
                require(time.value < DAY, Breach::Number(What::Start))?;
                zone.as_ref().map_or(Ok(()), |zone| tally.text(What::Start, zone, NAME_MAX))
            }
            Self::Unknown(_) => Err(Breach::Newer(What::Start)),
        }
    }
}

/// The numbers of `clocks`, each of them one that keeps time.
fn check_clocks(tally: &mut Tally, clocks: &[FoundClockOwned]) -> Result<BTreeSet<ClockNum>, Breach> {
    at_most(What::Clock, clocks.len(), TRACKS_MAX)?;
    let (mut numbers, mut keys) = (BTreeSet::new(), BTreeSet::new());
    for found in clocks {
        named(tally, What::Clock, &found.clock.label)?;
        require(numbers.insert(found.number), Breach::Twice(What::Clock))?;
        require(keys.insert(found.clock.key.0), Breach::Twice(What::Clock))?;
        require(Clock::try_from(&found.clock).is_ok(), Breach::Unfit(What::Clock))?;
    }
    Ok(numbers)
}

/// The hashes of `bundles`, each the hash of its bytes.
fn check_bundles(bundles: &[BundleOwned]) -> Result<BTreeSet<&[u8]>, Breach> {
    at_most(What::Bundle, bundles.len(), BUNDLES_MAX)?;
    let bytes = bundles.iter().fold(0, |sum: usize, bundle| sum.saturating_add(bundle.bytes.len()));
    at_most(What::Definition, bytes, BUNDLES_BYTES_MAX)?;
    let mut hashes = BTreeSet::new();
    for bundle in bundles {
        require(bundle.hash == ww_self::signature::api_hash(&bundle.bytes), Breach::Unfit(What::Bundle))?;
        require(hashes.insert(bundle.hash.as_slice()), Breach::Twice(What::Bundle))?;
    }
    Ok(hashes)
}

/// Whether `about` is a whole value of a type that one of `bundles` defines.
fn check_about(about: &TypedItemOwned, bundles: &[BundleOwned]) -> Result<(), Breach> {
    at_most(What::About, about.value.len(), ABOUT_BYTES_MAX)?;
    let TypeRefOwned { bundle: hash, krate, path, .. } = &about.ty;
    let bundle = bundles.iter().find(|bundle| bundle.hash == *hash).ok_or(Breach::NoPlace(What::About))?;
    let Ok(bundle) = ww_self::snapshot::decode(&bundle.bytes) else {
        return Err(Breach::Unfit(What::Bundle));
    };
    let index = find_stored(&bundle, krate, path).ok_or(Breach::NoPlace(What::About))?;
    let ty = TypeOwned::OutOfLine { type_idx: UNib32(index) };
    let whole = Shower::new(Arc::new(bundle), ty, None).and_then(|shower| shower.check(&about.value));
    whole.map_err(|why| match why {
        ShowError::Bundle(_) => Breach::Unfit(What::Bundle),
        ShowError::Type(_) | ShowError::Undefined(_) => Breach::NoPlace(What::About),
        _ => Breach::Unfit(What::About),
    })
}

impl FoundTrackOwned {
    /// What tells the track from every other, once its definition is right.
    fn check(&self) -> Result<u64, Breach> {
        require(!matches!(self.amount, Some(Amount::Unknown(_))), Breach::Newer(What::Track))?;
        let unfit = Breach::Unfit(What::Track);
        // the rules of a definition are those of its record
        let Ok(record) = DescribeOwned::Track(self.def.clone()).to_ww_bytes_owned() else {
            return Err(unfit);
        };
        let Ok(describe) = Describe::from_ww_bytes(&record) else {
            return Err(unfit);
        };
        require(ww_tape::open::check_definition(&describe).is_ok(), unfit)?;
        let Describe::Track(def) = describe else { return Err(unfit) };
        if let TrackKind::Levels(bank) = &def.kind {
            // a bank may name levels of a later version, and no change of it would be read
            BankShape::of(bank).map_err(|error| match error {
                BankError::Levels { .. } => Breach::Newer(What::Track),
                _ => unfit,
            })?;
        }
        if let TrackKindOwned::Levels(bank) = &self.def.kind {
            require(
                texts(bank).all(|text| text.len() <= SIGNAL_TEXT_MAX && !text.contains(misleads)),
                Breach::Text(What::Track),
            )?;
        }
        Ok(def.id().get())
    }

    /// The hash of the bundle that defines its items, where they have a type.
    fn bundle(&self) -> Option<&[u8]> {
        let hash = match &self.def.items {
            ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. } => &ty.bundle,
            ItemsOwned::WireWeaver { bundle, .. } => bundle,
            _ => return None,
        };
        Some(hash)
    }
}

/// Every text of a bank of digital signals. Any of them may be empty.
fn texts(bank: &LevelsDefOwned) -> impl Iterator<Item = &String> {
    let scopes = bank.scopes.iter().flat_map(|scope| [&scope.name, &scope.kind]);
    let values = bank.value_names.iter().flat_map(|values| &values.names).map(|value| &value.name);
    let signals = bank.signals.iter().map(|signal| &signal.type_name);
    signals.chain(scopes).chain(bank.names.iter().map(|name| &name.name)).chain(values)
}

impl WantedOwned {
    /// Whether all of it was `found`, and each place is named once, in order.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, found: &FoundOwned) -> Result<(), Breach> {
        require(!self.parts.is_empty() || !self.recordings.is_empty(), Breach::TooFew(What::Table))?;
        require(self.parts.is_sorted_by(|a, b| a < b), Breach::Unfit(What::Table))?;
        let there = self.parts.iter().all(|part| usize::from(*part) < found.parts.len());
        require(there, Breach::NoPlace(What::Table))?;
        require(self.recordings.is_sorted_by(|a, b| a.recording < b.recording), Breach::Unfit(What::Recording))?;
        for wanted in &self.recordings {
            let recording = found.recordings.get(usize::from(wanted.recording)).ok_or(Breach::NoPlace(What::Recording))?;
            wanted.check(recording)?;
        }
        Ok(())
    }
}

impl WantedRecordingOwned {
    fn check(&self, recording: &RecordingOwned) -> Result<(), Breach> {
        require(!self.tracks.is_empty(), Breach::TooFew(What::Track))?;
        require(self.tracks.is_sorted_by(|a, b| a < b), Breach::Unfit(What::Track))?;
        let there: BTreeSet<_> = recording.tracks.iter().map(|track| track.def.number).collect();
        require(self.tracks.iter().all(|track| there.contains(track)), Breach::NoPlace(What::Track))
    }
}
