//! Damaged bytes: the prefix read stops at them and says where, the salvaging read goes on and marks what may be
//! wrong.

use eventfull_store::{CloseAs, Damage, ReadMode};

use crate::common;

fn written() -> (tempfile::TempDir, Vec<u8>, Vec<common::Written>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 256;
    let (_done, written) = common::write(root.path(), 2000, 41, o);
    let bytes = std::fs::read(common::project_path(root.path())).expect("read");
    (root, bytes, written)
}

#[test]
fn a_flipped_bit_in_a_payload_costs_only_its_chunk() {
    let (_root, mut bytes, written) = written();
    let full = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[2];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id).unwrap()[3];
    let at = (hit.offset + u64::from(hit.len) - 40) as usize;
    bytes[at] ^= 0x10;

    // a prefix read gives the items before the bad chunk and says where it stopped
    let prefix = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let read = prefix.items(id, None).expect("items");
    assert_eq!(read.items, w.items[..hit.first_item as usize]);
    assert_eq!(
        read.stopped,
        Some(Damage::new(0, hit.offset, u64::from(hit.len)).with_ordinals(hit.first_item, hit.first_item + hit.count))
    );
    for w in &written[..2] {
        let read = prefix.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items");
        assert_eq!((read.items, read.stopped), (w.items.clone(), None), "another track reads whole");
    }

    let r = common::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let salvaged = Damage::new(0, hit.offset, u64::from(hit.len)).with_ordinals(hit.first_item, hit.first_item + hit.count);
    assert_eq!(r.damage(), [salvaged], "the salvaged chunk, its items named");
    let items = r.items(id, None).expect("items").items;
    assert_eq!(items.len(), w.items.len(), "every item still there");
    let suspect: Vec<_> = items.iter().filter(|it| it.suspect).collect();
    assert_ne!(suspect, [] as [&eventfull_store::EventItem; 0]);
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
    let full = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let w = &written[0];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = full.chunks(id).unwrap()[2];
    bytes[hit.offset as usize + 60] ^= 0x01;
    let r = common::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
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
    o.cut.chunks = exact_units::Count::new(5);
    let (_done, written) = common::write(root.path(), 2000, 43, o);
    assert!(
        common::project_pieces(root.path()).len() >= 3,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    let mut pieces: Vec<Vec<u8>> = common::project_pieces(root.path());
    let piece = pieces.get(1).expect("a second piece").clone();
    let t = ww_tape::TapeReader::open(piece.as_slice()).expect("a piece");
    // a block of puts has an index entry per record: each block once
    let mut describe: Vec<_> = t.entries(0).expect("entries").into_iter().filter(|e| e.repeat).collect();
    describe.dedup_by_key(|e| e.offset);
    let mut damage = Vec::new();
    for e in pick(&describe) {
        let offset = t.pieces()[0].start + e.offset;
        pieces[1][offset as usize + e.len as usize / 2] ^= 0x04;
        damage.push(Damage::new(1, offset, u64::from(e.len)));
    }
    let piece_count = common::project_pieces(root.path()).len();
    DamagedDescribe { _root: root, pieces, written, damage, piece_count }
}

struct DamagedDescribe {
    _root: tempfile::TempDir,
    pieces: Vec<Vec<u8>>,
    written: Vec<common::Written>,
    damage: Vec<Damage>,
    piece_count: usize,
}

/// The damaged block carries only definitions the first piece gave: an open reads it no more (TL-98), a verify finds
/// it.
#[test]
fn a_bad_head_describe_block_is_read_from_its_copy() {
    let d = damaged_describe(|describe| describe.first().copied().into_iter().collect());
    let r = common::from_bytes(d.pieces, ReadMode::Prefix).expect("a bad describe block doesn't fail the open");
    assert_eq!(d.damage.len(), 1, "one block damaged");
    assert_eq!(r.damage(), [], "a copy of definitions read before is not read again");
    assert_eq!(r.verify_pieces().expect("verify"), Some(1), "a verify finds the damage");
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
    let r = common::from_bytes(d.pieces, ReadMode::Prefix).expect("a bad block of puts doesn't fail the open");
    assert!(d.damage.len() > 1, "{} blocks damaged", d.damage.len());
    // each block carries copies of what the first piece gave (TL-98)
    assert_eq!(r.damage(), [], "no block read at open");
    assert_eq!(r.verify_pieces().expect("verify"), Some(1), "a verify finds the damage");
    assert_eq!(r.pieces().len(), d.piece_count, "every piece is in the chain");
    // the chain's other pieces define the tracks: the damaged piece's chunks still read
    for w in &d.written {
        let read = r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items");
        assert_eq!((read.items, read.stopped), (w.items.clone(), None), "track {}", w.def.label);
    }
}

