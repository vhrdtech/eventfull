//! Damaged bytes: the prefix read stops at them, the salvaging read goes on and marks what may be wrong.

use eventfull_store::{ChainReader, ReadMode};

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
    let full = ChainReader::open(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[2];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id)[3];
    let at = (hit.offset + u64::from(hit.len) - 40) as usize;
    bytes[at] ^= 0x10;

    let prefix = ChainReader::open(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    assert!(prefix.items(id, None).is_err(), "a bad chunk is an error in a prefix read");

    let r = ChainReader::open(vec![bytes], ReadMode::Salvage).expect("open");
    assert!(!r.damage().is_empty());
    let items = r.items(id, None).expect("items");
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
        assert_eq!(r.items(id, None).expect("items"), w.items);
    }
}

#[test]
fn a_chunk_with_a_bad_head_is_skipped_and_the_rest_reads() {
    let (_root, mut bytes, written) = written();
    let full = ChainReader::open(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[0];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id)[2];
    bytes[hit.offset as usize + 60] ^= 0x01;
    let r = ChainReader::open(vec![bytes], ReadMode::Salvage).expect("open");
    let items = r.items(id, None).expect("items");
    let want: Vec<_> = w
        .items
        .iter()
        .filter(|it| it.ordinal < hit.first_item || it.ordinal >= hit.first_item + hit.count)
        .cloned()
        .collect();
    assert_eq!(items, want);
    for w in &written[1..] {
        assert_eq!(r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items"), w.items);
    }
}
