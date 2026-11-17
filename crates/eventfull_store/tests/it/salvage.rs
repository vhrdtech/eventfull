//! Damaged bytes: the prefix read stops at them and says where, the salvaging read goes on and marks what may be
//! wrong.

use eventfull_store::{ChainReader, Damage, ReadMode};

use crate::common;

fn written() -> (tempfile::TempDir, Vec<u8>, Vec<common::Written>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 256;
    let (done, written) = common::write(root.path(), 2000, 41, o);
    let bytes = std::fs::read(&done.events[0].path).expect("read");
    (root, bytes, written)
}

#[test]
fn a_flipped_bit_in_a_payload_costs_only_its_chunk() {
    let (_root, mut bytes, written) = written();
    let full = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[2];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id)[3];
    let at = (hit.offset + u64::from(hit.len) - 40) as usize;
    bytes[at] ^= 0x10;

    // a prefix read gives the items before the bad chunk and says where it stopped
    let prefix = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let read = prefix.items(id, None).expect("items");
    assert_eq!(read.items, w.items[..hit.first_item as usize]);
    assert_eq!(read.stopped, Some(Damage { source: 0, offset: hit.offset, len: u64::from(hit.len) }));
    for w in &written[..2] {
        let read = prefix.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items");
        assert_eq!((read.items, read.stopped), (w.items.clone(), None), "another track reads whole");
    }

    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    assert!(!r.damage().is_empty());
    let items = r.items(id, None).expect("items").items;
    assert_eq!(items.len(), w.items.len(), "every item still there");
    let suspect: Vec<_> = items.iter().filter(|it| it.suspect).collect();
    assert!(!suspect.is_empty());
    assert!(suspect.iter().all(|it| it.ordinal >= hit.first_item && it.ordinal < hit.first_item + hit.count));
    for (got, want) in items.iter().zip(&w.items).filter(|(g, _)| !g.suspect) {
        assert_eq!(got, want);
    }
    // the other tracks are untouched
    for w in &written[..2] {
        let id = eventfull_store::describe::track_def_id(&w.def);
        assert_eq!(r.items(id, None).expect("items").items, w.items);
    }
}

#[test]
fn a_chunk_with_a_bad_head_is_skipped_and_the_rest_reads() {
    let (_root, mut bytes, written) = written();
    let full = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[0];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id)[2];
    bytes[hit.offset as usize + 60] ^= 0x01;
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let items = r.items(id, None).expect("items").items;
    let want: Vec<_> = w
        .items
        .iter()
        .filter(|it| it.ordinal < hit.first_item || it.ordinal >= hit.first_item + hit.count)
        .cloned()
        .collect();
    assert_eq!(items, want);
    for w in &written[1..] {
        assert_eq!(r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items").items, w.items);
    }
}

/// The pieces of a run whose second piece's blocks of puts are damaged where `pick` says, and
/// the damage each flipped byte made.
fn damaged_describe(pick: impl Fn(&[ww_tape::IndexEntry]) -> Vec<ww_tape::IndexEntry>) -> DamagedDescribe {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 200;
    o.cut.chunks = 5;
    let (done, written) = common::write(root.path(), 2000, 43, o);
    assert!(done.events.len() >= 3, "{} pieces", done.events.len());
    let mut pieces: Vec<Vec<u8>> = done.events.iter().map(|f| std::fs::read(&f.path).expect("read")).collect();
    let piece = pieces.get(1).expect("a second piece").clone();
    let t = ww_tape::TapeReader::open(piece.as_slice()).expect("a piece");
    // a block of puts has an index entry per record: each block once
    let mut describe: Vec<_> = t.entries(0).expect("entries").into_iter().filter(|e| e.repeat).collect();
    describe.dedup_by_key(|e| e.offset);
    let mut damage = Vec::new();
    for e in pick(&describe) {
        let offset = t.pieces()[0].start + e.offset;
        pieces[1][offset as usize + e.len as usize / 2] ^= 0x04;
        damage.push(Damage { source: 1, offset, len: u64::from(e.len) });
    }
    DamagedDescribe {
        _root: root,
        pieces,
        written,
        damage,
        piece_count: done.events.len(),
    }
}

struct DamagedDescribe {
    _root: tempfile::TempDir,
    pieces: Vec<Vec<u8>>,
    written: Vec<common::Written>,
    damage: Vec<Damage>,
    piece_count: usize,
}

#[test]
fn a_bad_head_describe_block_is_read_from_its_copy() {
    let d = damaged_describe(|describe| describe.first().copied().into_iter().collect());
    let r = ChainReader::from_bytes(d.pieces, ReadMode::Prefix).expect("a bad describe block doesn't fail the open");
    assert_eq!(r.damage(), d.damage.as_slice(), "the damage is reported");
    assert_eq!(r.pieces().len(), d.piece_count);
    for w in &d.written {
        let read = r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items");
        assert_eq!((read.items, read.stopped), (w.items.clone(), None), "track {}: nothing lost", w.def.label);
    }
}

#[test]
fn bad_blocks_of_puts_lose_nothing_the_chain_defines_elsewhere() {
    // every block of puts of the piece: its definitions, the run's items and their copies
    let d = damaged_describe(<[_]>::to_vec);
    let r = ChainReader::from_bytes(d.pieces, ReadMode::Prefix).expect("a bad block of puts doesn't fail the open");
    assert_eq!(r.damage(), d.damage.as_slice(), "each bad block of puts is passed over and reported");
    assert_eq!(r.pieces().len(), d.piece_count, "every piece is in the chain");
    // the chain's other pieces define the tracks: the damaged piece's chunks still read
    for w in &d.written {
        let read = r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items");
        assert_eq!((read.items, read.stopped), (w.items.clone(), None), "track {}", w.def.label);
    }
}
