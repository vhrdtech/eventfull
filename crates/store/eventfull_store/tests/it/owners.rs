//! One chain in one file holding the tracks of several owners, as a project file holds its runs: a reader by owner
//! takes that owner's tracks and items alone, and a reader of the pieces' own tracks none of theirs.

use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceBytes, ReadMode, TrackOwner};
use shrink_wrap::prelude::RefVec;
use ww_tape::{
    ChainOptions, ClockNum, ClockOrigin, ClockSpec, EventsDef, Items, Magnitude, MemPieces, OwnerId, PieceTapes, Segment, TrackKind,
    TrackRepeat, TrackSpec, clock_key, track_key,
};
use ww_tape_mux::{EventsOptions, MuxOptions, TapeMux};

/// The pieces' owner: the project.
const PROJECT: OwnerId = OwnerId([0x70; 32]);
const A: OwnerId = OwnerId([0xa1; 32]);
const B: OwnerId = OwnerId([0xb2; 32]);
const ROOT: u64 = 0xef01;
/// Items per track and piece.
const ITEMS: i64 = 3;

fn clock() -> ClockSpec<'static> {
    ClockSpec {
        key: clock_key(ROOT, &[], 1),
        rate: Magnitude::pow10(9).into(),
        resolution: Magnitude::pow10(-9).into(),
        origin: ClockOrigin::Boot,
        label: "boot",
        owner: [0; 32],
    }
}

/// Track `x` of `owner`: the same key for every owner, as two runs of one producer have.
fn track(clock: ClockNum, owner: [u8; 32]) -> TrackSpec<'static> {
    TrackSpec {
        key: track_key(ROOT, &[Segment::Name("x")]),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::RawBytes,
        label: "x",
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner,
        defined_twice: false,
    }
}

/// The owners of the file's tracks and the first tick of each one's items: zeros for the pieces' own.
const OWNERS: [([u8; 32], i64); 3] = [(A.0, 100), (B.0, 200), ([0; 32], 300)];

/// A one-file chain of two pieces, each holding [ITEMS] items of track `x` of every owner of [OWNERS], the payload
/// naming the owner's first byte.
fn file() -> Vec<u8> {
    let tapes = MemPieces::new();
    let options = ChainOptions { tapes: PieceTapes::One, ..ChainOptions::default() };
    let mux = TapeMux::create(tapes.clone(), PROJECT, 0, &[], options, MuxOptions::default()).expect("a mux");
    let clock = mux.define_clock(clock()).expect("the clock");
    let mut handles: Vec<_> = OWNERS
        .iter()
        .map(|(owner, _)| {
            let number = mux.define_track(track(clock, *owner)).expect("a track per owner");
            mux.events(number, EventsOptions::default()).expect("a handle")
        })
        .collect();
    for piece in 0..2 {
        for (h, (owner, first)) in handles.iter_mut().zip(OWNERS) {
            for i in 0..ITEMS {
                let at = first + piece * ITEMS + i;
                h.push(at, at, 0, &[owner[0]]).expect("an item");
            }
            h.complete().expect("the chunk sent");
        }
        if piece == 0 {
            mux.cut().expect("a cut");
        }
    }
    for h in handles {
        h.finish().expect("the handle ends");
    }
    mux.close().expect("closed");
    tapes.get(&0).expect("the file").expect("written").to_vec().expect("its bytes")
}

/// What a reader of `owner` takes: the starts of its items and the first payload byte of each.
fn read(bytes: &[u8], mode: ReadMode, owner: TrackOwner) -> Vec<(i64, u8)> {
    let r = ChainReader::open_as(PieceBytes::from(vec![bytes.to_vec()]), mode, owner).expect("open");
    assert_eq!(r.pieces().len(), 2, "{owner:?}: the file is two pieces");
    let tracks: Vec<_> = r.tracks().collect();
    assert_eq!(tracks.len(), 1, "{owner:?}: one track of the owner's");
    let (id, def) = tracks.first().copied().expect("one track");
    let def = def.expect("its definition");
    assert_eq!(id, track_def_id(def), "{owner:?}");
    assert_eq!(r.described().tracks.len(), 1, "{owner:?}: only its definition is held");
    let items = r.items(id, None).expect("its items").items;
    items.iter().map(|i| (i.start, i.payload.first().copied().unwrap_or(0))).collect()
}

/// The items track `x` of `owner` holds, as [file] wrote them.
fn written(owner: [u8; 32]) -> Vec<(i64, u8)> {
    let (_, first) = OWNERS.iter().find(|(o, _)| *o == owner).copied().expect("an owner of the file");
    (first..first + 2 * ITEMS).map(|at| (at, owner[0])).collect()
}

#[test]
fn a_reader_by_owner_takes_one_owners_tracks_of_a_shared_chain() {
    let bytes = file();
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        assert_eq!(read(&bytes, mode, TrackOwner::Of(A)), written(A.0), "{mode:?}: A's");
        assert_eq!(read(&bytes, mode, TrackOwner::Of(B)), written(B.0), "{mode:?}: B's");
        assert_eq!(
            read(&bytes, mode, TrackOwner::Of(PROJECT)),
            written([0; 32]),
            "{mode:?}: the project's own, by its owner"
        );
        assert_eq!(read(&bytes, mode, TrackOwner::Piece), written([0; 32]), "{mode:?}: the pieces' own");
    }
}
