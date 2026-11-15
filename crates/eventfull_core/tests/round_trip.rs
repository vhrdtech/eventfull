//! Every contract type round-trips through shrink_wrap, owned and borrowed; values the wire must refuse don't decode.

use core::fmt::Debug;

use eventfull_core::time::{Rate, Resolution};
use eventfull_core::*;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_version::{FullVersionOwned, VersionOwned};

fn rt<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + Debug>(value: &T) -> Vec<u8> {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    let back = T::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(&back, value);
    assert_eq!(back.to_ww_bytes_owned().expect("encodes again"), bytes, "one encoding per value");
    bytes
}

fn hash(n: u8) -> ContentHash {
    ContentHash([n; 32])
}

fn result(n: u8) -> ResultId {
    ResultId { record: [n; 16], nonce: u64::from(n) << 40 }
}

fn version() -> FullVersionOwned {
    FullVersionOwned::new("vad".into(), VersionOwned::new(0, 4, 1))
}

fn type_ref(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: API_HASH.to_vec(),
        krate: crate_version().make_owned(),
        path: path.into(),
    }
}

fn typed(path: &str, value: Vec<u8>) -> TypedValueOwned {
    TypedValueOwned { ty: type_ref(path), value }
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("start <= end")
}

fn identity() -> TrackIdentityOwned {
    TrackIdentityOwned::new(0xfeed, [("producer".into(), "vad".into()), ("input".into(), "cam1".into())]).expect("names unique")
}

fn clock(key: u64) -> ClockDefOwned {
    let ns = Rate::new(Magnitude::pow10(9));
    ClockDefOwned {
        key: ClockKey(key),
        origin: ClockOrigin::Boot,
        rate: ns,
        resolution: Resolution::new(Magnitude::pow10(-9)),
        label: "host".into(),
    }
}

fn segment() -> MapSegment {
    MapSegment {
        a0: Tick(-5),
        a1: Some(Tick(1_000_000)),
        b0: Tick(7),
        slope: Ratio64::new(50_000, 3).expect("positive"),
        error: 12,
    }
}

fn marker() -> MarkerOwned {
    MarkerOwned {
        name: "clap".into(),
        colour: Some(Colour { r: 255, g: 64, b: 0, a: 255 }),
        note: "sync point".into(),
        kind: MarkerKind::Bookmark,
    }
}

fn item() -> UserItemOwned {
    let op = OpId { actor: ActorId(9), session: 0x1234_5678_9abc, seq: 3 };
    let marker = marker().to_ww_bytes_owned().expect("encodes");
    UserItemOwned {
        id: op,
        anchor: AnchorOwned {
            clock: ClockKey(2),
            place: Place::Span(span(100, 250)),
            track: Some(identity().id()),
            item: Some(ItemRef { result: result(1), track: identity().id(), ordinal: 41 }),
            field: "header.len".into(),
        },
        payload: typed("Marker", marker),
        based_on: Some(ItemRef { result: result(2), track: TrackId(5), ordinal: 0 }),
    }
}

#[test]
fn identity_and_ids() {
    rt(&identity());
    rt(&identity().id());
    rt(&result(7));
    rt(&ItemRef { result: result(3), track: TrackId(u64::MAX), ordinal: u64::MAX });
    rt(&BlobRef { hash: hash(4), len: 1 << 40 });
    rt(&typed("Label", vec![1, 2, 3]));
}

#[test]
fn time_mirrors() {
    rt(&ClockKey(u64::MAX));
    rt(&Tick(i64::MIN));
    rt(&span(-3, 3));
    rt(&At { clock: ClockKey(1), tick: Tick(-1) });
    rt(&ClockSpan { clock: ClockKey(1), span: span(0, 0) });
    rt(&clock(1));
    rt(&segment());
    rt(&ClockMapDefOwned {
        from: ClockKey(2),
        to: ClockKey(1),
        segments: vec![segment(), MapSegment { a0: Tick(1_000_000), a1: None, ..segment() }],
    });
    rt(&Period(Ratio64::new(62_500, 3).expect("positive")));
    for origin in [
        ClockOrigin::Free,
        ClockOrigin::Boot,
        ClockOrigin::UnixEpoch,
        ClockOrigin::MediaStart,
        ClockOrigin::RunStart,
        ClockOrigin::Epoch,
    ] {
        rt(&origin);
    }
}

