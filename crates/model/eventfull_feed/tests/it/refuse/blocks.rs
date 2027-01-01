//! Blocks that lie, and parts out of their place.

use crate::TakeOne as _;
use eventfull_feed::{EventItems, Fault, News, Place, Wrong};
use eventfull_feed_api::{Bad, BlockPartOwned, FrameOwned, Gap, GapCause, Late, Limits, Mark, Part};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::chunk::{ChunkWriter, chunk_len};
use ww_tape::{
    BlockError, BlockId, BlockKind, BlockWriter, ClockNum, ClockTime, Codec, ColumnKind, ColumnSpec, DescribeOwned, Ends, EventsDef,
    ItemNum, Magnitude, RelationDefOwned, RelationIndex, RelationValues, SeriesError, SeriesGrid, SessionTag, TileCoords, TrackKindOwned,
};

use super::{CLOCK_DEF, EVENTS_DEF, IQ_DEF, Lie, block_of, defined, end, events, form, halves, receiver, refused, samples};
use crate::made::{EVENTS, IQ, grid_of, made, track};

/// What a new receiver says of `block`.
fn refused_block(block: BlockPartOwned) -> Fault {
    refused(&mut receiver(Limits::DEFAULT), FrameOwned::Block(block))
}

/// What a new receiver says of a block of 40 events with `change` made to it and its checksums good.
fn lie(change: impl FnOnce(&mut Lie)) -> Fault {
    let mut lie = Lie::of(&events(0, 40));
    change(&mut lie);
    refused_block(lie.block())
}

/// The same for a block of 10 samples.
fn lie_of_samples(change: impl FnOnce(&mut Lie)) -> Fault {
    let mut lie = Lie::of(&samples(0, 10, grid_of(0)));
    change(&mut lie);
    refused_block(lie.block())
}

/// The definition of the events track with `kind` and with one relation for each of `monotone`, which says whether its
/// values never decrease.
fn events_def(kind: EventsDef, monotone: &[bool]) -> DescribeOwned {
    let mut definition = made().definitions.remove(EVENTS_DEF);
    let DescribeOwned::Track(def) = &mut definition else {
        panic!("the events track")
    };
    def.kind = TrackKindOwned::Events(kind);
    let relation = |(i, monotone): (usize, &bool)| RelationDefOwned {
        name: format!("relation {i}"),
        target: None,
        values: RelationValues::Stored,
        monotone: *monotone,
        index: RelationIndex::None,
    };
    def.relations = monotone.iter().enumerate().map(relation).collect();
    definition
}

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: true };

/// What a receiver whose events track is `definition` says of `block`.
fn refused_by(definition: DescribeOwned, block: BlockPartOwned) -> Fault {
    let clock = made().definitions.remove(CLOCK_DEF);
    refused(&mut defined(Limits::DEFAULT, &[clock, definition]), FrameOwned::Block(block))
}

/// Instants that all start at `tick`.
fn instants(tick: i64, count: usize) -> EventItems {
    EventItems {
        starts: vec![tick; count],
        ends: vec![tick; count],
        flags: vec![0; count],
        lengths: vec![0; count],
        ..EventItems::default()
    }
}

#[test]
fn a_block_with_any_byte_changed_gives_no_item() {
    let good = events(0, 40);
    let mut r = receiver(Limits::DEFAULT);
    let news = r.take_one(FrameOwned::Block(good.clone())).expect("the block unchanged");
    assert!(matches!(news, Some(News::Events(b)) if b.items.len() == 40), "all its items");
    for i in 0..good.bytes.len() {
        let mut bad = good.clone();
        bad.bytes[i] ^= 0x41;
        let fault = refused_block(bad);
        assert_eq!(fault.track, Some(track(EVENTS)), "byte {i}: {fault}");
    }
}

#[test]
fn a_block_written_again_unchanged_is_taken() {
    for good in [events(0, 40), samples(0, 10, grid_of(0))] {
        let again = Lie::of(&good).block();
        let news = receiver(Limits::DEFAULT).take_one(FrameOwned::Block(again)).expect("nothing in it changed");
        assert_eq!(
            news,
            receiver(Limits::DEFAULT).take_one(FrameOwned::Block(good)).expect("the block"),
            "the same items"
        );
    }
}

#[test]
fn bytes_after_a_block_are_refused() {
    let mut block = events(0, 40);
    block.bytes.push(0);
    block.len = Fixed::new(block.len.get() + 1);
    let fault = refused_block(block);
    assert!(matches!(fault.why, Wrong::Mismatch("its length")), "{fault}");
}

