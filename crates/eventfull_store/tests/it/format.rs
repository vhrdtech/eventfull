//! The file format (CORE-135): every piece of a project file and of a stream file names the format of the
//! `eventfull_core` types it holds, and a build refuses a file of a newer revision or of another wire line, and a file of
//! the store that names none, before it reads anything of it; the refused open leaves the file as it was.

use std::path::Path;

use eventfull_core::{FILE_FORMAT_PATH, FileFormat, WireVersion};
use eventfull_store::{
    ChainReader, PieceBytes, ProjectFile, ProjectOptions, ReadMode, Refused, RunOptions, Store, StoreError, StoreOptions,
};
use shrink_wrap::prelude::*;
use ww_tape::{
    ChainOptions, ClockOrigin, ClockSpec, EventsDef, Items, Magnitude, MemPieces, OwnerId, PieceTapes, Segment, TrackKind, TrackRepeat,
    TrackSpec, TypeRef, TypedItem,
};
use ww_tape_mux::{ItemCarry, MuxOptions, TapeMux};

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
fn pieces(bytes: &[u8]) -> Vec<Vec<u8>> {
    let r = ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Prefix).expect("the file reads");
    let mut starts: Vec<usize> = (r.pieces().first()..r.pieces().end())
        .map(|i| usize::try_from(r.piece_info(i).expect("a piece").start).expect("in memory"))
        .collect();
    starts.push(bytes.len());
    starts.windows(2).map(|w| bytes[w[0]..w[1]].to_vec()).collect()
}

/// The format a reader of `bytes` alone finds.
fn format_of(bytes: &[u8]) -> Option<WireVersion> {
    let r = ChainReader::open(PieceBytes::from(vec![bytes.to_vec()]), ReadMode::Prefix).expect("the piece reads alone");
    r.described().format()
}

#[test]
fn every_piece_of_a_project_file_and_a_stream_file_names_this_builds_format() {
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
        assert_eq!(format_of(p), Some(eventfull_core::VERSION), "piece {i} of the project file");
    }
    assert!(!closed.streams.is_empty(), "the series have stream files");
    for (track, closed_pieces) in &closed.streams {
        let path = &closed_pieces.first().expect("a piece").path;
        let stream = std::fs::read(path.as_ref().expect("a file")).expect("the stream file");
        let stream_pieces = pieces(&stream);
        for (i, p) in stream_pieces.iter().enumerate() {
            assert_eq!(format_of(p), Some(eventfull_core::VERSION), "piece {i} of the stream file of {track:?}");
        }
    }
}

/// Write a project with one run under `root`, then append a piece naming file format `wire`, as a build of that format
/// writes before its first entry.
fn project_of_format(root: &Path, wire: WireVersion) -> Vec<u8> {
    common::write(root, 20, 3, RunOptions::deterministic());
    let path = common::project_path(root);
    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("the project opens");
    let id = project.id();
    project.close().expect("an open that wrote nothing closes");
    let tapes = ww_tape_fs::FilePieces::file(&path);
    let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
    let (mux, _) = TapeMux::resume(tapes, id.to_tape(), 0, options, MuxOptions::default()).expect("the writer resumes");
    let value = FileFormat { wire }.to_ww_bytes_owned().expect("encodes");
    let item = TypedItem {
        ty: eventfull_core::type_ref(FILE_FORMAT_PATH),
        value: RefVec::new_bytes(&value),
    };
    mux.put_item(&item, ItemCarry::Once).expect("the format is put");
    mux.close().expect("closed");
    std::fs::read(&path).expect("the project file")
}

