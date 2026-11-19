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

fn run(n: u8) -> RunId {
    RunId { record: [n; 16], nonce: u64::from(n) << 40 }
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
            item: Some(ItemRef { run: run(1), track: identity().id(), ordinal: 41 }),
            field: "header.len".into(),
        },
        payload: typed("Marker", marker),
        based_on: Some(ItemRef { run: run(2), track: TrackId(5), ordinal: 0 }),
    }
}

#[test]
fn identity_and_ids() {
    rt(&identity());
    rt(&identity().id());
    rt(&run(7));
    rt(&ItemRef { run: run(3), track: TrackId(u64::MAX), ordinal: u64::MAX });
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
}

fn run_record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned { id: "vad".into(), version: version(), git_sha: "c0b194d".into() },
        settings: Some(typed("VadSettings", vec![0x10, 0x20])),
        inputs: vec![
            InputReadOwned {
                run: run(1),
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
            InputReadOwned { run: run(2), tracks: vec![] },
        ],
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
        application: Some(typed("ModelInfo", vec![0xff; 40])),
        aliases: Vec::new(),
    }
}

#[test]
fn runs() {
    let record = run_record();
    rt(&record);
    rt(&AbortOwned { reason: "killed".into() });
}

/// [RunRecord] as it was before [RunRecord::aliases]: what records written before it hold.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
struct RecordBefore<'i> {
    producer: Producer<'i>,
    settings: Option<TypedItem<'i>>,
    inputs: RefVec<'i, InputRead<'i>>,
    covers: Option<ClockSpan>,
    application: Option<TypedItem<'i>>,
}

/// A record written before [RunRecord::aliases] reads with none, and one with aliases reads where they were not known
/// yet: the same record otherwise. A record with no aliases encodes to the bytes it had before when the empty list's
/// count fits the padding bits of its last byte, as here, else to other bytes: then a deterministic rerun's id changes
/// once at this version (the store's test record does, `84b97220..` to `55ebbd7a..`).
#[test]
fn a_run_record_reads_across_its_aliases() {
    let record = run_record();
    let before = RecordBeforeOwned {
        producer: record.producer.clone(),
        settings: record.settings.clone(),
        inputs: record.inputs.clone(),
        covers: record.covers,
        application: record.application.clone(),
    };
    let old = before.to_ww_bytes_owned().expect("encodes");
    assert_eq!(RunRecordOwned::from_ww_bytes_owned(&old).expect("reads"), record, "no aliases");
    let copied = RunRecordOwned { aliases: vec![run(3), run(4)], ..record.clone() };
    let bytes = rt(&copied);
    assert_eq!(RecordBeforeOwned::from_ww_bytes_owned(&bytes).expect("reads"), before, "aliases left out");
    assert_eq!(rt(&record), old, "this record's empty list fits its last byte's padding");
    assert_ne!(copied.run_id(0), record.run_id(0), "a copy's id differs from the original's");
}

/// A checkpoint of an input round-trips, hashed or not, read past its hashed range or not; so does the note of a run
/// that kept no lineage.
#[test]
fn input_checkpoints() {
    let mut c = InputCheckpoint {
        run: run(2),
        track: TrackId(9),
        reader: 3,
        first: 4096,
        end: 12288,
        hash: RangeHashed::Folded { hash: [7; 32], stated: 2, read: 0 },
        tail: None,
        past_final: false,
        late: 0,
        source_late: 5,
        at_finish: false,
    };
    rt(&c);
    c.tail = Some(OpenRead { count: 64, last_start: -5 });
    c.past_final = true;
    c.late = 3;
    c.at_finish = true;
    rt(&c);
    for why in [
        Unfolded::Skipped { bytes: 9 },
        Unfolded::Headless { pieces: 1 },
        Unfolded::Unreadable,
    ] {
        c.hash = RangeHashed::NotFolded { why };
        rt(&c);
    }
    rt(&LineageOff { run: run(2), track: TrackId(9) });
}

#[test]
fn run_id_maps_onto_a_tape_owner_id() {
    let id = run(7);
    let tape = id.to_tape();
    assert_eq!(&tape.0[..16], &id.record);
    assert_eq!(&tape.0[16..24], &id.nonce.to_le_bytes());
    assert_eq!(&tape.0[24..], &[0; 8]);
    assert_eq!(RunId::from_tape(&tape), Some(id));
    let mut other = tape;
    other.0[31] = 1;
    assert_eq!(RunId::from_tape(&other), None);
}

#[test]
fn run_id_is_the_record_hash_plus_nonce() {
    let record = RunRecordOwned {
        producer: ProducerOwned { id: "vad".into(), version: version(), git_sha: String::new() },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
    };
    let a = record.run_id(0).expect("encodes");
    assert_eq!(a, record.clone().run_id(0).expect("encodes"), "deterministic mode: same record, same id");
    let b = record.run_id(77).expect("encodes");
    assert_eq!(a.record, b.record);
    assert_ne!(a, b);
    let other = RunRecordOwned {
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 1) }),
        ..record
    };
    assert_ne!(other.run_id(0).expect("encodes").record, a.record);
}

#[test]
fn journal() {
    let entries = [
        JournalKindOwned::Started { run: run(1) },
        JournalKindOwned::Finished { run: run(1), complete: true },
        JournalKindOwned::SetPointer {
            tracks: vec![TrackId(5), TrackId(6)],
            layers: vec![
                Layer { run: run(1), range: None },
                Layer {
                    run: run(2),
                    range: Some(ClockSpan { clock: ClockKey(1), span: span(5, 9) }),
                },
            ],
        },
        JournalKindOwned::Deleted { run: run(0) },
        JournalKindOwned::Collected { runs: vec![run(0), run(3)] },
        JournalKindOwned::Format { version: JOURNAL_FORMAT },
        JournalKindOwned::Snapshot {
            pointers: vec![PointerStateOwned {
                track: TrackId(5),
                stamp: JournalStamp { lamport: 3, session: 9, seq: 4 },
                layers: vec![Layer { run: run(1), range: None }],
            }],
            runs: vec![RunState {
                run: run(2),
                stamp: JournalStamp { lamport: 2, session: 9, seq: 1 },
                status: RunStatus::Deleted,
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
                ChangeOwned::Pin { track: TrackId(5), run: run(2), span: Some(span(0, 5)) },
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
                ChangeOwned::Unpin { track: TrackId(5), run: run(2) },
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
fn run_manifest() {
    rt(&RunManifestOwned {
        run: run(3),
        chains: vec![
            ChainEntryOwned { chain: ChainRef::Events, tracks: vec![TrackId(1), TrackId(2)] },
            ChainEntryOwned { chain: ChainRef::Series(TrackId(9)), tracks: vec![] },
        ],
    });
}

#[test]
fn a_manifest_costs_a_few_bytes_per_track() {
    let events = |n: u64| RunManifestOwned {
        run: run(1),
        chains: vec![ChainEntryOwned { chain: ChainRef::Events, tracks: (0..n).map(TrackId).collect() }],
    };
    let series = |n: u64| RunManifestOwned {
        run: run(1),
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