#[test]
fn a_block_that_is_no_chunk_is_refused() {
    let clock = ClockNum::new(1);
    let mut bytes = vec![0; 256];
    let id = BlockId::new(SessionTag::writable(1), 0);
    let mut writer = BlockWriter::new(&mut bytes, BlockKind::Records, id, &[clock]).expect("room for a block");
    writer.push(track(EVENTS), ClockTime::new(clock, 1), &[b"an item"]).expect("room for a record");
    let len = writer.finish();
    bytes.truncate(len);
    let fault = refused_block(super::part(EVENTS, 0, bytes));
    assert!(matches!(fault.why, Wrong::Mismatch("a chunk of items")), "{fault}");
}

/// CRC-32C, bit by bit.
fn crc32c(bytes: impl IntoIterator<Item = u8>) -> [u8; 4] {
    let crc = bytes.into_iter().fold(!0_u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(b), |crc, _| if crc & 1 == 1 { (crc >> 1) ^ 0x82f6_3b78 } else { crc >> 1 })
    });
    (!crc).to_le_bytes()
}

/// `block` with its first item numbered `first` and its checksums good, which no writer makes past the last number.
fn renumbered(mut block: BlockPartOwned, first: u64) -> BlockPartOwned {
    let bytes = &mut block.bytes;
    // ww_tape's chunk head: its CRC at 28, where the payload starts at 32, the first item at 48; the block's CRC is last
    let payload = u32::from_le_bytes(bytes[32..36].try_into().expect("four bytes"));
    let payload = usize::try_from(payload).expect("small");
    bytes[48..56].copy_from_slice(&first.to_le_bytes());
    let head = crc32c(bytes[..28].iter().chain(&bytes[32..payload]).copied());
    bytes[28..32].copy_from_slice(&head);
    let end = bytes.len() - 4;
    let whole = crc32c(bytes[..end].iter().copied());
    bytes[end..].copy_from_slice(&whole);
    block.first_item = ItemNum::new(first);
    block
}

#[test]
fn a_block_past_the_last_number_is_refused() {
    let after = |first| {
        let mut r = receiver(Limits::DEFAULT);
        r.take_one(gap(0, first)).expect("all the items before");
        r.take_one(FrameOwned::Block(renumbered(events(0, 40), first)))
    };
    let most = u64::MAX - 40;
    let news = after(most).expect("up to the last number");
    assert!(matches!(news, Some(News::Events(b)) if b.items.len() == 40), "all its items");
    let fault = after(most + 1).expect_err("one more");
    assert!(matches!(fault.why, Wrong::Block(BlockError::Chunk(_))), "{fault}");
    assert_eq!((fault.track, fault.item), (Some(track(EVENTS)), Some(ItemNum::new(most + 1))), "both are named");
}

#[test]
fn a_block_without_checksums_of_its_items_is_refused() {
    let Lie { head, columns } = Lie::of(&events(0, 40));
    let specs: Vec<ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
    let mut bytes = vec![0; chunk_len(&head, &specs, 0)];
    let id = BlockId::new(SessionTag::writable(1), 0);
    let mut writer = ChunkWriter::new(&mut bytes, id, &head, &specs, 0).expect("a good head");
    for (i, (_, column)) in columns.iter().enumerate() {
        writer.column_mut(i).expect("a column of the writer").copy_from_slice(column);
    }
    let len = writer.finish_unchecked();
    bytes.truncate(len);
    let fault = refused_block(super::part(EVENTS, 0, bytes));
    assert!(matches!(fault.why, Wrong::Mismatch("its checksum")), "{fault}");
}

#[test]
fn a_block_of_another_track_than_its_frame_is_refused() {
    let mut block = events(0, 40);
    block.track = track(IQ);
    let fault = refused_block(block);
    assert!(matches!(fault.why, Wrong::Mismatch("the track of its frame")), "{fault}");
    assert_eq!(fault.track, Some(track(IQ)), "the track of the frame");
}

#[test]
fn a_block_of_another_first_item_than_its_frame_is_refused() {
    let mut block = events(3, 10);
    block.first_item = ItemNum::ZERO;
    let fault = refused_block(block);
    assert!(matches!(fault.why, Wrong::Mismatch("the first item of its frame")), "{fault}");
}

