//! What a cutter makes of items: blocks within the limits that hold what was cut.

use std::ops::Range;

use eventfull_feed::{CutError, CutLimits, Cutter, EventItems, News, Receiver, SupplyBlock, TrackForm};
use eventfull_feed_api::{BlockPartOwned, DefinePartOwned, FrameOwned, Input, Limits, RunId};
use exact_units::Fixed;
use ww_tape::{DescribeOwned, ItemNum};

use crate::made::{EVENTS, IQ, STRETCH, grid_of, made, record, track};

/// The definition of track `number` of what is made, with the number `as_number`.
fn definition(number: u32, as_number: u32) -> DescribeOwned {
    let at = usize::try_from(number).expect("small");
    let mut definition = made().definitions[at].clone();
    let DescribeOwned::Track(def) = &mut definition else {
        panic!("the tracks come after the clock, by number")
    };
    def.number = track(as_number);
    definition
}

fn form(definition: &DescribeOwned) -> TrackForm {
    TrackForm::read(&record(definition)).expect("a track that a feed carries")
}

fn cutter(block_max: usize) -> Cutter {
    Cutter::new(CutLimits { block_max, unpacked_max: 1 << 20 })
}

/// What the other side reads from `blocks` of the track that `definition` defines.
fn read_back(definition: &DescribeOwned, blocks: &[SupplyBlock]) -> Vec<News> {
    let DescribeOwned::Track(def) = definition else { panic!("a track") };
    let first = blocks.first().expect("some blocks").first_item;
    let run = RunId { record: [7; 16], nonce: 1 };
    let mut receiver = Receiver::new(Limits::DEFAULT);
    receiver.begin_inputs(&[Input { track: def.number, run, first_item: first }]);
    let whole = |bytes: &[u8]| (Fixed::new(0), Fixed::new(u32::try_from(bytes.len()).expect("small")), bytes.to_vec());
    for definition in [&made().definitions[0], definition] {
        let (at, len, bytes) = whole(&record(definition));
        receiver.take(FrameOwned::Define(DefinePartOwned { at, len, bytes })).expect("a definition");
    }
    let mut next = first;
    let mut out = vec![];
    for block in blocks {
        assert_eq!((block.track, block.first_item), (def.number, next), "blocks follow on");
        next = block.next_item;
        let (at, len, bytes) = whole(&block.bytes);
        let part = BlockPartOwned { track: block.track, first_item: block.first_item, at, len, bytes };
        out.push(receiver.take(FrameOwned::Block(part)).expect("a block that is taken").expect("its items"));
    }
    out
}

/// The events read from `blocks`, put one after the other.
fn events_back(definition: &DescribeOwned, blocks: &[SupplyBlock]) -> EventItems {
    let mut all = EventItems::default();
    for news in read_back(definition, blocks) {
        let News::Events(batch) = news else { panic!("events") };
        all.starts.extend(batch.items.starts);
        all.ends.extend(batch.items.ends);
        all.flags.extend(batch.items.flags);
        all.lengths.extend(batch.items.lengths);
        all.payload.extend(batch.items.payload);
    }
    all
}

/// The samples read from `blocks`, put one after the other.
fn samples_back(definition: &DescribeOwned, blocks: &[SupplyBlock]) -> Vec<i16> {
    let news = read_back(definition, blocks);
    let values = news.iter().flat_map(|news| match news {
        News::Samples(batch) => batch.values.get::<i16>().expect("the element of the track"),
        _ => panic!("samples"),
    });
    values.copied().collect()
}

fn some_events(range: Range<usize>) -> EventItems {
    made().events.part(range).expect("items there are")
}

#[test]
fn blocks_keep_the_limit_and_hold_every_item() {
    let (events, iq) = (definition(EVENTS, EVENTS), definition(IQ, IQ));
    let items = some_events(0..1000);
    // the samples of the first stretch, two channels
    let samples = &made().samples[..usize::try_from(STRETCH * 2).expect("small")];
    let mut counts = vec![];
    for block_max in [1500, 4096, 60_000] {
        let blocks = cutter(block_max).events(&form(&events), ItemNum::ZERO, &items).expect("events that cut");
        assert!(blocks.iter().all(|b| b.bytes.len() <= block_max), "events within {block_max}");
        assert_eq!(events_back(&events, &blocks), items, "every event in blocks of {block_max}");
        counts.push(blocks.len());
        let blocks = cutter(block_max)
            .samples(&form(&iq), (ItemNum::ZERO, grid_of(0)), samples)
            .expect("samples that cut");
        assert!(blocks.iter().all(|b| b.bytes.len() <= block_max), "samples within {block_max}");
        assert_eq!(samples_back(&iq, &blocks), samples, "every sample in blocks of {block_max}");
    }
    assert!(counts[0] > counts[1] && counts[1] > counts[2], "a smaller limit takes more blocks: {counts:?}");
}

