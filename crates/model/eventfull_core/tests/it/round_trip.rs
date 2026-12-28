//! Every contract type round-trips through shrink_wrap, owned and borrowed; values the wire must refuse don't decode.

use core::fmt::Debug;

use eventfull_core::*;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_version::{FullVersionOwned, VersionOwned};

pub(crate) fn rt<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + Debug>(value: &T) -> Vec<u8> {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    let back = T::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(&back, value);
    assert_eq!(back.to_ww_bytes_owned().expect("encodes again"), bytes, "one encoding per value");
    bytes
}

fn hash(n: u8) -> ContentHash {
    ContentHash([n; 32])
}

pub(crate) fn run(n: u8) -> RunId {
    RunId { record: [n; 16], nonce: u64::from(n) << 40 }
}

pub(crate) fn version() -> FullVersionOwned {
    FullVersionOwned::new("vad".into(), VersionOwned::new(0, 4, 1))
}

pub(crate) fn typed(path: &str, value: Vec<u8>) -> TypedItemOwned {
    TypedItemOwned { ty: eventfull_core::type_ref_owned(path), value }
}

pub(crate) fn span(a: i64, b: i64) -> TickSpan {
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

pub(crate) fn segment() -> MapSegment {
    MapSegment::new(Tick(-5), Some(Tick(1_000_000)), Tick(7), Ratio64::new(50_000, 3).expect("positive"), 12).expect("not empty")
}

pub(crate) fn marker() -> MarkerOwned {
    MarkerOwned {
        name: "clap".into(),
        colour: Some(Colour { r: 255, g: 64, b: 0, a: 255 }),
        note: "sync point".into(),
        kind: MarkerKind::Bookmark,
    }
}

/// An anchor on one field of derived item 41 of run 1, across ticks 100 to 250.
pub(crate) fn anchor() -> AnchorOwned {
    AnchorOwned {
        clock: ClockKey(2),
        place: Place::Span(span(100, 250)),
        on: OnOwned::Items {
            first: ItemRef { run: run(1), track: identity().id(), ordinal: 41 },
            count: 1,
            field: "header.len".into(),
        },
        run: None,
    }
}

/// `item()` with one anchor at `place`, on time alone.
pub(crate) fn item_at(place: Place) -> UserItemOwned {
    UserItemOwned {
        anchors: vec![AnchorOwned { place, on: OnOwned::Time, ..anchor() }],
        ..item()
    }
}

pub(crate) fn item() -> UserItemOwned {
    let id = EntryRef::Project(ProjectRef { project: ProjectId([3; 16]), ordinal: 3 });
    let marker = marker().to_ww_bytes_owned().expect("encodes");
    UserItemOwned {
        id,
        anchors: vec![anchor()],
        parent: None,
        payload: typed("Marker", marker),
        based_on: Some(ItemRef { run: run(2), track: TrackId(5), ordinal: 0 }),
        attachments: Vec::new(),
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
        one_way: false,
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
        stats: ww_tape::summary::SeriesStats::all(ww_tape::ElementDesc::of(Element::I16)),
        clip: None,
    };
    rt(&TrackKindOwned::Series(GridDefOwned {
        channels: shrink_wrap::UNib32(2),
        period: Ratio64::new(62_500, 3).expect("positive"),
        scale: Magnitude::pow10(-3),
        summaries: Some(summaries),
        media: None,
        axes: Vec::new(),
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
                last_close: None,
            },
            InputReadOwned { run: run(2), tracks: vec![], last_close: Some(hash(4)) },
        ],
        covers: Some(ClockSpan { clock: ClockKey(1), span: span(0, 10) }),
        application: Some(typed("ModelInfo", vec![0xff; 40])),
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

#[test]
fn runs() {
    let record = run_record();
    rt(&record);
    for note in [
        StoreNote::Backfill { of: run(2) },
        StoreNote::FloatSeries { track: TrackId(4) },
        StoreNote::ByModule,
    ] {
        rt(&note);
    }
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
    let without_parts = RecordBeforePartsOwned {
        producer: record.producer.clone(),
        settings: record.settings.clone(),
        inputs: record.inputs.clone(),
        covers: record.covers,
        application: record.application.clone(),
        aliases: Vec::new(),
    };
    assert_eq!(
        without_parts.to_ww_bytes_owned().expect("encodes"),
        old,
        "this record's empty list fits its last byte's padding"
    );
}

/// [RunRecord] as it was before [RunRecord::covers_parts] (w4.8).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
struct RecordBeforeParts<'i> {
    producer: Producer<'i>,
    settings: Option<TypedItem<'i>>,
    inputs: RefVec<'i, InputRead<'i>>,
    covers: Option<ClockSpan>,
    application: Option<TypedItem<'i>>,
    #[default = Default::default()]
    aliases: RefVec<'i, RunId>,
}

/// A record written before [RunRecord::covers_parts] reads with none; one with parts reads where they were not known
/// yet as covering their hull. A record without parts encodes to other bytes than it had before, but its [id
/// bytes](RunRecordOwned::id_bytes) are the old bytes: its run keeps its id (CORE-173). Parts change the id.
#[test]
fn a_run_record_reads_across_its_covered_parts() {
    let record = run_record();
    let before = RecordBeforePartsOwned {
        producer: record.producer.clone(),
        settings: record.settings.clone(),
        inputs: record.inputs.clone(),
        covers: record.covers,
        application: record.application.clone(),
        aliases: vec![run(3)],
    };
    let old = before.to_ww_bytes_owned().expect("encodes");
    let read = RunRecordOwned::from_ww_bytes_owned(&old).expect("reads");
    assert_eq!(read, RunRecordOwned { aliases: vec![run(3)], ..record.clone() }, "no parts");
    assert_eq!(read.covers_gaps(), Ok(vec![]));
    assert_ne!(read.to_ww_bytes_owned().expect("encodes"), old, "the empty list takes bytes of its own");
    assert_eq!(read.id_bytes().expect("encodes"), old, "the id hashes the bytes the record had");
    let parts = RunRecordOwned { covers_parts: vec![span(0, 3), span(7, 10)], ..read.clone() };
    let other = RunRecordOwned { covers_parts: vec![span(0, 4), span(7, 10)], ..read };
    let parts_id = parts.id_bytes().expect("encodes");
    assert_ne!(parts_id, old, "parts change the id");
    assert_ne!(parts_id, other.id_bytes().expect("encodes"), "other parts, another id");
    let bytes = rt(&parts);
    assert_eq!(
        RecordBeforePartsOwned::from_ww_bytes_owned(&bytes).expect("reads"),
        before,
        "parts left out: the hull"
    );
    assert_eq!(parts.covers_gaps(), Ok(vec![span(3, 7)]));
}

/// [RunRecordOwned::covers_gaps] gives the ticks between the parts, and refuses parts that break their rules.
#[test]
fn covered_parts_follow_their_rules() {
    let with = |covers: Option<(i64, i64)>, parts: &[(i64, i64)]| RunRecordOwned {
        covers: covers.map(|(a, b)| ClockSpan { clock: ClockKey(1), span: span(a, b) }),
        covers_parts: parts.iter().map(|(a, b)| span(*a, *b)).collect(),
        ..run_record()
    };
    assert_eq!(with(Some((0, 9)), &[(0, 2), (4, 5), (8, 9)]).covers_gaps(), Ok(vec![span(2, 4), span(5, 8)]));
    assert_eq!(with(Some((0, 9)), &[(0, 9)]).covers_gaps(), Ok(vec![]));
    assert_eq!(with(None, &[]).covers_gaps(), Ok(vec![]));
    assert_eq!(with(None, &[(0, 9)]).covers_gaps(), Err(CoversPartsRefused::NoCovers));
    assert_eq!(with(Some((0, 9)), &[(0, 4), (4, 9)]).covers_gaps(), Err(CoversPartsRefused::NotApart { index: 1 }));
    assert_eq!(with(Some((0, 9)), &[(0, 6), (3, 9)]).covers_gaps(), Err(CoversPartsRefused::NotApart { index: 1 }));
    assert_eq!(
        with(Some((0, 9)), &[(0, 1), (5, 5), (8, 9)]).covers_gaps(),
        Err(CoversPartsRefused::Instant { index: 1 })
    );
    assert_eq!(with(Some((0, 9)), &[(0, 1), (8, 10)]).covers_gaps(), Err(CoversPartsRefused::NotHull));
    assert_eq!(with(Some((0, 9)), &[(1, 2), (8, 9)]).covers_gaps(), Err(CoversPartsRefused::NotHull));
    let max = i64::try_from(COVERS_PARTS_MAX).expect("fits");
    let many: Vec<(i64, i64)> = (0..=max).map(|i| (2 * i, 2 * i + 1)).collect();
    let hull = Some((0, 2 * max + 1));
    assert_eq!(with(hull, &many).covers_gaps(), Err(CoversPartsRefused::AboveMax { parts: COVERS_PARTS_MAX + 1 }));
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
    rt(&LineageOff { of: run(1), run: run(2), track: TrackId(9) });
}

#[test]
fn hints() {
    rt(&TrackHints::default());
    assert!(TrackHints::default().is_default());
    for place in [
        PlaceHint::Auto,
        PlaceHint::ByPath,
        PlaceHint::Beside(TrackId(3)),
        PlaceHint::Over(TrackId(u64::MAX)),
    ] {
        for shown in [ShownHint::Shown, ShownHint::Hidden] {
            for size in [
                SizeClass::Auto,
                SizeClass::Micro,
                SizeClass::Small,
                SizeClass::Medium,
                SizeClass::Large,
            ] {
                for colour in [None, Some(ColourHint::named(ColourFamily::Sensors, "front_left"))] {
                    rt(&HintedTrack {
                        run: run(1),
                        track: TrackId(9),
                        hints: TrackHints { place, shown, size, colour },
                    });
                }
            }
        }
    }
    for family in ColourFamily::ALL {
        rt(&TrackHints::default().with_colour(ColourHint { family, key: u32::MAX, hue: None }));
        rt(&TrackHints::default().with_colour(ColourHint::named(family, "x").with_hue(3)));
    }
}

/// A channel's key is its name's FNV-1a hash: the same name gives the same key in every build, and names differ.
#[test]
fn a_colour_key_is_its_names_hash() {
    assert_eq!(ColourHint::key_of(""), 0x811c_9dc5);
    assert_eq!(ColourHint::key_of("a"), 0xe40c_292c);
    assert_eq!(ColourHint::key_of("foobar"), 0xbf9c_f968);
    let left = ColourHint::named(ColourFamily::Sensors, "front_left");
    assert_eq!(left, ColourHint::named(ColourFamily::Sensors, "front_left"));
    assert_ne!(left.key, ColourHint::key_of("front_right"));
    let index: Vec<usize> = ColourFamily::ALL.iter().map(|f| f.index()).collect();
    assert_eq!(index, [0, 1, 2, 3, 4, 5], "each family its own place");
}

/// [ColourHint] before its explicit hue.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct ColourHintBefore {
    family: ColourFamily,
    key: u32,
}

/// A colour hint written before its explicit hue reads with none; one with a hue reads back, and a reader before
/// it leaves the hue out.
#[test]
fn a_colour_hints_hue_reads_across_its_version() {
    let before = ColourHintBefore { family: ColourFamily::Sensors, key: 7 };
    let read = ColourHint::from_ww_bytes_owned(&before.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(read, ColourHint { family: ColourFamily::Sensors, key: 7, hue: None });
    let bytes = read.with_hue(2).to_ww_bytes_owned().expect("encodes");
    assert_eq!(ColourHint::from_ww_bytes_owned(&bytes).expect("reads").hue, Some(2));
    assert_eq!(ColourHintBefore::from_ww_bytes_owned(&bytes).expect("reads"), before, "the hue left out");
}

/// [TrackHints] as wire w3.0 wrote them, before [TrackHints::colour].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct TrackHintsBefore {
    place: PlaceHint,
    shown: ShownHint,
    size: SizeClass,
}

/// Hints written before the colour hint (TL-161) read with none; a colour hint is left out by a reader of w3.0.
#[test]
fn colour_hints_read_across_their_version() {
    let before = TrackHintsBefore {
        place: PlaceHint::ByPath,
        shown: ShownHint::Hidden,
        size: SizeClass::Large,
    };
    let read = TrackHints::from_ww_bytes_owned(&before.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(
        read,
        TrackHints {
            place: PlaceHint::ByPath,
            shown: ShownHint::Hidden,
            size: SizeClass::Large,
            colour: None
        }
    );
    let hinted = read.with_colour(ColourHint::named(ColourFamily::Motion, "forward"));
    let bytes = hinted.to_ww_bytes_owned().expect("encodes");
    assert_eq!(TrackHintsBefore::from_ww_bytes_owned(&bytes).expect("reads"), before, "the colour left out");
    assert_eq!(TrackHints::from_ww_bytes_owned(&bytes).expect("reads"), hinted);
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
fn user_log() {
    rt(&ActorDefOwned { id: ActorId(9), name: "roman".into(), kind: ActorKind::Person });
    rt(&marker());
    rt(&LabelOwned { text: "speech".into(), colour: None });
    rt(&item());
    rt(&Place::At(Tick(3)));
    rt(&GradeOwned { score: -2, note: "late".into() });
    let stroke = ShapeOwned::Stroke(vec![Point::at(0.0, 0.5), Point::at(0.25, 1.0), Point::at(1.0, 0.0)]);
    rt(&DrawingOwned {
        on: DrawOn::Row,
        shape: stroke,
        colour: None,
        width: 2,
        values: None,
    });
    let blur = ShapeOwned::Rect { a: Point::at(0.1, 0.1), b: Point::at(0.4, 0.3) };
    rt(&DrawingOwned {
        on: DrawOn::Picture,
        shape: blur,
        colour: Some(Colour { r: 0, g: 0, b: 0, a: 255 }),
        width: 0,
        values: None,
    });
    // a lasso on a series lane's values (TL-207)
    let lasso = ShapeOwned::Lasso(vec![Point::at(0.0, 0.0), Point::at(1.0, 0.5), Point::at(0.2, 1.0)]);
    rt(&DrawingOwned {
        on: DrawOn::Row,
        shape: lasso,
        colour: None,
        width: 2,
        values: Some(ValueSpan { top: 3.5, bottom: -1.25 }),
    });
}

/// A point holds fractions of its surface to 0..=1 and gives them back within one step of 1/65535.
#[test]
fn points_are_fractions_of_their_surface() {
    assert_eq!(Point::at(-1.0, 2.0), Point { x: 0, y: Point::ONE });
    assert_eq!(Point::at(f64::NAN, 1.0).x, 0, "NaN is the near edge");
    let (x, y) = Point::at(0.3, 0.7).fractions();
    assert!((x - 0.3).abs() < 1.0 / 65535.0 && (y - 0.7).abs() < 1.0 / 65535.0, "{x} {y}");
}

#[test]
fn media() {
    rt(&MediaRefOwned {
        path: "/data/cam1.mp4".into(),
        size_bytes: 1 << 33,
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
    let first = read.anchors.iter().next().expect("one anchor").expect("decodes");
    assert!(matches!(first.on, On::Items { field: "header.len", .. }), "{:?}", first.on);
    assert_eq!(read.payload.ty.path, "Marker");
    let marker = Marker::from_ww_bytes(read.payload.value.as_slice()).expect("payload decodes");
    assert_eq!(marker.name, "clap");
}

#[test]
fn track_id_is_ww_tapes() {
    // the key without dimensions; FNV-1a of key, then each name and value with a 0 byte after
    assert_eq!(track_id(ww_tape::TrackKey::new(42), []).get(), 42);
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
    let owned = type_ref_owned("RunRecord");
    let lib = type_ref("RunRecord");
    assert_eq!(lib.path, owned.path);
    assert_eq!(lib.krate.crate_id, "eventfull_core");
    assert_eq!(lib.krate, crate_version());
    assert_eq!(lib.bundle.as_slice(), SNAPSHOT_API_HASH.as_slice());
    assert_eq!(
        (lib.wire, owned.wire),
        (Some(WIRE_WITHOUT_BLOBS), Some(WIRE_WITHOUT_BLOBS)),
        "the oldest wire that reads it"
    );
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

fn describe(manifest: Vec<ChainEntryOwned>) -> RunDescribeOwned {
    RunDescribeOwned {
        id: run(1),
        record: run_record(),
        notes: vec![StoreNote::Backfill { of: run(2) }],
        manifest,
        ends: Vec::new(),
    }
}

#[test]
fn run_describe() {
    rt(&describe(vec![
        ChainEntryOwned { chain: ChainRef::Shared, tracks: vec![TrackId(1), TrackId(2)] },
        ChainEntryOwned { chain: ChainRef::Stream(TrackId(9)), tracks: vec![] },
    ]));
}

#[test]
fn a_manifest_costs_a_few_bytes_per_track() {
    let base = rt(&describe(Vec::new())).len() as u64;
    let shared = |n: u64| describe(vec![ChainEntryOwned { chain: ChainRef::Shared, tracks: (0..n).map(TrackId).collect() }]);
    let streams = |n: u64| {
        describe(
            std::iter::once(ChainEntryOwned { chain: ChainRef::Shared, tracks: vec![] })
                .chain((0..n).map(|i| ChainEntryOwned { chain: ChainRef::Stream(TrackId(i)), tracks: vec![] }))
                .collect(),
        )
    };
    for n in [10u64, 1_000, 10_000] {
        let (e, s) = (rt(&shared(n)).len() as u64, rt(&streams(n)).len() as u64);
        println!("{n} tracks: {e} B shared, {s} B as streams");
        assert!(e <= base + 64 + 9 * n, "{n} shared tracks: {e} B");
        assert!(s <= base + 64 + 16 * n, "{n} stream tracks: {s} B");
    }
}

/// A track head round-trips with its kept bytes and pruned spans, and its bytes borrow back.
#[test]
fn track_head() {
    let head = TrackHeadOwned {
        run: run(2),
        track: TrackId(5),
        len: 3 * 4096,
        kept: vec![
            HeadBytesOwned { offset: 0, bytes: vec![1; 200] },
            HeadBytesOwned { offset: 4000, bytes: vec![2; 96] },
        ],
        pruned: vec![ByteSpan { offset: 4096, len: 8000 }],
    };
    let bytes = rt(&head);
    let borrowed = TrackHead::from_ww_bytes(&bytes).expect("borrowed");
    assert_eq!(
        borrowed.kept.iter().map(|k| k.map(|k| k.offset)).collect::<Result<Vec<_>, _>>().expect("kept"),
        vec![0, 4000]
    );
}
