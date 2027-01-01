//! A piece file cut at every byte reads its longest good prefix: every chunk that lies wholly before the cut, for
//! events and series chains.

use eventfull_store::{ChainReader, CloseAs, ReadMode, RunOptions, StoreError, default_codec};
use eventfull_time::Tick;
use ww_tape::Element;

use crate::common::{self, Written};
use crate::series::{V_START, id, voltage, wave_i32};

fn options() -> eventfull_store::RunOptions {
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 16;
    // chunks sealed as soon as they are full, so a short write still makes several
    o.window = 0;
    o.index = ww_tape::IndexPolicy {
        bytes: exact_units::Bytes::new(1024),
        interval: None,
        ..ww_tape::IndexPolicy::NONE
    };
    // the bundles are most of a small file's bytes and change nothing about where it can be cut
    o.embed_bundles = false;
    o
}

/// The items read from `bytes`, per written track; a track the cut left no trace of reads empty. `found` counts
/// the pieces found from a checkpoint.
fn read(bytes: &[u8], written: &[Written], found: &mut usize) -> Vec<Vec<eventfull_store::EventItem>> {
    let r = common::from_bytes(vec![bytes.to_vec()], ReadMode::Prefix).expect("a cut file opens");
    *found += (0..r.pieces().len())
        .filter(|i| matches!(r.piece_info(*i).map(|p| p.found), Some(ww_tape::reader::Found::Checkpoint { .. })))
        .count();
    written
        .iter()
        .map(|w| match r.items(eventfull_store::describe::track_def_id(&w.def), None) {
            Ok(read) => {
                assert_eq!(read.stopped, None, "a cut is no damage, at {}", bytes.len());
                read.items
            }
            Err(StoreError::Refused(eventfull_store::Refused::UnknownTrackId { .. })) => Vec::new(),
            Err(e) => panic!("cut at {}: {e}", bytes.len()),
        })
        .collect()
}

/// Per track, the items of the chunks wholly within the first `len` bytes of the piece starting at `base`.
fn expected(
    full: &ChainReader<eventfull_store::PieceBytes>,
    written: &[Written],
    base: u64,
    len: u64,
) -> Vec<Vec<eventfull_store::EventItem>> {
    written
        .iter()
        .map(|w| {
            let id = eventfull_store::describe::track_def_id(&w.def);
            let whole = full
                .chunks(id)
                .expect("the chain reads")
                .iter()
                .take_while(|c| c.offset + u64::from(c.len) <= base + len)
                .map(|c| c.count)
                .sum::<u64>();
            w.items.iter().filter(|it| it.ordinal < whole).cloned().collect()
        })
        .collect()
}

#[test]
fn a_piece_cut_at_every_byte_reads_its_longest_good_prefix() {
    let root = tempfile::tempdir().expect("scratch");
    let (_done, written) = common::write(root.path(), 60, 31, options());
    assert_eq!(common::project_pieces(root.path()).len(), 1);
    let bytes = std::fs::read(common::project_path(root.path())).expect("read");
    let full = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let mut found = 0;
    assert_eq!(read(&bytes, &written, &mut found), written.iter().map(|w| w.items.clone()).collect::<Vec<_>>());
    for len in 0..bytes.len() {
        let got = read(&bytes[..len], &written, &mut found);
        assert_eq!(got, expected(&full, &written, 0, len as u64), "cut at byte {len} of {}", bytes.len());
    }
    assert!(found > bytes.len() / 2, "most cuts recover from a checkpoint, not a scan from the start: {found}");
}

#[test]
fn the_last_piece_of_a_chain_cut_at_every_byte() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options();
    o.cut.chunks = exact_units::Count::new(6);
    let (_done, written) = common::write(root.path(), 40, 32, o);
    assert!(
        common::project_pieces(root.path()).len() >= 2,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let pieces = common::project_pieces(root.path());
    let chain: Vec<u8> = pieces.concat();
    let last_len = pieces.last().expect("a piece").len();
    let base = chain.len() - last_len;
    let full = common::from_bytes(vec![chain.clone()], ReadMode::Prefix).expect("open");
    for len in 0..last_len {
        let cut = &chain[..base + len];
        assert_eq!(
            read(cut, &written, &mut 0),
            expected(&full, &written, base as u64, len as u64),
            "cut at byte {len} of the last piece"
        );
    }
}