#[test]
fn a_block_with_the_id_of_another_track_is_refused() {
    let fault = lie(|l| l.head.track_id = form(&made().definitions[IQ_DEF]).id);
    assert!(matches!(fault.why, Wrong::Definition(_)), "{fault}");
}

#[test]
fn a_block_of_the_other_kind_is_refused() {
    let iq = form(&made().definitions[IQ_DEF]);
    let fault = lie(|l| (l.head.track_id, l.head.track_number) = (iq.id, iq.number));
    assert!(matches!(fault.why, Wrong::Mismatch("the kind of its track")), "{fault}");
    let events = form(&made().definitions[EVENTS_DEF]);
    let fault = lie_of_samples(|l| (l.head.track_id, l.head.track_number) = (events.id, events.number));
    assert!(matches!(fault.why, Wrong::Mismatch("the kind of its track")), "{fault}");
}

#[test]
fn a_tile_of_a_grid_is_refused() {
    let fault = lie_of_samples(|l| l.head.tile = TileCoords::new(&[1]).expect("one axis"));
    assert!(matches!(fault.why, Wrong::Grid(SeriesError::TileOutside { .. })), "{fault}");
}

#[test]
fn a_block_that_lies_about_its_times_is_refused() {
    let first = lie(|l| l.head.first_tick += 1);
    let last = lie(|l| l.head.last_tick += 1);
    for fault in [first, last] {
        // the column of the starts may not read at all within other bounds
        assert!(matches!(fault.why, Wrong::Mismatch(_) | Wrong::Content(_)), "{fault}");
        assert_eq!((fault.track, fault.item), (Some(track(EVENTS)), Some(ItemNum::ZERO)), "the block is named");
    }
}

#[test]
fn a_block_that_lies_about_its_latest_end_is_refused() {
    let fault = lie(|l| l.head.latest_end += 1);
    assert!(matches!(fault.why, Wrong::Mismatch("the latest end of its items")), "{fault}");
}

#[test]
fn a_block_that_lies_about_its_count_is_refused() {
    for count in [39, 41] {
        let fault = lie(|l| l.head.count = count);
        assert!(matches!(fault.why, Wrong::Mismatch(_) | Wrong::Content(_) | Wrong::Order), "{count}: {fault}");
        let fault = lie_of_samples(|l| l.head.count = count);
        assert!(matches!(fault.why, Wrong::Grid(SeriesError::ChunkTicks { .. })), "{count}: {fault}");
    }
}

#[test]
fn a_block_without_payloads_is_refused() {
    let fault = lie(|l| l.columns.retain(|(c, _)| !matches!(c.kind, ColumnKind::Payloads | ColumnKind::PayloadLengths)));
    assert!(matches!(fault.why, Wrong::Mismatch(_) | Wrong::Content(_)), "{fault}");
}

#[test]
fn ends_and_flags_that_the_track_does_not_have_are_refused() {
    let no_ends = events_def(EventsDef { ends: Ends::Instants, flags: true }, &[]);
    let fault = refused_by(no_ends, events(0, 40));
    assert!(matches!(fault.why, Wrong::Mismatch("a track whose items have no end")), "{fault}");
    let no_flags = events_def(EventsDef { ends: Ends::Spans, flags: false }, &[]);
    let fault = refused_by(no_flags, events(0, 40));
    assert!(matches!(fault.why, Wrong::Mismatch("a track whose items have no flags")), "{fault}");
}

#[test]
fn the_relations_of_a_block_are_those_of_its_track() {
    let with = |relations: Vec<Vec<u64>>| EventItems { relations, ..instants(5, 3) };
    let plain = events_def(SPANS, &[false]);
    let falling = block_of(&plain, 0, &with(vec![vec![7, 9, 8]]));
    let fault = refused_by(events_def(SPANS, &[false]), events(0, 40));
    assert!(matches!(fault.why, Wrong::Content(_)), "one is missing: {fault}");
    let fault = refused_by(events_def(SPANS, &[]), falling.clone());
    assert!(matches!(fault.why, Wrong::Content(_)), "one too many: {fault}");
    let fault = refused_by(events_def(SPANS, &[true]), falling.clone());
    assert!(matches!(fault.why, Wrong::Content(_)), "it decreases: {fault}");
    let clock = made().definitions.remove(CLOCK_DEF);
    let news = defined(Limits::DEFAULT, &[clock, plain])
        .take_one(FrameOwned::Block(falling))
        .expect("as the track says");
    assert!(matches!(news, Some(News::Events(b)) if b.items.relations == [[7, 9, 8]]), "its values");
}

