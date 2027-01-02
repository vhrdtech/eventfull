//! Messages that between them have every kind of ask and answer.

use eventfull_core::{
    ActorDefOwned, ActorId, ActorKind, AnchorOwned, EntryRef, Eviction, FactRef, KeepWindow, NotOnDisk, OnOwned, Place, PlaceHint,
    ProducerOwned, ProjectId, ProjectRef, RunId, RunRecordOwned, ShownHint, SizeClass, TrackHints, TrackId, TypeRefOwned, TypedItemOwned,
    UserItemOwned,
};
use eventfull_marks_api::*;
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, ClockSpan, MapSegment, Rate, Resolution, Tick, TickSpan};
use exact_units::{Bytes, Count, Magnitude};
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};
use ww_version::{FullVersionOwned, WireVersion};

pub const RUN: RunId = RunId { record: [7; 16], nonce: 9 };
pub const PROJECT: ProjectId = ProjectId([3; 16]);
pub const LANE: LaneKey = LaneKey { track: TrackId(5), project: Some(PROJECT), run: Some(RUN) };
pub const CLOCK: ClockKey = ClockKey(11);
const FACT: FactRef = FactRef { run: RUN, ordinal: 2 };
pub const ENTRY: EntryRef = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 4 });
pub const AT: At = At { session: SessionId([1; 16]), version: 12 };
const STAMP: Stamp = Stamp([6; 16]);

pub fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("in order")
}

pub fn ranges() -> RangesOwned {
    RangesOwned::Of(vec![ClockRangesOwned { clock: CLOCK, ranges: vec![span(0, 10), span(20, 30)] }])
}

/// Every kind of ask.
pub fn asks() -> Vec<AskOwned> {
    let lanes = LanesOwned::Of(vec![LANE]);
    vec![
        AskOwned::Project,
        AskOwned::Clocks(ClocksAskOwned { clocks: ClocksOfOwned::All, rows: Count::new(10) }),
        AskOwned::Clocks(ClocksAskOwned { clocks: ClocksOfOwned::Of(vec![CLOCK]), rows: Count::new(10) }),
        AskOwned::Tracks(TracksAskOwned {
            lanes: LanesOwned::All,
            apart: vec![PROJECT],
            after: Some(LANE),
            rows: Count::new(10),
        }),
        AskOwned::Runs(RunsAskOwned {
            runs: RunsOfOwned::Of(vec![RUN]),
            lanes: lanes.clone(),
            apart: vec![],
            ranges: ranges(),
            after: Some(RUN),
            rows: Count::new(10),
            with_records: true,
        }),
        AskOwned::User(UserAskOwned {
            lanes,
            with_trackless: true,
            ranges: RangesOwned::All,
            after: Some(ENTRY),
            rows: Count::new(10),
        }),
        AskOwned::Items(ItemsAskOwned {
            lanes: vec![LANE, LaneKey::from(TrackId(8))],
            apart: vec![],
            ranges: ranges(),
            head: Some(Bytes::new(64)),
            items: Count::new(100),
        }),
        AskOwned::Types(TypesAskOwned { bundles: vec![BundleNameOwned { hash: vec![1, 2, 3] }] }),
    ]
}

fn hello() -> HelloOwned {
    HelloOwned {
        contracts: vec![ContractOwned { name: NAME.into(), wire: VERSION, hash: Some(API_HASH) }],
        message: limits::MESSAGE_MAX,
        on_the_way: limits::ON_THE_WAY_MAX,
        session: Some(AT.session),
        may: May { question: true, call: false },
    }
}

/// Every kind of message of a window.
pub fn up() -> Vec<UpOwned> {
    let want = WantOwned {
        view: ViewId(1),
        keep: vec![AskId(1)],
        asks: (2..)
            .zip(asks())
            .map(|(id, ask)| NewAskOwned { id: AskId(id), held: vec![Some(STAMP)], ask })
            .collect(),
    };
    let question = QuestionAskOwned {
        id: QuestionId(1),
        question: "{}".into(),
        items: Count::new(5),
        values: Count::new(6),
    };
    [
        UpBodyOwned::Taken,
        UpBodyOwned::Hello(hello()),
        UpBodyOwned::Want(want),
        UpBodyOwned::Question(question),
        UpBodyOwned::Stop(QuestionId(1)),
        UpBodyOwned::Call(CallAskOwned { id: CallId(1), bytes: vec![1, 2] }),
    ]
    .into_iter()
    .zip(1..)
    .map(|(body, number)| UpOwned { number, taken: 3, body })
    .collect()
}

