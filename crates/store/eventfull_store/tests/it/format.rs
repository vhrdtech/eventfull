//! The wire of a store's files (CORE-155): every track and typed item of `eventfull_core`'s types states the wire
//! version of the values it holds, in every piece of a project file and of a stream file, and a build refuses a file of
//! a newer revision or of another wire line, or one whose types state none, before it reads anything of it; the
//! refused open leaves the file as it was.

use std::path::Path;

use eventfull_core::WireVersion;
use eventfull_store::{
    ChainReader, Described, PieceBytes, ProjectFile, ProjectOptions, ReadMode, Refused, RunOptions, Store, StoreError, StoreOptions,
};
use shrink_wrap::prelude::*;
use ww_tape::{
    ChainOptions, ClockOrigin, ClockSpec, DescribeOwned, EventsDef, Items, Magnitude, PieceTapes, Segment, TrackKind, TrackRepeat,
    TrackSpec, TypeRef,
};
use ww_tape_mux::{MuxOptions, TapeMux};

use crate::common;

/// Small pieces, so that the run's files are cut several times.
fn cut_often() -> RunOptions {
    let cut = ww_tape::CutPolicy {
        bytes: exact_units::Bytes::new(16 << 10),
        ..ww_tape::CutPolicy::default()
    };
    RunOptions { cut, ..RunOptions::deterministic() }
}

/// Each piece of the file `bytes`, as its own bytes.
pub(crate) fn pieces(bytes: &[u8]) -> Vec<Vec<u8>> {
    let r = ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Prefix).expect("the file reads");
    let mut starts: Vec<usize> = (r.pieces().first()..r.pieces().end())
        .map(|i| usize::try_from(r.piece_info(i).expect("a piece").start).expect("in memory"))
        .collect();
    starts.push(bytes.len());
    starts.windows(2).map(|w| bytes[w[0]..w[1]].to_vec()).collect()
}

/// The wire of `eventfull_core`'s types a reader of `bytes` alone finds.
pub(crate) fn wire_of(bytes: &[u8]) -> Option<WireVersion> {
    let r = ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Prefix).expect("the piece reads alone");
    r.described().wire()
}

crate::common::on_both_layouts! {
fn every_piece_of_a_file_with_a_run_states_the_wire_of_owned_clocks() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut w = common::start(dir.path(), 5, cut_often());
    common::push_events(&mut w, 400, 5);
    let volts = crate::series::voltage();
    let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32));
    w.add_series_track(&volts, eventfull_time::Tick(0), codec).expect("a series of its own");
    let samples: Vec<i32> = (0..40_000).map(|i| (i * 7919) % 1_000_003).collect();
    for batch in samples.chunks(1000) {
        w.push_samples(volts.number.get(), batch).expect("samples");
    }
    let closed = w.close(eventfull_store::CloseAs::Closed).expect("closed");
    let project = std::fs::read(common::project_path(dir.path())).expect("the project file");
    let project_pieces = pieces(&project);
    assert!(project_pieces.len() > 1, "the project file is cut: {} pieces", project_pieces.len());
    for (i, p) in project_pieces.iter().enumerate() {
        // from the series on, an older build does not find a track in a folder
        let wire = if common::in_folders() && i > 0 { eventfull_core::WIRE_OF_KEEP_FOLDERS } else { eventfull_core::WIRE_OF_OWNED_CLOCKS };
        assert_eq!(wire_of(p), Some(wire), "piece {i} of the project file");
    }
    assert!(!closed.streams.is_empty(), "the series have stream files");
    for (track, closed_pieces) in &closed.streams {
        let path = &closed_pieces.first().expect("a piece").path;
        let stream = std::fs::read(path.as_ref().expect("a file")).expect("the stream file");
        let stream_pieces = pieces(&stream);
        for (i, p) in stream_pieces.iter().enumerate() {
            assert_eq!(wire_of(p), Some(eventfull_core::WIRE_OF_OWNED_CLOCKS), "piece {i} of the stream file of {track:?}");
        }
    }
}
}