#[test]
fn items_that_start_before_the_last_one_are_refused() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    let fault = refused(&mut r, FrameOwned::Block(events(40, 10)));
    assert!(matches!(fault.why, Wrong::Order), "{fault}");
    assert_eq!(fault.item, Some(ItemNum::new(40)), "the first item of the block");
}

#[test]
fn an_item_may_start_with_the_one_before() {
    let mut r = receiver(Limits::DEFAULT);
    let definition = &made().definitions[EVENTS_DEF];
    r.take_one(FrameOwned::Block(block_of(definition, 0, &instants(390, 3)))).expect("a good block");
    let news = r.take_one(FrameOwned::Block(block_of(definition, 3, &instants(390, 2)))).expect("the same time");
    assert!(matches!(news, Some(News::Events(b)) if b.items.len() == 2), "both items");
}

#[test]
fn a_block_that_unpacks_to_more_than_the_limit_is_refused() {
    let limits = Limits { unpacked: Fixed::new(1000), ..Limits::DEFAULT };
    for block in [events(0, 40), samples(0, 251, grid_of(0))] {
        let fault = refused(&mut receiver(limits), FrameOwned::Block(block));
        let too_large = matches!(fault.why, Wrong::Frame(Bad::TooLarge { part: Part::Block, at_most: 1000, .. }));
        assert!(too_large, "{fault}");
    }
    let news = receiver(limits).take_one(FrameOwned::Block(samples(0, 250, grid_of(0)))).expect("just within it");
    assert!(news.is_some(), "250 samples of 4 bytes");
}

#[test]
fn a_payload_that_says_it_unpacks_to_more_than_the_limit_is_refused() {
    let mut lie = Lie::of(&events(0, 40));
    let (spec, bytes) = lie.columns.iter_mut().find(|(c, _)| c.kind == ColumnKind::Payloads).expect("payloads");
    // the length it unpacks to, then a block long enough for LZ4 to unpack to it
    *bytes = 200_000_u32.to_le_bytes().to_vec();
    bytes.resize(1004, 0);
    (spec.codec, spec.len) = (Codec::LZ4, bytes.len());
    let limits = Limits { unpacked: Fixed::new(100_000), ..Limits::DEFAULT };
    let fault = refused(&mut receiver(limits), FrameOwned::Block(lie.block()));
    let too_large = matches!(fault.why, Wrong::Frame(Bad::TooLarge { part: Part::Block, at_most: 100_000, .. }));
    assert!(too_large, "{fault}");
}

#[test]
fn flags_that_no_writer_writes_are_refused() {
    let block = |runs: &[[u32; 3]]| {
        let column: Vec<u8> = runs.iter().flatten().flat_map(|n| n.to_le_bytes()).collect();
        Lie::of(&samples(0, 10, grid_of(0))).flagged(&column)
    };
    let news = receiver(Limits::DEFAULT).take_one(FrameOwned::Block(block(&[[2, 3, 1], [9, 1, 4]])));
    let Ok(Some(News::Samples(batch))) = news else {
        panic!("good flags: {news:?}")
    };
    assert_eq!(batch.flags.runs().collect::<Vec<_>>(), [(2..5, 1), (9..10, 4)], "good flags");
    for (what, runs) in [
        ("past the last sample", &[[8, 3, 1]][..]),
        ("past the last number", &[[u32::MAX, u32::MAX, 1]]),
        ("one over the other", &[[2, 3, 1], [4, 2, 2]]),
        ("backwards", &[[5, 1, 1], [2, 1, 1]]),
        ("of no samples", &[[2, 0, 1]]),
    ] {
        let fault = refused_block(block(runs));
        assert!(matches!(fault.why, Wrong::Content(_)), "{what}: {fault}");
    }
    let fault = refused_block(Lie::of(&samples(0, 10, grid_of(0))).flagged(&[1; 11]));
    assert!(matches!(fault.why, Wrong::Content(_)), "half a run: {fault}");
}

#[test]
fn samples_off_their_grid_are_refused() {
    let fault = lie_of_samples(|l| {
        l.head.last_tick += 1;
        l.head.latest_end += 1;
    });
    assert!(matches!(fault.why, Wrong::Grid(SeriesError::ChunkTicks { .. })), "{fault}");
}