/// A good chunk block of another run's chunk, its session set to this run's (bytes 24..28) and its CRCs made
/// again, written over a later chunk of another track: of the same session and seq as one of this run's chunks with
/// other items (a stale copy, or a rewrite in damage). A salvaging read can't tell which of the two is the chunk, so
/// it takes neither (ww_tape's `FileError::Conflict`): both are damage, the chunk it took first is let go, the rest
/// reads.
#[test]
fn a_salvage_takes_neither_of_two_chunks_of_one_seq() {
    let (_root, mut bytes, written) = written();
    let other = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 256;
    common::write(other.path(), 2000, 42, o);
    let theirs = std::fs::read(common::project_path(other.path())).expect("read");
    let w = &written[2];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let full = common::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let hit = full.chunks(id).unwrap()[3];
    let copy = common::from_bytes(vec![theirs.clone()], ReadMode::Prefix).expect("open").chunks(id).unwrap()[3];
    let ours = ww_tape::Block::read(&bytes[hit.offset as usize..]).expect("a block");
    let mut block = theirs[copy.offset as usize..(copy.offset + u64::from(copy.len)) as usize].to_vec();
    block[24..28].copy_from_slice(&ours.session.get().to_le_bytes());
    let payload = u32::from_le_bytes(block[32..36].try_into().expect("4 bytes")) as usize;
    let head = common::crc32c(&[&block[..28], &block[32..payload]].concat());
    block[28..32].copy_from_slice(&head.to_le_bytes());
    let n = block.len();
    let crc = common::crc32c(&block[..n - 4]);
    block[n - 4..].copy_from_slice(&crc.to_le_bytes());
    let b = ww_tape::Block::read(&block).expect("a block");
    assert_eq!((b.session, b.seq), (ours.session, ours.seq), "of our chunk's id");
    assert_ne!(b.bytes(), ours.bytes(), "with other items");
    // over a later chunk of the first track, long enough to hold it
    let victim_track = eventfull_store::describe::track_def_id(&written[0].def);
    let victim = *full
        .chunks(victim_track)
        .unwrap()
        .iter()
        .find(|c| c.offset > hit.offset && c.len >= copy.len)
        .expect("a later chunk as long");
    let at = victim.offset;
    bytes[at as usize..at as usize + n].copy_from_slice(&block);

    let r = common::from_bytes(vec![bytes], ReadMode::Salvage).expect("a conflict is no failed read");
    let items = |d: Damage| d.with_ordinals(hit.first_item, hit.first_item + hit.count);
    assert!(r.damage().contains(&items(Damage::new(0, hit.offset, u64::from(hit.len)))), "{:?}", r.damage());
    assert!(r.damage().contains(&items(Damage::new(0, at, u64::from(copy.len)))), "{:?}", r.damage());
    assert!(
        r.chunks(id).unwrap().iter().all(|c| c.offset != hit.offset && c.offset != at),
        "neither chunk is taken"
    );
    let outside = |c: eventfull_store::ChunkRef| {
        move |it: &&eventfull_store::EventItem| it.ordinal < c.first_item || it.ordinal >= c.first_item + c.count
    };
    let items = r.items(id, None).expect("items").items;
    assert_eq!(
        items.iter().collect::<Vec<_>>(),
        w.items.iter().filter(outside(hit)).collect::<Vec<_>>(),
        "the rest of the track reads"
    );
    let items = r.items(victim_track, None).expect("items").items;
    let want: Vec<_> = written[0].items.iter().filter(outside(victim)).collect();
    assert_eq!(items.iter().collect::<Vec<_>>(), want, "the overwritten chunk is lost, the rest reads");
    let w = &written[1];
    assert_eq!(
        r.items(eventfull_store::describe::track_def_id(&w.def), None).expect("items").items,
        w.items,
        "another track reads whole"
    );
}

/// The blocks of a clean piece, back to back: offset and kind.
fn blocks_of(piece: &[u8]) -> Vec<(u64, ww_tape::BlockKind)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < piece.len() {
        let Ok(b) = ww_tape::Block::read(&piece[at..]) else { break };
        out.push((at as u64, b.kind));
        at += b.bytes().len();
    }
    out
}