pub fn user_row() -> UserRowOwned {
    let ty = TypeRefOwned {
        bundle: vec![1, 2],
        krate: FullVersionOwned::new("app".into(), ww_version::VersionOwned::new(1, 2, 3)),
        path: "Note".into(),
        wire: Some(WireVersion::new(1, 0)),
    };
    let item = UserItemOwned {
        id: ENTRY,
        anchors: vec![AnchorOwned {
            clock: CLOCK,
            place: Place::At(Tick(5)),
            on: OnOwned::Track(TrackId(5)),
            run: None,
        }],
        parent: None,
        payload: TypedItemOwned { ty, value: vec![9] },
        based_on: None,
        attachments: vec![],
    };
    UserRowOwned {
        id: ENTRY,
        changed: ENTRY,
        by: Some(ActorId(1)),
        wall: Some(Tick(99)),
        item: UserHeldOwned::Here(item),
    }
}

fn holes() -> Vec<HoleRow> {
    let missing = [
        Missing::Gone,
        Missing::NoTrack,
        Missing::Unreadable,
        Missing::OtherClock(CLOCK),
        Missing::UnknownClock,
        Missing::OtherShape,
        Missing::Pruned,
        Missing::Away,
    ];
    let whys = [
        DropKind::PastWindow(KeepWindow { age: None, bytes: Some(Bytes::new(10)) }),
        DropKind::Unjudged(Bytes::new(1)),
        DropKind::KeptFull(Bytes::new(2)),
        DropKind::LetGo(Bytes::new(3)),
        DropKind::NotOnDisk(NotOnDisk::WriterStopped),
        DropKind::NotOnDisk(NotOnDisk::DiskRefused),
    ];
    let evicted = Eviction {
        span: span(1, 2),
        bytes_max: Bytes::new(8),
        first: Tick(1),
        last: Tick(2),
    };
    missing
        .into_iter()
        .map(HoleKind::Missing)
        .chain([
            HoleKind::Backfill(Missing::Gone),
            HoleKind::Damaged,
            HoleKind::Pruned,
            HoleKind::Gap,
            HoleKind::Evicted(evicted),
        ])
        .chain(whys.map(|why| {
            HoleKind::Dropped(Dropped {
                first: 1,
                end: 2,
                bytes: Bytes::new(3),
                rule: Some(FACT),
                why,
                has_overview: true,
            })
        }))
        .map(|why| HoleRow { layer: UNib32(0), run: UNib32(0), span: span(1, 2), why })
        .collect()
}

pub fn lane_part() -> LanePartOwned {
    let item = ItemRowOwned {
        run: UNib32(0),
        layer: UNib32(0),
        ordinal: 4,
        open: true,
        start: Tick(1),
        end: Tick(3),
        flags: 2,
        suspect: false,
        len: Bytes::new(8),
        head: vec![1, 2, 3],
    };
    LanePartOwned {
        lane: 0,
        clock: Some(CLOCK),
        runs: vec![RUN],
        items: vec![item],
        holes: holes(),
        end: LaneEnd::Whole(STAMP),
    }
}

fn track() -> TrackRowOwned {
    let def = TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey::new(5),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items: ItemsOwned::RawBytes,
        label: "a.b".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    };
    TrackRowOwned {
        lane: LANE,
        run: RUN,
        live: true,
        name: "a.b".into(),
        clock: CLOCK,
        counts_time: true,
        hints: TrackHints {
            place: PlaceHint::Auto,
            shown: ShownHint::Shown,
            size: SizeClass::Small,
            colour: None,
        },
        origin: vec![OriginRowOwned { name: "serial".into(), value: "7".into() }],
        def,
    }
}

