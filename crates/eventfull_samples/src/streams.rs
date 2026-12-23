//! Tracks of a WireWeaver API's streams that name no item type: the run's bundle and the track's path tell it.
//!
//! The API is the crate of [bundled] with streams at its root: `level` ([LEVEL]), plain `u16`s, and
//! `ports`, an array of ports with a stream `msgs` ([MSGS]) of [Msg](eventfull_datagen::bundled::Msg) each.

use eventfull_core::{ClockSpan, RunId, TickSpan, TrackId};
use eventfull_datagen::{bundled, revised};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions, Store};
use eventfull_time::Tick;
use shrink_wrap::UNib32;
use shrink_wrap::prelude::*;
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType};
use ww_self::{ApiItemKindOwned, ApiItemOwned, ApiLevelLocationOwned, ApiLevelOwned, Multiplicity, TypeOwned};
use ww_tape::{Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, WireVersion};

use crate::{HOST, SampleError, ns_clock, record};

/// The path of the stream `level`.
pub const LEVEL: [u32; 1] = [3];
/// The path of the stream `msgs` of port 7.
pub const MSGS: [u32; 3] = [4, 7, 1];
/// The label of the track [write_run] writes.
pub const LABEL: &str = "level";
/// The values of that track, [STEP] ticks apart.
pub const LEVELS: [u16; 3] = [300, 301, 65_535];
/// Ticks between two of [LEVELS].
pub const STEP: i64 = 40;

fn item(id: u32, ident: &str, kind: ApiItemKindOwned, multiplicity: Multiplicity) -> ApiItemOwned {
    ApiItemOwned {
        id: UNib32(id),
        kind,
        multiplicity,
        since: None,
        ident: ident.into(),
        docs: vec![],
        optional: None,
        meta: None,
        identity: None,
    }
}

/// The API's bundle, stating wire `wire`.
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn bundle(wire: Option<WireVersion>) -> Vec<u8> {
    revised::encoded(|b| {
        b.wire = wire;
        let numbers = TypeOwned::NumericAny(NumericAnyTypeOwned::Base(NumericBaseType::U16));
        let msg = TypeOwned::OutOfLine { type_idx: UNib32(0) };
        let ports = ApiItemKindOwned::Trait { trait_idx: UNib32(0), omitted: None };
        let port = ApiLevelOwned {
            trait_name: "Port".into(),
            items: vec![item(
                1,
                "msgs",
                ApiItemKindOwned::Stream { ty: msg, is_up: true },
                Multiplicity::Flat,
            )],
            ..b.root.clone()
        };
        b.traits = vec![ApiLevelLocationOwned::InLine { level: port, crate_idx: UNib32(0) }];
        b.root.items = vec![
            item(LEVEL[0], "level", ApiItemKindOwned::Stream { ty: numbers, is_up: true }, Multiplicity::Flat),
            item(MSGS[0], "ports", ports, Multiplicity::Array { index_type_idx: None }),
        ];
    })
}

/// The items of the stream at `path` of the API, named by the bundle hash `bundle` and stated as wire `wire`; no item
/// type.
pub fn items(bundle: &[u8], path: &[u32], wire: Option<WireVersion>) -> ItemsOwned {
    ItemsOwned::WireWeaver {
        api: bundled::krate(),
        bundle: bundle.to_vec(),
        path: path.iter().copied().map(UNib32).collect(),
        keys: vec![],
        item: None,
        wire,
    }
}

/// Writes a closed run into `store` that carries [bundle] and holds the stream [LEVEL], [LEVELS] from tick 0 of the
/// 1 ns clock, put on the timeline: the run and its track.
///
/// # Errors
///
/// The store refused the run.
pub fn write_run(store: &Store) -> Result<(RunId, TrackId), SampleError> {
    let mut options = RunOptions::deterministic();
    let bundle = bundle(Some(bundled::WIRE));
    let hash = ww_self::signature::api_hash(&bundle);
    options.bundles.push((hash.to_vec(), bundle));
    let mut streams = record();
    "streams".clone_into(&mut streams.producer.id);
    let mut w = store.begin_run(&streams, options)?;
    let def = TrackDefOwned {
        items: items(&hash, &LEVEL, Some(bundled::WIRE)),
        label: LABEL.into(),
        key: ww_tape::track_key(0x57e, &[ww_tape::Segment::Name(LABEL)]),
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        ..crate::frames::frames_def(w.add_clock(&ns_clock()?)?)
    };
    let mut levels = w.add_events_track(&def)?;
    let mut end = 0;
    for level in LEVELS {
        let payload = level.to_ww_bytes_owned().map_err(SampleError::Bytes)?;
        levels.push(Tick(end), Tick(end), 0, &payload)?;
        end += STEP;
    }
    drop(levels);
    let run = w.close(CloseAs::Closed)?.id;
    let track = track_def_id(&def);
    let span = TickSpan::new(Tick(0), Tick(end)).ok_or(SampleError::Empty)?;
    store.put(run, &[track], Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
    Ok((run, track))
}
