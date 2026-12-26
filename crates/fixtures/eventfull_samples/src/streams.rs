//! Tracks of a WireWeaver API's streams that name no item type: the run's bundle and the track's path tell it.
//!
//! The API is the crate of [bundled] with streams at its root: `level` ([LEVEL]), plain `u16`s, and
//! `ports`, an array of ports with a stream `msgs` ([MSGS]) of [Msg](eventfull_datagen::bundled::Msg) each.
//!
//! [metered] is another API, of observed properties: `channel`, an array with a voltage ([VOLTAGE]) and a plain count
//! ([COUNT]) each.

use eventfull_core::{ClockSpan, RunId, TickSpan, TrackId};
use eventfull_datagen::{bundled, revised};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions, Store};
use eventfull_time::Tick;
use shrink_wrap::UNib32;
use shrink_wrap::prelude::*;
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType};
use ww_self::{
    ApiBundleOwned, ApiItemKindOwned, ApiItemOwned, ApiLevelLocationOwned, ApiLevelOwned, GenericArgOwned, Multiplicity, PropertyAccess,
    TypeLocationOwned, TypeOwned,
};
use ww_tape::{Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, WireVersion};
use ww_version::{FullVersionOwned, VersionOwned};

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
/// The path of the property `voltage` of channel 2 of [metered], a `Fixed<Volt, Micro, i64>`.
pub const VOLTAGE: [u32; 3] = [0, 2, 0];
/// The path of the property `count` of channel 2 of [metered], a `u16`.
pub const COUNT: [u32; 3] = [0, 2, 1];
/// The label of the track [write_voltages] writes.
pub const VOLTAGE_LABEL: &str = "adc.vdda";
/// The values of that track in microvolts, [STEP] ticks apart.
pub const MICROVOLTS: [i64; 3] = [3_300_000, 3_250_000, -1_500_000];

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

/// The crate of the API of [metered].
pub fn meter() -> FullVersionOwned {
    FullVersionOwned::new("meter".into(), VersionOwned::new(0, 1, 0))
}

/// The bundle of an API of observed properties, over the definitions of `units`, the bundle of `exact_units`.
///
/// # Panics
///
/// If `units` does not define `Fixed` and its arguments.
pub fn metered(units: &ApiBundleOwned) -> Vec<u8> {
    let mut b = units.clone();
    let own = UNib32(u32::try_from(b.ext_crates.len()).expect("a few crates"));
    b.ext_crates.push(meter());
    b.set_crate_wire(own.0, Some(bundled::WIRE));
    let named = |name: &str| {
        let at = units.types.iter().position(|kept| match kept {
            TypeLocationOwned::InLine { ty: TypeOwned::Struct(def), .. } => def.ident == name,
            _ => false,
        });
        UNib32(u32::try_from(at.expect("exact_units defines it")).expect("a few types"))
    };
    let number = |base| TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base));
    let argument = |name| GenericArgOwned::Type(TypeOwned::OutOfLine { type_idx: named(name) });
    let voltage = TypeOwned::Instance {
        type_idx: named("Fixed"),
        args: vec![
            argument("Volt"),
            argument("Micro"),
            GenericArgOwned::Type(number(NumericBaseType::I64)),
            argument("Unbounded"),
        ],
    };
    let property = |ty| ApiItemKindOwned::Property {
        ty,
        access: PropertyAccess::ReadOnly { observe: true },
        write_err_ty: None,
        errors: None,
        batched: None,
    };
    let channel = ApiLevelOwned {
        trait_name: "Channel".into(),
        crate_idx: own,
        items: vec![
            item(VOLTAGE[2], "voltage", property(voltage), Multiplicity::Flat),
            item(COUNT[2], "count", property(number(NumericBaseType::U16)), Multiplicity::Flat),
        ],
        ..b.root.clone()
    };
    b.traits.push(ApiLevelLocationOwned::InLine { level: channel, crate_idx: own });
    let trait_idx = UNib32(u32::try_from(b.traits.len() - 1).expect("a few traits"));
    b.root.crate_idx = own;
    b.root.items = vec![item(
        VOLTAGE[0],
        "channel",
        ApiItemKindOwned::Trait { trait_idx, omitted: None },
        Multiplicity::Array { index_type_idx: None },
    )];
    ww_self::snapshot::encode(&b).expect("a bundle encodes")
}

/// The items of the property at `path` of [metered], named by the bundle hash `bundle`; no item type.
pub fn metered_items(bundle: &[u8], path: &[u32]) -> ItemsOwned {
    let path = path.iter().copied().map(UNib32).collect();
    ItemsOwned::WireWeaver {
        api: meter(),
        bundle: bundle.to_vec(),
        path,
        keys: vec![],
        item: None,
        wire: Some(bundled::WIRE),
    }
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
    let bundle = bundle(Some(bundled::WIRE));
    let items = items(&ww_self::signature::api_hash(&bundle), &LEVEL, Some(bundled::WIRE));
    let payloads = LEVELS.iter().map(SerializeShrinkWrapOwned::to_ww_bytes_owned);
    write(
        store,
        ("streams", LABEL),
        (bundle, items),
        payloads.collect::<Result<_, _>>().map_err(SampleError::Bytes)?,
    )
}

/// As [write_run], a run that carries [metered] over `units` and holds the property [VOLTAGE], its [MICROVOLTS].
///
/// # Errors
///
/// The store refused the run.
pub fn write_voltages(store: &Store, units: &ApiBundleOwned) -> Result<(RunId, TrackId), SampleError> {
    let bundle = metered(units);
    let items = metered_items(&ww_self::signature::api_hash(&bundle), &VOLTAGE);
    // a Fixed is written as the number it is stored as
    let payloads = MICROVOLTS.iter().map(SerializeShrinkWrapOwned::to_ww_bytes_owned);
    write(
        store,
        ("metered", VOLTAGE_LABEL),
        (bundle, items),
        payloads.collect::<Result<_, _>>().map_err(SampleError::Bytes)?,
    )
}

/// Writes a closed run of `producer` that carries `bundle` and holds `payloads` as `items` in a track `label`.
fn write(
    store: &Store,
    (producer, label): (&str, &str),
    (bundle, items): (Vec<u8>, ItemsOwned),
    payloads: Vec<Vec<u8>>,
) -> Result<(RunId, TrackId), SampleError> {
    let mut options = RunOptions::deterministic();
    let hash = ww_self::signature::api_hash(&bundle);
    options.bundles.push((hash.to_vec(), bundle));
    let mut made_by = record();
    producer.clone_into(&mut made_by.producer.id);
    let mut w = store.begin_run(&made_by, options)?;
    let def = TrackDefOwned {
        items,
        label: label.into(),
        key: ww_tape::track_key(0x57e, &[ww_tape::Segment::Name(label)]),
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        ..crate::frames::frames_def(w.add_clock(&ns_clock()?)?)
    };
    let mut track = w.add_events_track(&def)?;
    let mut end = 0;
    for payload in payloads {
        track.push(Tick(end), Tick(end), 0, &payload)?;
        end += STEP;
    }
    drop(track);
    let run = w.close(CloseAs::Closed)?.id;
    let track = track_def_id(&def);
    let span = TickSpan::new(Tick(0), Tick(end)).ok_or(SampleError::Empty)?;
    store.put(run, &[track], Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
    Ok((run, track))
}