/// In a chain the tracks share, another track's chunk lost after a track's last chunk costs that track nothing: the
/// piece's index ties the bytes to their block. Without the index the bytes are no block's: the count says the
/// damage follows the track's end, never that it lost items.
#[test]
fn another_tracks_lost_chunk_is_never_a_tracks_lost_items() {
    let (_root, clean, written) = written();
    let full = common::from_bytes(vec![clean.clone()], ReadMode::Prefix).expect("open");
    let id = |w: &common::Written| eventfull_store::describe::track_def_id(&w.def);
    // the track whose last chunk comes first, and a chunk of another track after it
    let (w, last) = written
        .iter()
        .map(|w| (w, *full.chunks(id(w)).unwrap().last().expect("chunks")))
        .min_by_key(|(_, c)| c.offset)
        .expect("tracks");
    let other = written
        .iter()
        .filter(|o| id(o) != id(w))
        .flat_map(|o| full.chunks(id(o)).unwrap().iter().copied())
        .find(|c| c.offset > last.offset)
        .expect("a chunk of another track after it");
    let head = |bytes: &mut Vec<u8>, offset: u64| bytes[(offset + 12) as usize] ^= 0x5a;
    let count = |bytes: &[u8]| {
        let r = common::from_bytes(vec![bytes.to_vec()], ReadMode::Salvage).expect("open");
        let reads = r.event_reads(id(w)).expect("reads");
        let all = eventfull_time::TickSpan::new(eventfull_time::Tick(i64::MIN), eventfull_time::Tick(i64::MAX)).expect("a span");
        reads.count(all).expect("count")
    };
    let mut hurt = clean.clone();
    head(&mut hurt, other.offset);
    let c = count(&hurt);
    assert_eq!(
        (c.items, c.lost, &c.lost_at_ends, c.tail_damage.len()),
        (w.items.len() as u64, 0, &vec![], 0),
        "{c:?}"
    );
    for (o, _) in blocks_of(&clean).into_iter().filter(|(_, k)| *k == ww_tape::BlockKind::Index) {
        head(&mut hurt, o);
    }
    let c = count(&hurt);
    assert_eq!((c.items, c.lost, &c.lost_at_ends), (w.items.len() as u64, 0, &vec![]), "{c:?}");
    assert!(!c.tail_damage.is_empty(), "the bytes no block owns after its end are said");
}

/// Another track's chunk salvaged in a later piece than a track's last chunk and item tree, no index left to list
/// it: its head says whose its bytes are, so the track hears of no damage after its end.
#[test]
fn a_salvaged_chunk_of_another_track_is_never_damage_after_a_tracks_end() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 64;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(4);
    // track 1 ends in two whole chunks early, track 2 goes on over later pieces
    let mut w = common::W::create(root.path(), &common::run_record(5), o).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let kind = eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true };
    let (short, long) = (common::track(1, 1, "a", "a", kind), common::track(2, 1, "b", "b", kind));
    w.add_events_track(&short).expect("track");
    w.add_events_track(&long).expect("track");
    for i in 0..1000i64 {
        if i < 128 {
            w.push(1, eventfull_time::Tick(i * 10), eventfull_time::Tick(i * 10), 0, b"").expect("push");
        }
        w.push(2, eventfull_time::Tick(i * 10), eventfull_time::Tick(i * 10), 0, b"").expect("push");
    }
    let _done = w.close(CloseAs::Closed).expect("close");
    let clean: Vec<Vec<u8>> = common::project_pieces(root.path());
    let full = common::from_bytes(clean.clone(), ReadMode::Prefix).expect("open");
    let (a, b) = (eventfull_store::describe::track_def_id(&short), eventfull_store::describe::track_def_id(&long));
    let source = |c: &eventfull_store::ChunkRef| full.pieces()[c.piece].source;
    let last = *full.chunks(a).unwrap().last().expect("chunks");
    let other = full
        .chunks(b)
        .unwrap()
        .iter()
        .copied()
        .find(|c| source(c) > source(&last))
        .expect("a chunk of track 2 in a later piece");
    let mut hurt = clean.clone();
    let piece = &mut hurt[source(&other)];
    piece[(other.offset + u64::from(other.len) - 40) as usize] ^= 0x10;
    for (o, _) in blocks_of(&clean[source(&other)]).into_iter().filter(|(_, k)| *k == ww_tape::BlockKind::Index) {
        piece[(o + 12) as usize] ^= 0x5a;
    }
    let r = common::from_bytes(hurt, ReadMode::Salvage).expect("open");
    assert!(r.damage().iter().any(|d| d.offset == other.offset), "the chunk is salvaged: {:?}", r.damage());
    let reads = r.event_reads(a).expect("reads");
    let all = eventfull_time::TickSpan::new(eventfull_time::Tick(i64::MIN), eventfull_time::Tick(i64::MAX)).expect("a span");
    let c = reads.count(all).expect("count");
    assert_eq!((c.items, c.lost, c.lost_at_ends.len()), (128, 0, 0), "{c:?}");
    assert!(c.tail_damage.iter().all(|d| d.offset != other.offset), "{c:?}");
    assert_eq!(c.tail_damage_places, c.tail_damage.len() as u64);
}
