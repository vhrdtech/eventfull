//! Tracks of a WireWeaver API's streams that name no item type: the run's bundle and the track's path tell it.
//!
//! The API is the crate of [bundled] with streams at its root: `level` ([LEVEL]), plain `u16`s, and
//! `ports`, an array of ports with a stream `msgs` ([MSGS]) of [Msg](eventfull_datagen::bundled::Msg) each.
//!
//! [metered] is another API, of observed properties: `channel`, an array with a voltage ([VOLTAGE]) and a plain count
//! ([COUNT]) each, and a struct ([SAMPLED]) of a sequence number and a level, [Sampled].
//!
//! [write_readings] writes a stream of a struct with several numbers, [Reading].

use eventfull_core::{ClockSpan, RunId, TickSpan, TrackId};
use eventfull_datagen::{bundled, revised};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, EventsWriter, RunOptions, Store, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType};
use ww_self::{
    ApiBundleOwned, ApiItemKindOwned, ApiItemOwned, ApiLevelLocationOwned, ApiLevelOwned, FieldsOwned, GenericArgOwned, ItemStructOwned,
    Length, Multiplicity, PropertyAccess, TypeLocationOwned, TypeOwned,
};
use ww_tape::{Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, WireVersion};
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

/// The path of the property `sampled` of channel 2 of [metered], a [Sampled].
pub const SAMPLED: [u32; 3] = [0, 2, 2];
/// The label of the track [write_sampled] writes.
pub const SAMPLED_LABEL: &str = "adc.sampled";
/// What that track holds, [STEP] ticks apart: the sequence number wraps.
pub const SAMPLES: [Sampled; 3] = [
    Sampled { number: u32::MAX, level: 0.5 },
    Sampled { number: 0, level: 0.25 },
    Sampled { number: 1, level: -0.5 },
];

/// The path of the stream of [Reading]s in the API of [write_readings].
pub const READINGS: [u32; 1] = [5];
/// The label of the track [write_readings] writes.
pub const READINGS_LABEL: &str = "meter.reading";
/// The paths of the numbers in a [Reading], in the order it declares them.
pub const READING_NUMBERS: [&str; 6] = ["vbus", "current", "axis.x", "axis.y", "phases.0", "phases.1"];

/// What a meter says at once: a number that may be missing, one that never is, a struct and an array of them, and a flag.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Reading {
    /// None while nothing is plugged in.
    pub vbus: Option<f32>,
    /// The current.
    pub current: f32,
    /// Where it points.
    pub axis: Axis,
    /// A level per phase.
    pub phases: [u8; 2],
    /// Whether it is on.
    pub on: bool,
}

/// See [Reading].
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Axis {
    /// To the right.
    pub x: f32,
    /// Up.
    pub y: f32,
}

/// A level with its running number, which [metered] describes as a `Seq<Item, u32>`.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Sampled {
    /// Counts the samples, and wraps.
    pub number: u32,
    /// What was measured.
    pub level: f32,
}

/// A reading at `vbus` and `current`, the rest the same in each.
pub fn reading(vbus: Option<f32>, current: f32) -> Reading {
    Reading {
        vbus,
        current,
        axis: Axis { x: 1.0, y: -1.0 },
        phases: [3, 4],
        on: true,
    }
}

/// The bundle of an API whose stream [READINGS] sends [Reading]s.
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn readings_bundle() -> Vec<u8> {
    revised::encoded(|b| {
        b.wire = Some(bundled::WIRE);
        let number = |base| TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base));
        let field = |name, ty| bundled::field(Some(name), ty);
        let structure = |name: &str, fields| ItemStructOwned {
            instance_of: None,
            size: ElementSize::Unsized,
            crate_idx: UNib32(0),
            docs: vec![],
            ident: name.into(),
            path: None,
            generics: vec![],
            fields: FieldsOwned::Named(fields),
            sparse: false,
            extra: None,
        };
        let place = |b: &ApiBundleOwned| UNib32(u32::try_from(b.types.len()).expect("a few types"));
        let axis = place(b);
        let fields = vec![field("x", number(NumericBaseType::F32)), field("y", number(NumericBaseType::F32))];
        let ty = TypeOwned::Struct(structure("Axis", fields));
        b.types.push(TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) });
        let reading = place(b);
        let some_ty = number(NumericBaseType::F32).into();
        let phases = TypeOwned::Array {
            len: Length::Fixed(UNib32(2)),
            ty: number(NumericBaseType::U8).into(),
        };
        let fields = vec![
            // an option is described as its presence bit and its value
            field("vbus", TypeOwned::Flag),
            field("vbus", TypeOwned::Option { some_ty }),
            field("current", number(NumericBaseType::F32)),
            field("axis", TypeOwned::OutOfLine { type_idx: axis }),
            field("phases", phases),
            field("on", TypeOwned::Bool),
        ];
        let ty = TypeOwned::Struct(structure("Reading", fields));
        b.types.push(TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) });
        let stream = ApiItemKindOwned::Stream { ty: TypeOwned::OutOfLine { type_idx: reading }, is_up: true };
        b.root.items = vec![item(READINGS[0], "readings", stream, Multiplicity::Flat)];
    })
}

/// As [write_run], a run that carries [readings_bundle] and holds `readings`, [STEP] ticks apart.
///
/// # Errors
///
/// The store refused the run.
pub fn write_readings(store: &Store, readings: &[Reading]) -> Result<(RunId, TrackId), SampleError> {
    write_readings_as(store, ("readings", READINGS_LABEL), readings)
}

/// [write_readings] by a producer and on a track named `label`: a store may hold several.
///
/// # Errors
///
/// The store refused the run.
pub fn write_named_readings(store: &Store, label: &str, readings: &[Reading]) -> Result<(RunId, TrackId), SampleError> {
    write_readings_as(store, (label, label), readings)
}

