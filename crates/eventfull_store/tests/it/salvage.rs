//! Damaged bytes: the prefix read stops at them and says where, the salvaging read goes on and marks what may be
//! wrong.

use eventfull_store::{ChainReader, Damage, ReadMode};

use crate::common;

fn written() -> (tempfile::TempDir, Vec<u8>, Vec<common::Written>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::ResultOptions::deterministic();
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

/// The pieces of a result whose second piece's describe blocks are damaged where `pick` says, the clean read, and
/// the damage each flipped byte made.
fn damaged_describe(pick: impl Fn(&[ww_tape::IndexEntry]) -> Vec<ww_tape::IndexEntry>) -> DamagedDescribe {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::ResultOptions::deterministic();
    o.chunk_items = 200;
    o.cut.chunks = 5;
    let (done, written) = common::write(root.path(), 2000, 43, o);
    assert!(done.events.len() >= 3, "{} pieces", done.events.len());
    let mut pieces: Vec<Vec<u8>> = done.events.iter().map(|f| std::fs::read(&f.path).expect("read")).collect();
    let clean = ChainReader::from_bytes(pieces.clone(), ReadMode::Prefix).expect("open");
    let piece = pieces.get(1).expect("a second piece").clone();
    let t = ww_tape::TapeReader::open(piece.as_slice()).expect("a piece");
    let describe: Vec<_> = t
        .entries(0)
        .expect("entries")
        .into_iter()
        .filter(|e| e.kind == ww_tape::BlockKind::Describe)
        .collect();
    let mut damage = Vec::new();
    for e in pick(&describe) {
        let offset = t.pieces()[0].start + e.offset;
        pieces[1][offset as usize + e.len as usize / 2] ^= 0x04;
        damage.push(Damage { source: 1, offset, len: u64::from(e.len) });
    }
    DamagedDescribe {
        _root: root,
        pieces,
        clean,
        written,
        damage,
        piece_count: done.events.len(),
    }
}

struct DamagedDescribe {
    _root: tempfile::TempDir,
    pieces: Vec<Vec<u8>>,
    clean: ChainReader<eventfull_store::PieceBytes>,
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
fn a_bad_describe_block_and_its_copy_stop_only_their_piece() {
    // the head's first block and every copy of it: no whole set is left in the piece
    let d = damaged_describe(|describe| {
        let first_len = describe.first().expect("a describe block").len;
        describe.iter().filter(|e| e.len == first_len).copied().collect()
    });
    let r = ChainReader::from_bytes(d.pieces, ReadMode::Prefix).expect("a bad describe block doesn't fail the open");
    assert_eq!(r.damage().first(), d.damage.first(), "the read stops at the head's bad block");
    assert_eq!(r.damage().len(), 1);
    assert_eq!(r.pieces().len(), d.piece_count, "every piece is in the chain");
    let clean = &d.clean;
    let mut lost_chunks = 0;
    for w in &d.written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        // the second piece's chunks are lost, the others read
        let lost: Vec<_> = clean.chunks(id).iter().filter(|c| clean.pieces()[c.piece].source == 1).collect();
        lost_chunks += lost.len();
        let lost_item = |o: u64| lost.iter().any(|c| o >= c.first_item && o < c.first_item + c.count);
        let want: Vec<_> = w.items.iter().filter(|it| !lost_item(it.ordinal)).cloned().collect();
        let read = r.items(id, None).expect("items");
        assert_eq!((read.items, read.stopped), (want, None), "track {}", w.def.label);
    }
    assert!(lost_chunks > 0, "the damaged piece held chunks");
}