/// The project track's definition as a build of wire `wire` puts it: `eventfull_core`'s entry type stating `wire`.
fn project_track(clock: ww_tape::ClockNum, wire: Option<WireVersion>) -> TrackSpec<'static> {
    let root = ww_tape::api_root_id("eventfull_store");
    TrackSpec {
        key: ww_tape::track_key(root, &[Segment::Name(eventfull_store::project::PROJECT_TRACK)]),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::ShrinkWrap(TypeRef {
            wire,
            ..eventfull_core::type_ref(eventfull_store::project::ENTRY_PATH)
        }),
        label: "project",
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// Write a project with one run under `root`, then append a piece defining its project track again on `wire`, as a
/// build of that wire does when it opens the file.
fn project_of_wire(root: &Path, wire: WireVersion) -> Vec<u8> {
    common::write(root, 20, 3, RunOptions::deterministic());
    let path = common::project_path(root);
    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("the project opens");
    let id = project.id();
    project.close().expect("an open that wrote nothing closes");
    let tapes = ww_tape_fs::FilePieces::file(&path);
    let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
    let (mux, _) = TapeMux::resume(tapes, id.to_tape(), 0, options, MuxOptions::default()).expect("the writer resumes");
    let clock = mux
        .define_clock(ClockSpec {
            key: ww_tape::clock_key(ww_tape::api_root_id("eventfull_store"), &[Segment::Name(eventfull_store::project::ENTRY_CLOCK)], 1),
            rate: Magnitude::pow10(9).into(),
            resolution: Magnitude::pow10(-9).into(),
            origin: ClockOrigin::UnixEpoch,
            label: eventfull_store::project::ENTRY_CLOCK,
            owner: [0; 32],
        })
        .expect("the entry clock");
    let track = mux.define_track(project_track(clock, Some(wire))).expect("the project track again");
    mux.put_definitions(&[track]).expect("its definition");
    mux.close().expect("closed");
    std::fs::read(&path).expect("the project file")
}

/// Every way of opening the project under `root` is refused for its wire `file`, and leaves `bytes` as they were.
fn assert_refused(root: &Path, bytes: &[u8], file: Option<WireVersion>) {
    assert_refused_as(root, bytes, &Refused::WireLine { krate: "eventfull_core", file, reads: eventfull_core::VERSION });
}

/// Every way of opening the project under `root` is refused as `want`, and leaves `bytes` as they were.
fn assert_refused_as(root: &Path, bytes: &[u8], want: &Refused) {
    let path = common::project_path(root);
    let refused = |what: &str, e: StoreError| match e {
        StoreError::Refused(r) => assert_eq!(&r, want, "{what}"),
        e => panic!("{what}: {e}"),
    };
    refused("a project open", ProjectFile::open(&path, ProjectOptions::deterministic()).err().expect("refused"));
    refused("a store open", Store::open(&path, StoreOptions::deterministic()).expect_err("refused"));
    let watched = eventfull_store::Follow::Watched { poll: std::time::Duration::from_secs(1) };
    for follow in [eventfull_store::Follow::OnRefresh, watched] {
        refused(
            &format!("a store open to read, {follow:?}"),
            Store::open_read(&path, StoreOptions::deterministic(), follow).expect_err("refused"),
        );
    }
    refused(
        "a reader",
        ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Prefix).err().expect("refused"),
    );
    refused(
        "a salvage",
        ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Salvage).err().expect("refused"),
    );
    assert_eq!(std::fs::read(&path).expect("the project file"), bytes, "a refused open writes nothing");
}

#[test]
fn a_file_of_a_newer_revision_is_refused_with_a_message() {
    let dir = tempfile::tempdir().expect("a folder");
    let newer = eventfull_core::VERSION.next_revision();
    let bytes = project_of_wire(dir.path(), newer);
    assert_refused(dir.path(), &bytes, Some(newer));
    let e = ProjectFile::open(&common::project_path(dir.path()), ProjectOptions::deterministic())
        .err()
        .expect("refused");
    let message = e.to_string();
    assert!(message.contains(&format!("eventfull_core's types on wire {newer}")), "{message}");
    assert!(message.contains("open it with a newer eventfull"), "{message}");
}