fn write_readings_as(store: &Store, names: (&str, &str), readings: &[Reading]) -> Result<(RunId, TrackId), SampleError> {
    let bundle = readings_bundle();
    let items = items(&ww_self::signature::api_hash(&bundle), &READINGS, Some(bundled::WIRE));
    let payloads = readings.iter().map(SerializeShrinkWrapOwned::to_ww_bytes_owned);
    write(store, names, (bundle, items), payloads.collect::<Result<_, _>>().map_err(SampleError::Bytes)?)
}

/// Tracks of a run still written, each what a property last told: a reading holds until the next.
pub struct HeldReadings {
    run: StoreWriter,
    tracks: Vec<EventsWriter>,
}

impl HeldReadings {
    /// Begins a run with a track by each of the names `labels`, shown on the timeline where `is_put` says so.
    ///
    /// # Errors
    ///
    /// The store refused the run.
    pub fn begin(store: &Store, labels: &[&str], is_put: bool) -> Result<Self, SampleError> {
        let bundle = readings_bundle();
        let hash = ww_self::signature::api_hash(&bundle);
        let mut options = RunOptions::deterministic();
        options.bundles.push((hash.to_vec(), bundle));
        let mut made_by = record();
        made_by.producer.id = labels.concat();
        let mut run = store.begin_run(&made_by, options)?;
        let clock = run.add_clock(&ns_clock()?)?;
        let mut tracks = Vec::new();
        for (number, label) in (1..).zip(labels) {
            tracks.push(run.add_events_track(&TrackDefOwned {
                number: TrackNum::new(number),
                items: items(&hash, &READINGS, Some(bundled::WIRE)),
                label: (*label).into(),
                key: ww_tape::track_key(0x57e, &[ww_tape::Segment::Name(label)]),
                repeat: TrackRepeat::STATE,
                kind: TrackKindOwned::Events(EventsDef::INSTANTS),
                ..crate::frames::frames_def(clock)
            })?);
        }
        if is_put {
            let ids: Vec<TrackId> = tracks.iter().map(EventsWriter::id).collect();
            let span = TickSpan::new(Tick(0), Tick(i64::MAX)).ok_or(SampleError::Empty)?;
            store.put(run.id(), &ids, Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
        }
        Ok(Self { run, tracks })
    }

    /// The writer of the run.
    pub fn run(&self) -> &StoreWriter {
        &self.run
    }

    /// The id of track `track`, counted as its name was given.
    pub fn track(&self, track: usize) -> Option<TrackId> {
        self.tracks.get(track).map(EventsWriter::id)
    }

    /// Track `track` tells `reading` at tick `at`; none is its source lost there.
    ///
    /// # Errors
    ///
    /// The store refused it, or the run has no such track.
    pub fn tell(&mut self, track: usize, at: Tick, reading: Option<&Reading>) -> Result<(), SampleError> {
        let writer = self.tracks.get_mut(track).ok_or(SampleError::Empty)?;
        match reading {
            Some(r) => writer.push(at, at, 0, &r.to_ww_bytes_owned().map_err(SampleError::Bytes)?)?,
            None => _ = writer.gap_from(at)?,
        }
        Ok(())
    }

    /// Track `track` is written up to tick `to`; one the run does not have is passed over.
    pub fn cover(&self, track: usize, to: Tick) {
        if let Some(id) = self.track(track) {
            self.run.cover_track_to(id, to);
        }
    }
}

/// A run still written, its one track what a property last told: `readings` [STEP] ticks apart, each holding until the
/// next. None is a source lost at that tick, whose value is unknown until the next reading.
///
/// # Errors
///
/// The store refused the run.
pub fn write_held_readings(store: &Store, label: &str, readings: &[Option<Reading>]) -> Result<(StoreWriter, TrackId), SampleError> {
    let mut held = HeldReadings::begin(store, &[label], true)?;
    let mut end = Tick(0);
    for reading in readings {
        held.tell(0, end, reading.as_ref())?;
        end.0 += STEP;
    }
    let id = held.track(0).ok_or(SampleError::Empty)?;
    held.run.cover_to(&ns_clock()?, end);
    Ok((held.run, id))
}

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
    let sequence = TypeOwned::Instance {
        type_idx: named("Seq"),
        args: vec![argument("Item"), GenericArgOwned::Type(number(NumericBaseType::U32))],
    };
    let sampled = TypeOwned::Struct(ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: own,
        docs: vec![],
        ident: "Sampled".into(),
        path: None,
        generics: vec![],
        fields: FieldsOwned::Named(vec![
            bundled::field(Some("number"), sequence),
            bundled::field(Some("level"), number(NumericBaseType::F32)),
        ]),
        sparse: false,
        extra: None,
    });
    let sampled_at = UNib32(u32::try_from(b.types.len()).expect("a few types"));
    b.types.push(TypeLocationOwned::InLine { ty: sampled, crate_idx: own });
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
            item(SAMPLED[2], "sampled", property(TypeOwned::OutOfLine { type_idx: sampled_at }), Multiplicity::Flat),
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

/// As [write_voltages], the property [SAMPLED] with its [SAMPLES].
///
/// # Errors
///
/// The store refused the run.
pub fn write_sampled(store: &Store, units: &ApiBundleOwned) -> Result<(RunId, TrackId), SampleError> {
    let bundle = metered(units);
    let items = metered_items(&ww_self::signature::api_hash(&bundle), &SAMPLED);
    // a Seq is written as the number it is stored as
    let payloads = SAMPLES.iter().map(SerializeShrinkWrapOwned::to_ww_bytes_owned);
    write(
        store,
        ("metered", SAMPLED_LABEL),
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