#[test]
fn a_new_grid_starts_after_a_gap_in_time() {
    // the last of the first ten samples is at tick 72, and the next would be at 80
    let second = |tick| {
        let mut r = receiver(Limits::DEFAULT);
        r.take_one(FrameOwned::Block(samples(0, 10, grid_of(0)))).expect("a good block");
        r.take_one(FrameOwned::Block(samples(10, 10, SeriesGrid::start(10, tick, Magnitude::ONE))))
    };
    for tick in [72, 75, 80] {
        let fault = second(tick).expect_err("no gap in time");
        let too_close = matches!(fault.why, Wrong::Grid(SeriesError::GridTooClose { first_item }) if first_item.get() == 10);
        assert!(too_close, "tick {tick}: {fault}");
    }
    let news = second(81).expect("a new stretch");
    assert!(matches!(news, Some(News::Samples(b)) if b.first_tick == 81), "at its own time");
    let fault = second(71).expect_err("before the last sample");
    assert!(matches!(fault.why, Wrong::Order), "{fault}");
}

#[test]
fn items_before_a_mark_are_refused() {
    let mark = |until| FrameOwned::Mark(Mark { track: track(EVENTS), until: Tick(until) });
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(mark(1)).expect("a mark before any item");
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::Order), "{fault}");
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(mark(0)).expect("a mark before any item");
    assert!(r.take_one(FrameOwned::Block(events(0, 10))).expect("an item at the mark").is_some(), "the items");
}

#[test]
fn a_mark_that_goes_back_is_refused() {
    let mark = |until| Mark { track: track(EVENTS), until: Tick(until) };
    let mut r = receiver(Limits::DEFAULT);
    assert_eq!(r.take_one(FrameOwned::Mark(mark(9))).expect("a mark"), Some(News::Mark(mark(9))), "it is news");
    assert_eq!(r.take_one(FrameOwned::Mark(mark(9))).expect("the same mark"), None, "nothing new");
    let fault = refused(&mut r, FrameOwned::Mark(mark(8)));
    assert!(matches!(fault.why, Wrong::Order), "{fault}");
}

#[test]
fn items_out_of_place_are_named() {
    let fault = refused_block(events(3, 10));
    let named = (fault.track, fault.item);
    assert_eq!(named, (Some(track(EVENTS)), Some(ItemNum::ZERO)), "the track and the item expected");
    let place = matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: 0, got: 3 });
    assert!(place, "{fault}");
}

#[test]
fn parts_of_different_tracks_may_mix() {
    let mut r = receiver(Limits::DEFAULT);
    let [a, b] = halves(&events(0, 40));
    let [c, d] = halves(&samples(0, 10, grid_of(0)));
    assert_eq!(r.take_one(FrameOwned::Block(a)).expect("a part"), None, "not whole yet");
    assert_eq!(r.take_one(FrameOwned::Block(c)).expect("a part"), None, "not whole yet");
    assert!(matches!(r.take_one(FrameOwned::Block(b)), Ok(Some(News::Events(_)))), "the events are whole");
    assert!(matches!(r.take_one(FrameOwned::Block(d)), Ok(Some(News::Samples(_)))), "the samples are whole");
}

#[test]
fn a_part_out_of_place_is_refused() {
    let [a, b] = halves(&events(0, 40));
    let half = u64::from(b.at.get());
    let fault = refused_block(b);
    assert!(
        matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 0, got } if got == half),
        "{fault}"
    );
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(a.clone())).expect("the first part");
    let fault = refused(&mut r, FrameOwned::Block(a));
    let again = matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected, got: 0 } if expected == half);
    assert!(again, "the first part twice: {fault}");
}

#[test]
fn a_part_that_says_another_length_is_refused() {
    let [a, mut b] = halves(&events(0, 40));
    b.len = Fixed::new(b.len.get() + 1);
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(a)).expect("the first part");
    let fault = refused(&mut r, FrameOwned::Block(b));
    assert!(matches!(fault.why, Wrong::Mismatch("the length its first part said")), "{fault}");
}

#[test]
fn unfinished_blocks_are_bounded_by_what_came() {
    let limits = Limits { unfinished: Fixed::new(100), ..Limits::DEFAULT };
    let mut part = events(0, 40);
    part.bytes.truncate(90);
    let mut r = receiver(limits);
    assert_eq!(r.take_one(FrameOwned::Block(part)).expect("within the limit"), None, "not whole yet");
    // the bytes of all tracks count together
    let mut other = samples(0, 100, grid_of(0));
    other.bytes.truncate(11);
    let fault = refused(&mut r, FrameOwned::Block(other));
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Block, at_most: 100 }), "{fault}");
}