#[test]
fn track_definitions() {
    let events = TrackDefOwned {
        identity: identity(),
        clock: ClockKey(1),
        label: "vad.speech".into(),
        sticky: false,
        kind: TrackKindOwned::Events(EventsDefOwned { item: type_ref("Label"), ends: Ends::Spans, flags: true }),
    };
    rt(&events);
    let series = TrackDefOwned {
        identity: TrackIdentityOwned::new(0xa0d1, []).expect("no dimensions"),
        clock: ClockKey(3),
        label: "mic".into(),
        sticky: false,
        kind: TrackKindOwned::Series(SeriesDefOwned {
            element: Element::I16,
            channels: UNib32(2),
            period: Period(Ratio64::new(62_500, 3).expect("positive")),
            format: SampleFormat::Packed { bits: 12, signed: true },
            summaries: vec![Summary::Min, Summary::Max, Summary::Sum, Summary::SumOfSquares, Summary::Clipped],
            media: Some(MediaStreamRef { media: hash(8), stream: UNib32(1) }),
        }),
    };
    rt(&series);
    rt(&SeriesSegment { start: Tick(-9), first_index: 48_000 });
    for e in [Element::F64, Element::ComplexF32, Element::Bool, Element::U64] {
        rt(&e);
    }
}

#[test]
fn results() {
    let record = RunRecordOwned {
        producer: ProducerOwned { id: "vad".into(), version: version(), git_sha: "c0b194d".into() },
        settings: Some(typed("VadSettings", vec![0x10, 0x20])),
        inputs: vec![InputReadOwned {
            result: result(1),
            tracks: vec![TrackId(5)],
            range: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
        }],
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
        application: Some(typed("ModelInfo", vec![0xff; 40])),
    };
    rt(&record);
    rt(&FinishOwned {
        outcome: OutcomeOwned::Complete,
        content: hash(1),
        tracks: vec![TrackTotals {
            track: TrackId(5),
            count: 4096,
            first: Some(Tick(0)),
            last: Some(Tick(9)),
        }],
    });
    rt(&FinishOwned {
        outcome: OutcomeOwned::Aborted { reason: "killed".into() },
        content: hash(2),
        tracks: vec![],
    });
}

#[test]
fn result_id_is_the_record_hash_plus_nonce() {
    let record = RunRecordOwned {
        producer: ProducerOwned { id: "vad".into(), version: version(), git_sha: String::new() },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
    };
    let a = record.result_id(0).expect("encodes");
    assert_eq!(a, record.clone().result_id(0).expect("encodes"), "deterministic mode: same record, same id");
    let b = record.result_id(77).expect("encodes");
    assert_eq!(a.record, b.record);
    assert_ne!(a, b);
    let other = RunRecordOwned {
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 1) }),
        ..record
    };
    assert_ne!(other.result_id(0).expect("encodes").record, a.record);
}

#[test]
fn journal() {
    let entries = [
        JournalKindOwned::Started { result: result(1) },
        JournalKindOwned::Finished { result: result(1), complete: true },
        JournalKindOwned::SetPointer {
            track: TrackId(5),
            layers: vec![
                Layer { result: result(1), range: None },
                Layer {
                    result: result(2),
                    range: Some(ClockSpan { clock: ClockKey(1), span: span(5, 9) }),
                },
            ],
        },
        JournalKindOwned::Deleted { result: result(0) },
        JournalKindOwned::Collected { results: vec![result(0), result(3)] },
    ];
    for kind in entries {
        rt(&JournalEntryOwned { wall: Tick(1_763_200_000_000_000_000), kind });
    }
}

#[test]
fn user_log() {
    rt(&ActorDefOwned { id: ActorId(9), name: "roman".into(), kind: ActorKind::Person });
    rt(&marker());
    rt(&LabelOwned { text: "speech".into(), colour: None });
    rt(&item());
    let op = OpId { actor: ActorId(9), session: 1, seq: 0 };
    let ops = [
        OpKindOwned::Apply {
            changes: vec![
                ChangeOwned::PutItem(item()),
                ChangeOwned::PutMapSegment { from: ClockKey(2), to: ClockKey(1), segment: segment() },
                ChangeOwned::Pin { track: TrackId(5), result: result(2), span: Some(span(0, 5)) },
            ],
        },
        OpKindOwned::Undo { op },
        OpKindOwned::Revert { op },
    ];
    for kind in ops {
        rt(&OpOwned {
            id: OpId { seq: 1, ..op },
            lamport: 12,
            wall: Tick(1),
            kind,
            inverse: vec![
                ChangeOwned::DeleteItem { id: op },
                ChangeOwned::DropMapSegment { from: ClockKey(2), to: ClockKey(1), a0: Tick(-5) },
                ChangeOwned::Unpin { track: TrackId(5), result: result(2) },
            ],
        });
    }
    rt(&Place::At(Tick(3)));
}