/// Every way of opening the project under `root` is refused for its format `file`, and leaves `bytes` as they were.
fn assert_refused(root: &Path, bytes: &[u8], file: Option<WireVersion>) {
    let path = common::project_path(root);
    let want = Refused::FileFormat { file, reads: eventfull_core::VERSION };
    let refused = |what: &str, e: StoreError| match e {
        StoreError::Refused(r) => assert_eq!(r, want, "{what}"),
        e => panic!("{what}: {e}"),
    };
    refused("a project open", ProjectFile::open(&path, ProjectOptions::deterministic()).err().expect("refused"));
    refused("a store open", Store::open(&path, StoreOptions::deterministic()).expect_err("refused"));
    let follow = eventfull_store::Follow::OnRefresh;
    refused(
        "a store open to read",
        Store::open_read(&path, StoreOptions::deterministic(), follow).expect_err("refused"),
    );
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
    let bytes = project_of_format(dir.path(), newer);
    assert_refused(dir.path(), &bytes, Some(newer));
    let e = ProjectFile::open(&common::project_path(dir.path()), ProjectOptions::deterministic())
        .err()
        .expect("refused");
    let message = e.to_string();
    assert!(message.contains(&format!("format {newer}")), "{message}");
    assert!(message.contains("open it with a newer eventfull"), "{message}");
}

#[test]
fn a_file_of_another_line_is_refused() {
    for wire in [eventfull_core::VERSION.next_line(), WireVersion::new(0, 3)] {
        let dir = tempfile::tempdir().expect("a folder");
        let bytes = project_of_format(dir.path(), wire);
        assert_refused(dir.path(), &bytes, Some(wire));
        let e = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect_err("refused");
        assert!(e.to_string().contains("of another line"), "{e}");
    }
}

#[test]
fn a_file_of_this_builds_format_reopens_and_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let bytes = project_of_format(dir.path(), eventfull_core::VERSION);
    let r = ChainReader::open(PieceBytes::from(vec![bytes]), ReadMode::Prefix).expect("reads");
    assert_eq!(r.described().format(), Some(eventfull_core::VERSION));
    let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("opens");
    assert_eq!(store.project().state().runs.len(), 1, "its run");
}

/// A tape with the store's project track and one entry, and no file format: as the store wrote before w1.0.
fn project_without_format() -> Vec<u8> {
    let tapes = MemPieces::new();
    let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
    let mux = TapeMux::create(tapes.clone(), OwnerId([7; 32]), 0, &[], options, MuxOptions::default()).expect("a mux");
    let root = ww_tape::api_root_id("eventfull_store");
    let clock = mux
        .define_clock(ClockSpec {
            key: ww_tape::clock_key(root, &[Segment::Name("wall")], 1),
            rate: Magnitude::pow10(9).into(),
            resolution: Magnitude::pow10(-9).into(),
            origin: ClockOrigin::UnixEpoch,
            label: "wall",
        })
        .expect("the clock");
    let track = mux
        .define_track(TrackSpec {
            key: ww_tape::track_key(root, &[Segment::Name(eventfull_store::project::PROJECT_TRACK)]),
            clock,
            dimensions: RefVec::Slice { slice: &[] },
            items: Items::ShrinkWrap(TypeRef {
                bundle: RefVec::Slice { slice: &eventfull_core::SNAPSHOT_API_HASH },
                krate: eventfull_core::crate_version(),
                path: eventfull_store::project::ENTRY_PATH,
            }),
            label: "project",
            repeat: TrackRepeat::Stream,
            kind: TrackKind::Events(EventsDef::INSTANTS),
            relations: RefVec::Slice { slice: &[] },
            owner: [0; 32],
            defined_twice: false,
        })
        .expect("the project track");
    mux.put_definitions(&[track]).expect("its definition");
    mux.close().expect("closed");
    tapes.get(&0).expect("the file").expect("written").to_vec().expect("its bytes")
}

#[test]
fn a_file_of_the_store_without_a_format_is_refused() {
    let bytes = project_without_format();
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        let e = ChainReader::open(PieceBytes::from(vec![bytes.clone()]), mode).err().expect("refused");
        assert!(
            matches!(e, StoreError::Refused(Refused::FileFormat { file: None, reads }) if reads == eventfull_core::VERSION),
            "{mode:?}: {e}"
        );
        assert!(e.to_string().contains("written before format w1.0"), "{e}");
    }
}