#[test]
fn whole_blocks_leave_room_for_the_next() {
    let block = events(0, 40);
    let limits = Limits { unfinished: block.len, ..Limits::DEFAULT };
    let mut r = receiver(limits);
    let definition = &made().definitions[EVENTS_DEF];
    for whole in [
        block,
        block_of(definition, 40, &instants(390, 3)),
        block_of(definition, 43, &instants(390, 3)),
    ] {
        let [a, b] = halves(&whole);
        r.take_one(FrameOwned::Block(a)).expect("a part within the limit");
        assert!(r.take_one(FrameOwned::Block(b)).expect("the rest").is_some(), "the block is whole");
    }
}

fn gap(first: u64, items: u64) -> FrameOwned {
    gap_of(EVENTS, first, items)
}

fn gap_of(number: u32, first: u64, items: u64) -> FrameOwned {
    FrameOwned::Gap(Gap {
        track: track(number),
        first_item: ItemNum::new(first),
        items,
        cause: GapCause::Removed,
    })
}

#[test]
fn a_gap_moves_the_next_item() {
    let mut r = receiver(Limits::DEFAULT);
    assert!(matches!(r.take_one(gap(0, 5)), Ok(Some(News::Gap(g))) if g.items == 5), "the gap is news");
    r.take_one(FrameOwned::Block(events(5, 10))).expect("the item after the gap");
    let fault = refused(&mut r, gap(14, 5));
    let place = matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: 15, got: 14 });
    assert!(place, "{fault}");
}

#[test]
fn samples_go_on_after_a_gap_on_the_grid_from_before_it() {
    let after = |grid| {
        let mut r = receiver(Limits::DEFAULT);
        r.take_one(FrameOwned::Block(samples(0, 10, grid_of(0)))).expect("a good block");
        r.take_one(gap_of(IQ, 10, 5)).expect("five samples are gone");
        r.take_one(FrameOwned::Block(samples(15, 10, grid)))
    };
    let news = after(grid_of(0)).expect("the grid from before");
    assert!(
        matches!(&news, Some(News::Samples(b)) if (b.first_tick, b.grid) == (120, grid_of(0))),
        "sample 15 is 15 periods of 8 ticks in: {news:?}"
    );
    // the gap in the numbers is none in time: the last sample before it is at tick 72
    let fault = after(SeriesGrid::start(15, 80, Magnitude::ONE)).expect_err("another grid without a gap in time");
    assert!(matches!(fault.why, Wrong::Grid(SeriesError::GridTooClose { .. })), "{fault}");
}

#[test]
fn a_gap_past_the_last_number_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(gap(0, u64::MAX)).expect("up to the last number");
    let fault = refused(&mut r, gap(u64::MAX, 1));
    assert!(matches!(fault.why, Wrong::Frame(Bad::ItemsOverflow(t)) if t == track(EVENTS)), "{fault}");
    assert_eq!((fault.track, fault.item), (Some(track(EVENTS)), Some(ItemNum::new(u64::MAX))), "both are named");
}

#[test]
fn nothing_of_a_track_comes_inside_its_block() {
    for frame in [gap(0, 5), end(EVENTS, 0)] {
        let mut r = receiver(Limits::DEFAULT);
        let [a, _] = halves(&events(0, 40));
        r.take_one(FrameOwned::Block(a)).expect("the first part");
        let fault = refused(&mut r, frame);
        assert!(matches!(fault.why, Wrong::Mismatch("the block that had begun")), "{fault}");
    }
}

#[test]
fn an_end_that_miscounts_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    let fault = refused(&mut r, end(EVENTS, 41));
    let place = matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: 40, got: 41 });
    assert!(place, "{fault}");
}

#[test]
fn nothing_of_a_track_comes_after_its_end() {
    let mark = FrameOwned::Mark(Mark { track: track(EVENTS), until: Tick(1) });
    let late = FrameOwned::Late(Late { track: track(EVENTS), items: 1 });
    for frame in [FrameOwned::Block(events(0, 40)), gap(0, 1), mark, late, end(EVENTS, 0)] {
        let mut r = receiver(Limits::DEFAULT);
        assert!(matches!(r.take_one(end(EVENTS, 0)), Ok(Some(News::End(_)))), "the end is news");
        let fault = refused(&mut r, frame);
        assert!(matches!(fault.why, Wrong::Ended), "{fault}");
    }
}
