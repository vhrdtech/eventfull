//! The contract of eventfull: every type a store, a file, a widget and a tool share, as wire_weaver types.
//!
//! - Identity: a [TrackIdentity] is a key plus declared [Dimension]s, its [TrackId] the same hash ww_tape uses.
//! - Tracks: ww_tape's `TrackDef` defines a track (identity, clock, item type); its [TrackKind] says whether it is
//!   [events](EventsDef) or a fixed-rate [series](GridDef).
//! - Runs: a [RunRecord] says what a producer run was, its [RunId] is the record's hash plus a nonce (R4).
//!   A [StoreNote] says what the store saw. ww_tape's close records end each write session of its pieces.
//! - Facts: a [Fact] says something about a run after its record, by an actor at a wall time: a [Put] shows the run
//!   over tracks above the puts it names by [FactRef], a [Withdraw] takes one back, and [FactKind] says when a writer
//!   aborted, closed or a recovery ended the run. Facts are records of the store's fact track, read in chain order.
//! - The user log: [Op]s of [Change]s with stored inverses, [UserItem]s placed by an [Anchor] on the clock of what
//!   they point at, with an optional exact [ItemRef] (R3); [Marker] and [Label] payloads.
//! - Hints: [TrackHints] a producer gives one of its tracks (place, shown, size class), a [HintedTrack] in its run.
//! - Time: `eventfull_time`'s own types, which carry their wire form (re-exported here).
//! - Media: [MediaRef] and the [Frame] item of a frame index.
//!
//! Item types come from wire_weaver bundles, named by a [TypeRef]; there is no value type model of eventfull's own.
//! The crate does no I/O.
//!
//! The types are on wire_weaver's wire version [VERSION], `w0.0`: the design line, checked by the evolution test
//! but without a saved snapshot until the move to `w1.0`. [BUNDLE] is the crate's API bundle, made from its source
//! at build time, and [API_HASH] its hash, which [type_ref]s to this crate's types name.
#![cfg_attr(not(feature = "std"), no_std)]

mod fact;
mod hints;
mod ids;
mod media;
mod run;
mod user;

/// The time model, with its wire forms (feature `shrink_wrap` of `eventfull_time`).
pub use eventfull_time;
pub use eventfull_time::{
    At, ClockDef, ClockKey, ClockMapDef, ClockOrigin, ClockSpan, MapSegment, Period, Rate, Resolution, Tick, TickSpan, Ticks,
};
pub use fact::{Fact, FactKind, FactRef, Put, Withdraw};
pub use hints::{HintedTrack, PlaceHint, ShownHint, SizeClass, TrackHints};
pub use ids::{BlobRef, ContentHash, ItemRef, RunId, TrackId, TrackIdentity};
pub use media::{Frame, MediaRef, MediaStream};
pub use run::{
    ChainEntry, ChainRef, ChunkVerdictKind, ChunkVerdictRecord, Declared, InputCheckpoint, InputRead, LineageOff, LiveLogMark, OpenRead,
    OriginStretch, Producer, RangeHashed, RepeatedSequence, RunManifest, RunRecord, StoreNote, TrackRead, Unfolded,
};
pub use user::{ActorDef, ActorId, ActorKind, Anchor, Change, Colour, Label, Marker, MarkerKind, Op, OpId, OpKind, Place, UserItem};

#[cfg(feature = "std")]
pub use eventfull_time::{ClockDefOwned, ClockMapDefOwned};
#[cfg(feature = "std")]
pub use fact::{FactKindOwned, FactOwned, PutOwned, WithdrawOwned};
#[cfg(feature = "std")]
pub use ids::TrackIdentityOwned;
#[cfg(feature = "std")]
pub use media::{MediaRefOwned, MediaStreamOwned};
#[cfg(feature = "std")]
pub use run::{
    ChainEntryOwned, DeclaredOwned, InputReadOwned, ProducerOwned, RepeatedSequenceOwned, RunManifestOwned, RunRecordOwned, TrackReadOwned,
};
#[cfg(feature = "std")]
pub use user::{ActorDefOwned, AnchorOwned, ChangeOwned, LabelOwned, MarkerOwned, OpKindOwned, OpOwned, UserItemOwned};

/// Track kinds as ww_tape defines them: events with ends and flags, or a fixed-rate series.
pub use ww_tape::summary::SeriesSummarySpec;
/// Track and type identity as ww_tape defines it: one definition for a tape and a store.
pub use ww_tape::{Dimension, TypeRef, TypedItem, track_id, track_key};
#[cfg(feature = "std")]
pub use ww_tape::{DimensionOwned, TypeRefOwned, TypedItemOwned};
pub use ww_tape::{Element, ElementDesc, Ends, EventsDef, GridDef, Items, SampleShape, SeriesGrid, TrackKind};
#[cfg(feature = "std")]
pub use ww_tape::{GridDefOwned, ItemsOwned, TrackKindOwned};
pub use ww_version::{FullVersion, Version, WireVersion};

/// Wire version of this crate's types, as `[package.metadata.wire_weaver]` declares it.
pub const VERSION: WireVersion = WireVersion::new(0, 0);

/// This crate's API bundle (`ww_self` `ApiBundle`) in shrink_wrap, made from its source when it is built: what a
/// file's describe carries so a reader knows eventfull's types without this crate.
pub const BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundle.bin"));

/// ApiHash of [BUNDLE] (`ww_self::signature::api_hash`), as `ww_tape`'s `Describe::Bundle` and `TypeRef` name it.
pub const API_HASH: [u8; 8] = include!(concat!(env!("OUT_DIR"), "/api_hash.rs"));

/// This crate and its version, as [TypeRef]s to its types name it.
pub fn crate_version() -> FullVersion<'static> {
    FullVersion::new(env!("CARGO_PKG_NAME"), Version::new(MAJOR, MINOR, PATCH))
}

const MAJOR: u32 = parse(env!("CARGO_PKG_VERSION_MAJOR"));
const MINOR: u32 = parse(env!("CARGO_PKG_VERSION_MINOR"));
const PATCH: u32 = parse(env!("CARGO_PKG_VERSION_PATCH"));

const fn parse(s: &str) -> u32 {
    let mut n = 0;
    let mut b = s.as_bytes();
    while let [d, rest @ ..] = b {
        n = n * 10 + (*d - b'0') as u32;
        b = rest;
    }
    n
}

/// A [TypeRef] to the type at `path` in this crate (`RunRecord`, `Marker`).
pub fn type_ref(path: &str) -> TypeRef<'_> {
    TypeRef {
        bundle: RefVec::new_bytes(&API_HASH),
        krate: crate_version(),
        path,
    }
}

use shrink_wrap::prelude::RefVec;