#[test]
fn media() {
    rt(&MediaRefOwned {
        path: "/data/cam1.mp4".into(),
        size: 1 << 33,
        content: hash(8),
        container: "mp4".into(),
        streams: vec![
            MediaStreamOwned {
                index: UNib32(0),
                codec: "h264".into(),
                time_base: Ratio64::new(1, 60_000).expect("positive"),
                clock: ClockKey(30),
            },
            MediaStreamOwned {
                index: UNib32(1),
                codec: "opus".into(),
                time_base: Ratio64::new(1, 48_000).expect("positive"),
                clock: ClockKey(31),
            },
        ],
    });
    rt(&Frame { keyframe: true, offset: Some(4096) });
    rt(&Frame { keyframe: false, offset: None });
}

#[test]
fn borrowed_reads_the_owned_bytes() {
    let bytes = item().to_ww_bytes_owned().expect("encodes");
    let read = UserItem::from_ww_bytes(&bytes).expect("decodes borrowed");
    assert_eq!(read.anchor.field, "header.len");
    assert_eq!(read.payload.ty.path, "Marker");
    let marker = Marker::from_ww_bytes(read.payload.value.as_slice()).expect("payload decodes");
    assert_eq!(marker.name, "clap");
}

#[test]
fn refused_on_the_wire() {
    let mut scratch = [0u8; 64];
    let backwards = TickSpan { start: Tick(5), end: Tick(4) };
    let bytes = backwards.to_ww_bytes(&mut scratch).expect("encodes").to_vec();
    assert!(TickSpan::from_ww_bytes(&bytes).is_err());
    let empty = MapSegment { a1: Some(Tick(-5)), ..segment() };
    let bytes = empty.to_ww_bytes(&mut scratch).expect("encodes").to_vec();
    assert!(MapSegment::from_ww_bytes(&bytes).is_err());
}

#[test]
fn eventfull_time_conversions() {
    use eventfull_time as et;
    let c = et::Clock::try_from(&clock(1)).expect("valid clock");
    assert_eq!(ClockDefOwned::from(&c), clock(1));
    let map = ClockMapDefOwned { from: ClockKey(2), to: ClockKey(1), segments: vec![segment()] };
    let m = et::ClockMap::try_from(&map).expect("valid map");
    assert_eq!(ClockMapDefOwned::from(&m), map);
    let s = et::TickSpan::try_from(span(-1, 1)).expect("valid span");
    assert_eq!(TickSpan::from(s), span(-1, 1));
    assert!(et::TickSpan::try_from(TickSpan { start: Tick(1), end: Tick(0) }).is_err());
    let p: et::Period = Period(Ratio64::new(1001, 1).expect("positive")).into();
    assert_eq!(Period::from(p), Period(Ratio64::new(1001, 1).expect("positive")));
    // a resolution under one tick is refused by eventfull_time, though the wire carries it
    let fine = ClockDefOwned { resolution: Resolution::new(Magnitude::pow10(-12)), ..clock(1) };
    assert!(et::Clock::try_from(&fine).is_err());
    // overlapping segments too
    let overlapping = ClockMapDefOwned { segments: vec![segment(), segment()], ..map };
    assert!(et::ClockMap::try_from(&overlapping).is_err());
}

#[test]
fn track_id_matches_ww_tape() {
    // ww_tape's track_id: the key without dimensions; FNV-1a of key, then each name and value with a 0 byte after
    assert_eq!(track_id(42, []), TrackId(42));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&0xfeed_u64.to_le_bytes());
    for part in ["input", "cam1", "producer", "vad"] {
        feed(part.as_bytes());
        feed(&[0]);
    }
    assert_eq!(identity().id(), TrackId(h));
    assert_eq!(identity().display("vad.speech"), "vad.speech{input=cam1,producer=vad}");
    assert!(TrackIdentityOwned::new(1, [("a".into(), "x".into()), ("a".into(), "y".into())]).is_none());
}

#[test]
fn type_ref_names_this_schema() {
    let r = type_ref("RunRecord");
    let lib = eventfull_core::type_ref("RunRecord");
    assert_eq!(lib.path, r.path);
    assert_eq!(lib.krate.crate_id, "eventfull_core");
    assert_eq!(lib.krate, crate_version());
    assert_eq!(lib.bundle.as_slice(), API_HASH.as_slice());
}
