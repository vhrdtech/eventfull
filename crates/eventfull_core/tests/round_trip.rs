//! Every contract type round-trips through shrink_wrap, owned and borrowed; values the wire must refuse don't decode.

use core::fmt::Debug;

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

fn typed(path: &str, value: Vec<u8>) -> TypedItemOwned {
    TypedItemOwned { ty: type_ref(path), value }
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
    MapSegment::new(Tick(-5), Some(Tick(1_000_000)), Tick(7), Ratio64::new(50_000, 3).expect("positive"), 12).expect("not empty")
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
fn time_types() {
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
        segments: vec![
            segment(),
            MapSegment::new(Tick(1_000_000), None, Tick(20_000_000_000), Ratio64::new(50_000, 3).expect("positive"), 12)
                .expect("not empty"),
        ],
    });
    rt(&Period::new(Ratio64::new(62_500, 3).expect("positive")));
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
fn track_kinds() {
    rt(&TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }));
    let summaries = SeriesSummarySpec {
        base_shift: 10,
        stats: ww_tape::summary::SeriesStats::all(Element::I16),
        clip: None,
    };
    rt(&TrackKindOwned::Series(SeriesDefOwned {
        sample: Some(type_ref("units::MilliVolt")),
        shape: SampleShape::new(Element::I16, 2),
        period: Ratio64::new(62_500, 3).expect("positive"),
        scale: Magnitude::pow10(-3),
        summaries: Some(summaries),
        media: None,
    }));
    rt(&SeriesSegment::start(48_000, -9, Magnitude::pow10(-3)));
}

fn run_record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned { id: "vad".into(), version: version(), git_sha: "c0b194d".into() },
        settings: Some(typed("VadSettings", vec![0x10, 0x20])),
        inputs: vec![
            InputReadOwned {
                result: result(1),
                tracks: vec![
                    TrackReadOwned {
                        identity: TrackIdentityOwned::new(5, [("input".into(), "cam1".into())]).expect("unique names"),
                        range: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
                    },
                    TrackReadOwned {
                        identity: TrackIdentityOwned::new(6, []).expect("no names"),
                        range: None,
                    },
                ],
            },
            InputReadOwned { result: result(2), tracks: vec![] },
        ],
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
        application: Some(typed("ModelInfo", vec![0xff; 40])),
    }
}

#[test]
fn results() {
    let record = run_record();
    rt(&record);
    rt(&AbortOwned { reason: "killed".into() });
}

#[test]
fn result_id_maps_onto_a_tape_result_id() {
    let id = result(7);
    let tape = id.to_tape();
    assert_eq!(&tape.0[..16], &id.record);
    assert_eq!(&tape.0[16..24], &id.nonce.to_le_bytes());
    assert_eq!(&tape.0[24..], &[0; 8]);
    assert_eq!(ResultId::from_tape(&tape), Some(id));
    let mut other = tape;
    other.0[31] = 1;
    assert_eq!(ResultId::from_tape(&other), None);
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
            tracks: vec![TrackId(5), TrackId(6)],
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
        JournalKindOwned::Format { version: JOURNAL_FORMAT },
        JournalKindOwned::Snapshot {
            pointers: vec![PointerStateOwned {
                track: TrackId(5),
                stamp: JournalStamp { lamport: 3, session: 9, seq: 4 },
                layers: vec![Layer { result: result(1), range: None }],
            }],
            results: vec![ResultState {
                result: result(2),
                stamp: JournalStamp { lamport: 2, session: 9, seq: 1 },
                status: ResultStatus::Deleted,
            }],
        },
    ];
    for kind in entries {
        rt(&JournalEntryOwned { wall: Tick(1_763_200_000_000_000_000), lamport: 7, kind });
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
fn track_id_is_ww_tapes() {
    // the key without dimensions; FNV-1a of key, then each name and value with a 0 byte after
    assert_eq!(track_id(42, []), 42);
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
    let wire = TrackIdentity::from_ww_bytes(&identity().to_ww_bytes_owned().expect("encodes"))
        .expect("decodes")
        .id();
    assert_eq!(wire, TrackId(h));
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

#[test]
fn records_ride_in_a_tape_describe() {
    // a writer puts eventfull records into a ww_tape describe set as typed items, named by this crate's TypeRef
    let record = run_record();
    let item = ww_tape::DescribeOwned::Item(typed("RunRecord", record.to_ww_bytes_owned().expect("encodes")));
    let bytes = item.to_ww_bytes_owned().expect("encodes");
    let ww_tape::Describe::Item(read) = ww_tape::Describe::from_ww_bytes(&bytes).expect("decodes") else {
        panic!("not an item");
    };
    assert_eq!(read.ty, eventfull_core::type_ref("RunRecord"));
    assert_eq!(RunRecordOwned::from_ww_bytes_owned(read.value.as_slice()).expect("record decodes"), record);
}

#[test]
fn result_manifest() {
    rt(&ResultManifestOwned {
        result: result(3),
        chains: vec![
            ChainEntryOwned { chain: ChainRef::Events, tracks: vec![TrackId(1), TrackId(2)] },
            ChainEntryOwned { chain: ChainRef::Series(TrackId(9)), tracks: vec![] },
        ],
    });
}

#[test]
fn a_manifest_costs_a_few_bytes_per_track() {
    let events = |n: u64| ResultManifestOwned {
        result: result(1),
        chains: vec![ChainEntryOwned { chain: ChainRef::Events, tracks: (0..n).map(TrackId).collect() }],
    };
    let series = |n: u64| ResultManifestOwned {
        result: result(1),
        chains: std::iter::once(ChainEntryOwned { chain: ChainRef::Events, tracks: vec![] })
            .chain((0..n).map(|i| ChainEntryOwned { chain: ChainRef::Series(TrackId(i)), tracks: vec![] }))
            .collect(),
    };
    for n in [10u64, 1_000, 10_000] {
        let (e, s) = (rt(&events(n)).len(), rt(&series(n)).len());
        println!("{n} tracks: {e} B as events, {s} B as series");
        assert!(e as u64 <= 64 + 9 * n, "{n} events tracks: {e} B");
        assert!(s as u64 <= 64 + 16 * n, "{n} series tracks: {s} B");
    }
}