/// A block in several frames is unfinished until its last one, so the smaller limit holds.
#[test]
fn a_block_is_at_most_what_may_be_unfinished() {
    let d = Limits::DEFAULT;
    let cases = [
        ("the block's own limit", d, 16 << 20),
        ("less may be unfinished", Limits { unfinished: Fixed::new(512 << 10), ..d }, 512 << 10),
        ("one frame is never unfinished", Limits { unfinished: Fixed::new(4 << 10), ..d }, 64 << 10),
        (
            "no frame is larger than the default",
            Limits {
                unfinished: Fixed::new(4 << 10),
                frame: Fixed::new(u32::MAX),
                ..d
            },
            64 << 10,
        ),
        ("a small block", Limits { block: Fixed::new(4 << 10), ..d }, 4 << 10),
    ];
    for (what, limits, block_max) in cases {
        assert_eq!(CutLimits::of(&limits).block_max, block_max, "{what}");
    }
}

#[test]
fn an_item_too_large_for_a_block_is_named() {
    let mut items = some_events(0..8);
    // bytes that no codec makes shorter by much (splitmix64)
    let noise = (0..2000_u64).flat_map(|i| {
        let z = i.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)).to_le_bytes()
    });
    items.payload.extend(noise);
    items.lengths[7] += 16_000;
    let events = form(&definition(EVENTS, EVENTS));
    let refused = cutter(4096).events(&events, ItemNum::new(100), &items);
    let named = matches!(&refused, Err(CutError::TooLarge { track: t, item }) if *t == track(EVENTS) && item.get() == 107);
    assert!(named, "the last of eight from 100: {refused:?}");
}

#[test]
fn a_sealed_chunk_goes_as_it_is_but_for_its_number() {
    let (stored, sent) = (definition(EVENTS, EVENTS), definition(EVENTS, 9));
    let items = some_events(20..60);
    let first = ItemNum::new(20);
    let chunk = cutter(60_000).events(&form(&stored), first, &items).expect("events that cut").remove(0);
    let mut cutter = cutter(60_000);
    let same = cutter.chunk(&form(&stored), first, &chunk.bytes).expect("a chunk that goes");
    assert_eq!(same, std::slice::from_ref(&chunk), "with its own number nothing changes");
    let other = cutter.chunk(&form(&sent), first, &chunk.bytes).expect("a chunk that goes");
    assert_eq!(other.len(), 1, "one block");
    assert_eq!(other[0].bytes.len(), chunk.bytes.len(), "as long as the chunk");
    assert_eq!(events_back(&sent, &other), items, "the same items in the other track");
}

#[test]
fn a_chunk_that_cannot_go_whole_is_cut_again() {
    let events = definition(EVENTS, EVENTS);
    let items = some_events(0..300);
    let chunk = cutter(60_000).events(&form(&events), ItemNum::ZERO, &items).expect("events that cut").remove(0);
    assert_eq!(chunk.next_item.get(), 300, "one chunk of all");
    let within = cutter(60_000).chunk(&form(&events), ItemNum::new(120), &chunk.bytes).expect("a start within");
    assert_eq!(within[0].first_item.get(), 120, "from the item asked for");
    assert_eq!(events_back(&events, &within), some_events(120..300), "the items from there on");
    let smaller = cutter(1500).chunk(&form(&events), ItemNum::ZERO, &chunk.bytes).expect("a smaller limit");
    assert!(
        smaller.len() > 1 && smaller.iter().all(|b| b.bytes.len() <= 1500),
        "several blocks within the limit"
    );
    assert_eq!(events_back(&events, &smaller), items, "all of its items");

    let iq = definition(IQ, IQ);
    let samples = &made().samples[..1000];
    let grid = grid_of(0);
    let chunk = cutter(60_000)
        .samples(&form(&iq), (ItemNum::ZERO, grid), samples)
        .expect("samples that cut")
        .remove(0);
    let within = cutter(1500).chunk(&form(&iq), ItemNum::new(33), &chunk.bytes).expect("a start within");
    assert_eq!(samples_back(&iq, &within), samples[66..], "the samples from there on");

    let past = cutter(60_000).chunk(&form(&iq), chunk.next_item, &chunk.bytes);
    assert!(matches!(past, Err(CutError::Chunk(_))), "an item it does not hold: {past:?}");
}