/// A reader of one run takes the project's index, which gives it that run's definitions alone: the file is refused for
/// what another owner's state too, and tells the newest wire of them all (CORE-225).
#[test]
fn a_runs_reader_goes_by_the_wires_of_the_whole_file() {
    let read = |wire| {
        let dir = tempfile::tempdir().expect("a folder");
        project_of_wire(dir.path(), wire);
        let path = common::project_path(dir.path());
        let same = tempfile::tempdir().expect("a folder");
        let run = common::write(same.path(), 20, 3, RunOptions::deterministic()).0.id;
        eventfull_store::RunReader::open(&path, run, ReadMode::Prefix).map(|r| r.events.described().wire())
    };
    assert_eq!(read(eventfull_core::VERSION).expect("reads"), Some(eventfull_core::VERSION));
    let newer = eventfull_core::VERSION.next_revision();
    let want = Refused::WireLine {
        krate: "eventfull_core",
        file: Some(newer),
        reads: eventfull_core::VERSION,
    };
    match read(newer) {
        Err(StoreError::Refused(r)) => assert_eq!(r, want),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_of_another_line_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let wire = eventfull_core::VERSION.next_line();
    let bytes = project_of_wire(dir.path(), wire);
    assert_refused(dir.path(), &bytes, Some(wire));
    let e = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect_err("refused");
    assert!(e.to_string().contains("a newer line"), "{e}");
}

/// Files of wire w2.2, the last line that knew `FileFormat`, are of another line now.
#[test]
fn a_file_of_the_w2_line_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let wire = WireVersion::new(2, 2);
    assert_ne!(wire.line, eventfull_core::VERSION.line, "w2 is no longer this build's line");
    let bytes = project_of_wire(dir.path(), wire);
    assert_refused(dir.path(), &bytes, Some(wire));
}

/// Files of wire w3.2, whose typed items and dimensions were ww_tape's w1 line, are of another line now.
#[test]
fn a_file_of_the_w3_line_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let wire = WireVersion::new(3, 2);
    assert_ne!(wire.line, eventfull_core::VERSION.line, "w3 is no longer this build's line");
    let bytes = project_of_wire(dir.path(), wire);
    assert_refused(dir.path(), &bytes, Some(wire));
}

#[test]
fn a_file_of_this_builds_wire_or_an_older_revision_reopens_and_reads() {
    let older = WireVersion::new(eventfull_core::VERSION.line.0, 0);
    for wire in [eventfull_core::VERSION, older] {
        let dir = tempfile::tempdir().expect("a folder");
        let bytes = project_of_wire(dir.path(), wire);
        let r = ChainReader::open(PieceBytes::from(vec![bytes]), ReadMode::Prefix).expect("reads");
        // its run owns its clocks, which its describe states
        let newest = wire.max(eventfull_core::WIRE_OF_OWNED_CLOCKS);
        assert_eq!(r.described().wire(), Some(newest), "the newest wire stated");
        let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("opens");
        assert_eq!(store.project().state().runs.len(), 1, "its run");
    }
}

/// A writer refuses a type on the design line or stating no wire, so a file of one is one written before ww_tape
/// 0.20.0: the definition read is refused, and nothing of it is taken.
#[test]
fn a_type_on_the_design_line_or_stating_none_is_refused() {
    for wire in [None, Some(WireVersion::new(0, 3))] {
        let item = ww_tape::TypedItemOwned {
            ty: ww_tape::TypeRefOwned { wire, ..eventfull_core::type_ref_owned("RunDescribe") },
            value: vec![1, 2, 3],
        };
        let mut d = Described::default();
        d.take(&DescribeOwned::Item(item).to_ww_bytes_owned().expect("encodes")).expect("taken");
        assert_eq!(
            d.refused(),
            Some(Refused::WireLine {
                krate: "eventfull_core",
                file: wire,
                reads: eventfull_core::VERSION
            })
        );
        assert_eq!((d.wire(), d.changes()), (None, 0), "nothing of it taken");
        let e = StoreError::Refused(d.refused().expect("refused"));
        let want = if wire.is_none() {
            "no wire version stated"
        } else {
            "of another line"
        };
        assert!(e.to_string().contains(want), "{e}");
    }
}