fn runs() -> Vec<RunRowOwned> {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "recorder".into(),
            version: FullVersionOwned::new("app".into(), ww_version::VersionOwned::new(1, 2, 3)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    };
    let records = [
        RecordHeldOwned::None,
        RecordHeldOwned::Here(record),
        RecordHeldOwned::TooLarge(Bytes::new(9)),
        RecordHeldOwned::Unreadable,
    ];
    let stages = [RunStage::Live, RunStage::Closed, RunStage::Aborted, RunStage::Recovered];
    let shows = RunShows {
        lane: LANE,
        depth: 1,
        range: Some(ClockSpan { clock: CLOCK, span: span(1, 2) }),
        put: Some(FACT),
        concurrent: false,
    };
    let row = |(stage, record)| RunRowOwned {
        id: RUN,
        stage,
        hidden: false,
        removed: false,
        shows: vec![shows],
        more_shows: Count::new(2),
        record,
    };
    stages.into_iter().zip(records).map(row).collect()
}

fn clocks() -> ClocksPartOwned {
    let clock = Clock::new(
        CLOCK,
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        Resolution::new(Magnitude::pow10(-9)),
        "host".into(),
    )
    .expect("a clock");
    let map = ClockMap::new(CLOCK, ClockKey(12), vec![MapSegment::offset(Tick(0), Tick(5))]).expect("a map");
    let own = |from| MapRowOwned { map: (&map).into(), from, by_hand: true };
    ClocksPartOwned {
        clocks: vec![(&clock).try_into().expect("it counts time")],
        maps: vec![
            own(MapFromOwned::Track { track: TrackId(1), runs: vec![RUN] }),
            own(MapFromOwned::Run(RUN)),
            own(MapFromOwned::Hand),
            own(MapFromOwned::Hidden),
        ],
    }
}

/// Every kind of message of a home.
pub fn down() -> Vec<DownOwned> {
    let facts = ProjectFacts {
        id: PROJECT,
        read_only: true,
        lanes: Count::new(4),
        runs: Some(Count::new(5)),
        user_items: None,
    };
    let bundles = [
        BundleHeldOwned::Here(vec![1, 2]),
        BundleHeldOwned::NotKnown,
        BundleHeldOwned::TooLarge(Bytes::new(7)),
    ];
    let user = UserPartOwned {
        items: vec![user_row()],
        actors: vec![ActorDefOwned { id: ActorId(1), name: "somebody".into(), kind: ActorKind::Person }],
    };
    let page = |part| {
        DownBodyOwned::Page(PageOwned {
            ask: AskId(2),
            at: AT,
            end: PageEnd::Whole,
            stamp: Some(STAMP),
            part,
        })
    };
    [
        DownBodyOwned::Taken,
        DownBodyOwned::Hello(hello()),
        DownBodyOwned::May(May { question: false, call: true }),
        page(PartOwned::Same),
        page(PartOwned::Refused(Refusal::VersionGone)),
        page(PartOwned::Project(facts)),
        page(PartOwned::Clocks(clocks())),
        page(PartOwned::Tracks(vec![track()])),
        page(PartOwned::Runs(runs())),
        page(PartOwned::User(user)),
        page(PartOwned::Items(vec![lane_part()])),
        page(PartOwned::Types((0..).zip(bundles).map(|(bundle, held)| BundleRowOwned { bundle, held }).collect())),
        DownBodyOwned::News(NewsOwned {
            at: AT,
            tracks: MovedOwned::Of(vec![TrackId(5)]),
            runs: RunMovedOwned::Any,
            lanes: true,
            project: true,
        }),
        DownBodyOwned::Question(QuestionPartOwned {
            id: QuestionId(1),
            end: QuestionEnd::Whole,
            bytes: vec![123, 125],
        }),
        DownBodyOwned::Called(CalledOwned {
            id: CallId(1),
            end: CallEndOwned::Done { at: AT, bytes: vec![1] },
        }),
        DownBodyOwned::Called(CalledOwned { id: CallId(2), end: CallEndOwned::Refused(vec![2]) }),
        DownBodyOwned::Bye(Bye::Closed),
    ]
    .into_iter()
    .zip(1..)
    .map(|(body, number)| DownOwned { number, taken: 2, body })
    .collect()
}