crate::common::on_both_layouts! {
fn a_series_piece_cut_at_every_byte_reads_its_longest_good_prefix() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 256;
    o.embed_bundles = false;
    o.index = ww_tape::IndexPolicy {
        bytes: exact_units::Bytes::new(8192),
        interval: None,
        ..ww_tape::IndexPolicy::NONE
    };
    let mut w = common::start(root.path(), 3, o);
    let def = voltage();
    w.add_series_track(&def, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let values = wave_i32(600, 4);
    w.push_samples(10, &values).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let pieces = &done.streams[&id(&def)];
    assert_eq!(pieces.len(), 1);
    let bytes = std::fs::read(pieces[0].path.as_ref().expect("a file")).expect("read");
    let full = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let chunks = full.chunks(id(&def)).unwrap().to_vec();
    assert!(chunks.len() > 5, "{} chunks", chunks.len());
    for len in 0..bytes.len() {
        let whole = chunks
            .iter()
            .take_while(|c| c.offset + u64::from(c.len) <= len as u64)
            .map(|c| c.count)
            .sum::<u64>() as usize;
        let r = common::from_bytes(vec![bytes[..len].to_vec()], ReadMode::Prefix).expect("a cut file opens");
        let got = match r.samples::<i32>(id(&def), None) {
            Ok(read) => {
                assert_eq!(read.stopped, None, "a cut is no damage, at {len}");
                read.runs.into_iter().flat_map(|run| run.values).collect::<Vec<_>>()
            }
            Err(eventfull_store::StoreError::Refused(eventfull_store::Refused::UnknownTrackId { .. })) => Vec::new(),
            Err(e) => panic!("cut at {len}: {e}"),
        };
        assert_eq!(got, values[..whole], "cut at byte {len} of {}", bytes.len());
    }
}
}

crate::common::on_both_layouts! {
fn the_last_piece_of_a_series_chain_cut_at_every_byte() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 256;
    o.embed_bundles = false;
    o.index = ww_tape::IndexPolicy {
        bytes: exact_units::Bytes::new(8192),
        interval: None,
        ..ww_tape::IndexPolicy::NONE
    };
    o.cut.chunks = exact_units::Count::new(4);
    let mut w = common::start(root.path(), 5, o);
    let def = voltage();
    w.add_series_track(&def, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let values = wave_i32(600, 6);
    w.push_samples(10, &values).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let files = &done.streams[&id(&def)];
    assert!(files.len() >= 2, "{} pieces", files.len());
    let mut pieces: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("read")).collect();
    let last = pieces.pop().expect("a last piece");
    let source = pieces.len();
    let full = common::from_bytes([pieces.clone(), vec![last.clone()]].concat(), ReadMode::Prefix).expect("open");
    let chunks = full.chunks(id(&def)).unwrap().to_vec();
    for len in 0..last.len() {
        // every chunk of the earlier pieces, and those of the last piece wholly before the cut
        let whole = chunks
            .iter()
            .take_while(|c| full.pieces()[c.piece].source < source || c.offset + u64::from(c.len) <= len as u64)
            .map(|c| c.count)
            .sum::<u64>() as usize;
        let r = common::from_bytes([pieces.clone(), vec![last[..len].to_vec()]].concat(), ReadMode::Prefix).expect("a cut chain opens");
        let read = r.samples::<i32>(id(&def), None).expect("samples");
        assert_eq!(read.stopped, None, "a cut is no damage, at {len}");
        let got: Vec<i32> = read.runs.into_iter().flat_map(|run| run.values).collect();
        assert_eq!(got, values[..whole], "cut at byte {len} of the last piece, {} bytes", last.len());
    }
}
}