/// A tape's producer states ww_tape's wire line: this line (w2.0), an older one and none read; a newer major line is
/// refused, the line named in the error the user sees.
#[test]
fn a_tape_of_a_newer_ww_tape_line_is_refused_by_its_line() {
    let newer = WireVersion::new(ww_tape::WIRE.line.0 + 1, 0);
    for (wire, refused) in [
        (Some(newer), true),
        (Some(ww_tape::WIRE), false),
        (Some(WireVersion::new(1, 1)), false),
        (None, false),
    ] {
        let producer = ww_tape::ProducerOwned { name: "a producer".into(), wire };
        let mut d = Described::default();
        d.take(&DescribeOwned::Producer(producer).to_ww_bytes_owned().expect("encodes")).expect("taken");
        if !refused {
            assert_eq!(d.refused(), None, "{wire:?} reads");
            continue;
        }
        let want = Refused::WireLine { krate: "ww_tape", file: wire, reads: ww_tape::WIRE };
        assert_eq!(d.refused(), Some(want));
        let e = StoreError::Refused(want).to_string();
        assert!(e.contains(&format!("wire {newer}")) && e.contains("a newer line"), "{e}");
    }
}

/// Another writer's typed item names no type of `eventfull_core`: the store does not check its wire.
#[test]
fn another_crates_type_is_not_the_stores_to_refuse() {
    let krate = ww_version::FullVersionOwned::new("other".into(), ww_version::VersionOwned::new(1, 0, 0));
    let item = ww_tape::TypedItemOwned {
        ty: ww_tape::TypeRefOwned { krate, wire: None, ..eventfull_core::type_ref_owned("Thing") },
        value: vec![],
    };
    let mut d = Described::default();
    d.take(&DescribeOwned::Item(item).to_ww_bytes_owned().expect("encodes")).expect("taken");
    assert_eq!((d.refused(), d.wire()), (None, None));
}

/// The file `bytes` as ww_tape format `version` labels it: each block's version byte set and its CRC made again, so
/// every block reads and none has a body this build knows.
fn as_format(bytes: &[u8], version: u8) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let mut at = 0;
    while at < out.len() {
        let len = ww_tape::block_len(&out[at..]).expect("blocks back to back");
        let block = &mut out[at..at + len];
        block[4] = version;
        common::reseal(block);
        at += len;
    }
    out
}

/// A project file of ww_tape format 1 is refused as of that format by every open, the id and state reads and a run
/// read, never as no project: the first piece's head is of another format, whose body this build doesn't read.
#[test]
fn a_file_of_ww_tape_format_1_is_refused_as_of_another_format() {
    assert_ne!(ww_tape::VERSION, 1, "format 1 is another format");
    let dir = tempfile::tempdir().expect("a folder");
    let (closed, _) = common::write(dir.path(), 20, 3, RunOptions::deterministic());
    let path = common::project_path(dir.path());
    let bytes = as_format(&std::fs::read(&path).expect("the project file"), 1);
    let head = ww_tape::Block::read(&bytes[..ww_tape::block_len(&bytes).expect("a head")]).expect("the head reads");
    assert_eq!((head.version, head.kind, head.body_known()), (1, ww_tape::BlockKind::PieceHead, false));
    std::fs::write(&path, &bytes).expect("written back");
    let want = Refused::OtherFormat { version: 1 };
    assert_refused_as(dir.path(), &bytes, &want);
    let reads = [
        ("an id read", ProjectFile::read_id(&path).map(|_| ())),
        ("a state read", ProjectFile::read_state(&path).map(|_| ())),
        ("a run read", eventfull_store::RunReader::open(&path, closed.id, ReadMode::Prefix).map(|_| ())),
    ];
    for (what, read) in reads {
        match read.expect_err(what) {
            StoreError::Refused(r) => assert_eq!(r, want, "{what}"),
            e => panic!("{what}: {e}"),
        }
    }
    assert_eq!(std::fs::read(&path).expect("the project file"), bytes, "a refused read writes nothing");
}
