//! The units a producer names on its tracks, and the definitions its run carries of them (AX-41): the file alone says
//! what a track's unit is.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use eventfull_store::RunOptions;
use eventfull_store::describe::Described;
use exact_units::Fixed;
use exact_units::prefix::One;
use exact_units::units::{Decibel, Hertz};
use shrink_wrap::prelude::*;
use ww_self::ApiBundleOwned;
use eventfull_field::find_stored;
use ww_tape::{ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// The bundle of [`Units`], made from the source when the crate compiles.
mod bundle {
    ww_api::source_bundle!();
}

/// The crate the units are of.
const UNITS_CRATE: &str = "exact_units";

/// Names each unit a producer gives a track: the bundle holds the definition of every type a field names.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Units {
    /// The coordinate of a frequency axis.
    pub frequency: Fixed<Hertz, One, f64>,
    /// The value of a level.
    pub level: Fixed<Decibel, One, f64>,
}

/// The version of `exact_units` the bundle defines its units at; None where the bundle does not name the crate.
static VERSION: LazyLock<Option<FullVersionOwned>> = LazyLock::new(|| {
    let bundle = ww_self::snapshot::decode(bundle::SOURCE_BUNDLE).ok()?;
    bundle.ext_crates.into_iter().find(|krate| krate.crate_id == UNITS_CRATE)
});

/// Unit `name` of `exact_units`, defined by the bundle [`carry_units`] gives a run.
fn unit(name: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: bundle::SOURCE_API_HASH.to_vec(),
        krate: VERSION
            .clone()
            .unwrap_or_else(|| FullVersionOwned::new(UNITS_CRATE.into(), VersionOwned::new(0, 0, 0))),
        path: format!("units::{name}"),
        wire: None,
    }
}

/// Hertz, the unit of a frequency axis. A run that names it takes [`carry_units`].
pub fn hz_unit() -> TypeRefOwned {
    unit("Hertz")
}

/// Decibels, the unit of a level. A run that names it takes [`carry_units`].
pub fn db_unit() -> TypeRefOwned {
    unit("Decibel")
}

/// Gives the run `options` begin the definitions of [`hz_unit`] and [`db_unit`].
pub fn carry_units(options: &mut RunOptions) {
    push(options, &bundle::SOURCE_API_HASH, bundle::SOURCE_BUNDLE);
}

/// Gives the run `options` begin the definitions its input's run holds of the types track `def` names: its items, its
/// unit and those of its axes. A track that passes a type on passes its definition on.
pub fn carry(def: &TrackDefOwned, bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>, options: &mut RunOptions) {
    let api = match &def.items {
        ItemsOwned::WireWeaver { bundle, .. } => Some(bundle),
        _ => None,
    };
    for hash in named_types(def).map(|ty| &ty.bundle).chain(api) {
        if let Some(bytes) = bundles.get(hash) {
            push(options, hash, bytes);
        }
    }
}

/// Every type track `def` names by reference: its items' type or unit, and the units of its axes.
pub fn named_types(def: &TrackDefOwned) -> impl Iterator<Item = &TypeRefOwned> {
    let items = match &def.items {
        ItemsOwned::ShrinkWrap(ty) => Some(ty),
        ItemsOwned::WireWeaver { item, .. } => item.as_ref(),
        ItemsOwned::Numbers { unit, .. } => unit.as_ref(),
        _ => None,
    };
    let axes = match &def.kind {
        TrackKindOwned::Series(grid) => grid.axes.as_slice(),
        _ => &[],
    };
    items.into_iter().chain(axes.iter().filter_map(|axis| axis.unit.as_ref()))
}

/// The types run `described` names whose definition its file does not hold, each once.
///
/// They are of its tracks' items, their units and axes, and of its record's settings. Empty for a run whose file alone says what every type is.
///
/// Decodes each bundle named once: for a test of a writer, not for a frame.
pub fn undefined_types(described: &Described) -> Vec<TypeRefOwned> {
    let settings = described.run.iter().filter_map(|run| run.settings.as_ref()).map(|item| &item.ty);
    let mut read: BTreeMap<&[u8], Option<ApiBundleOwned>> = BTreeMap::new();
    let mut undefined: Vec<TypeRefOwned> = Vec::new();
    for ty in described.tracks.values().flat_map(named_types).chain(settings) {
        let bundle = read.entry(&ty.bundle).or_insert_with(|| {
            let bytes = described.bundles.get(&ty.bundle)?;
            ww_self::snapshot::decode(bytes).ok()
        });
        let defined = bundle.as_ref().is_some_and(|b| find_stored(b, &ty.krate, &ty.path).is_some());
        if !defined && !undefined.contains(ty) {
            undefined.push(ty.clone());
        }
    }
    undefined
}

/// Adds bundle `bytes` of hash `hash`, unless `options` hold it.
fn push(options: &mut RunOptions, hash: &[u8], bytes: &[u8]) {
    if options.bundles.iter().all(|(held, _)| held != hash) {
        options.bundles.push((hash.to_vec(), bytes.to_vec()));
    }
}
