//! A project's id read from its file's start alone ([ProjectFile::read_id]): the first piece's head names the project,
//! the format item after it is checked first, and nothing past it is read.

use eventfull_core::{FILE_FORMAT_PATH, FileFormat, ProjectId, WireVersion};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, Refused, RunOptions, Store, StoreError, StoreOptions};
use shrink_wrap::prelude::*;
use ww_tape::{
    BlockId, BlockKind, BlockWriter, ChainOptions, ClockOrigin, ClockSpec, ClockTime, EventsDef, Items, Magnitude, MemPieces, PieceTapes,
    Segment, SessionTag, TrackKind, TrackRepeat, TrackSpec, TypeRef, TypedItem,
};
use ww_tape_mux::{ItemCarry, MuxOptions, TapeMux};

use crate::common;

/// The project every file here names.
const ID: ProjectId = ProjectId([0x5a; 16]);

/// A project file's start as a writer puts it: its head naming [ID], then its format item of `wire` and one record
/// of a track. None: the record and no format, as the store wrote before w1.0.
fn head_of(wire: Option<WireVersion>) -> Vec<u8> {
    let tapes = MemPieces::new();
    let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
    let mux = TapeMux::create(tapes.clone(), ID.to_tape(), 0, &[], options, MuxOptions::default()).expect("a mux");
    if let Some(wire) = wire {
        let value = FileFormat { wire }.to_ww_bytes_owned().expect("encodes");
        let item = TypedItem {
            ty: eventfull_core::type_ref(FILE_FORMAT_PATH),
            value: RefVec::new_bytes(&value),
        };
        mux.put_item(&item, ItemCarry::Every).expect("the format is put");
    }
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
    let mut buf = vec![0u8; 256];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, BlockId::new(SessionTag::from_u32(0), 0), &[clock]).expect("a block");
    b.push(track, ClockTime::new(clock, 1), &[b"an entry"]).expect("the record");
    let len = b.finish();
    buf.truncate(len);
    mux.records().send(buf).expect("the record is sent");
    mux.close().expect("closed");
    tapes.get(&0).expect("the file").expect("written").to_vec().expect("its bytes")
}

/// The id read of a file holding `bytes`.
fn read_id(bytes: &[u8]) -> Result<ProjectId, StoreError> {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    std::fs::write(&path, bytes).expect("written");
    ProjectFile::read_id(&path)
}

fn refused(r: Result<ProjectId, StoreError>, want: &Refused) {
    match r {
        Err(StoreError::Refused(r)) => assert_eq!(&r, want),
        other => panic!("refused as {want:?}: {other:?}"),
    }
}

#[test]
fn the_id_reads_from_a_written_project() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = common::project_path(dir.path());
    let project = ProjectFile::create(&path, ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() }).expect("created");
    let id = project.id();
    project.close().expect("closed");
    common::write(dir.path(), 400, 3, RunOptions::deterministic());
    assert_eq!(ProjectFile::read_id(&path).expect("its id"), id);
}

#[test]
fn the_id_reads_while_a_run_is_written() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = common::project_path(dir.path());
    let mut w = common::start(dir.path(), 5, RunOptions::deterministic());
    common::push_events(&mut w, 400, 5);
    let id = ProjectFile::read_id(&path).expect("its id while the run is written");
    w.close(CloseAs::Closed).expect("closed");
    let store = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("opens");
    assert_eq!(id, store.project().id());
}

#[test]
fn a_file_of_this_builds_format_names_its_project() {
    assert_eq!(read_id(&head_of(Some(eventfull_core::VERSION))).expect("its id"), ID);
}

#[test]
fn a_file_this_build_does_not_read_is_refused() {
    let reads = eventfull_core::VERSION;
    for wire in [reads.next_revision(), reads.next_line(), WireVersion::new(0, 3)] {
        refused(read_id(&head_of(Some(wire))), &Refused::FileFormat { file: Some(wire), reads });
    }
    refused(read_id(&head_of(None)), &Refused::FileFormat { file: None, reads });
}

#[test]
fn a_file_still_being_written_past_its_head_names_its_project() {
    let bytes = head_of(Some(eventfull_core::VERSION));
    let head = ww_tape::block_len(&bytes).expect("a head block");
    for len in [head, head + 1, head + 40] {
        assert_eq!(read_id(&bytes[..len]).expect("its id"), ID, "{len} bytes");
    }
}

#[test]
fn a_file_that_is_not_a_project_is_refused() {
    let bytes = head_of(Some(eventfull_core::VERSION));
    let head = ww_tape::block_len(&bytes).expect("a head block");
    refused(read_id(&bytes[..head - 1]), &Refused::NotAProject);
    refused(read_id(&[]), &Refused::NotAProject);
    refused(read_id(&[0x77; 4096]), &Refused::NotAProject);
    let dir = tempfile::tempdir().expect("a folder");
    let volts = crate::series::voltage();
    let mut w = common::start(dir.path(), 5, RunOptions::deterministic());
    let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32));
    w.add_series_track(&volts, eventfull_time::Tick(0), codec).expect("a series of its own");
    w.push_samples(volts.number.get(), &[1, 2, 3]).expect("samples");
    let closed = w.close(CloseAs::Closed).expect("closed");
    let stream = closed.streams.values().next().expect("a stream file");
    let path = stream.first().expect("a piece").path.clone().expect("a file");
    refused(ProjectFile::read_id(&path), &Refused::NotAProject);
    match ProjectFile::read_id(&dir.path().join("none.wwt")) {
        Err(StoreError::Io { .. }) => {}
        other => panic!("a missing file doesn't open: {other:?}"),
    }
}
