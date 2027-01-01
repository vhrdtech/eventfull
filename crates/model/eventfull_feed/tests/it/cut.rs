//! What a cutter makes of items: blocks within the limits that hold what was cut.

use crate::TakeOne as _;
use std::ops::Range;

use eventfull_feed::{CutError, CutLimits, CutPart, Cutter, EventItems, Look, News, Receiver, SampleFlags, SupplyBlock, TrackForm};
use eventfull_feed_api::{BlockPartOwned, DefinePartOwned, FrameOwned, Input, Limits, RunId};
use exact_units::Fixed;
use shrink_wrap::prelude::*;
use ww_tape::chunk::{chunk_len, write_chunk};
use ww_tape::flag_runs::FLAG_RUNS_MAX;
use ww_tape::{Block, BlockId, ColumnSpec, DescribeOwned, Ends, EventsDef, ItemNum, SessionTag, TrackKindOwned};

use crate::made::{EVENTS, IQ, STRETCH, blocks_of, grid_of, made, record, track};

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

/// Bytes of a block sent in one frame.
const FRAME_BYTES: usize = 60_000;

/// What the other side reads from `blocks` of the track that `definition` defines.
fn read_back(definition: &DescribeOwned, blocks: &[SupplyBlock]) -> Vec<News> {
    let DescribeOwned::Track(def) = definition else { panic!("a track") };
    let first = blocks.first().expect("some blocks").first_item;
    let run = RunId { record: [7; 16], nonce: 1 };
    let mut receiver = Receiver::new(Limits::DEFAULT);
    receiver.begin_inputs(&[Input { track: def.number, run, first_item: first, by_module: false }]);
    let whole = |bytes: &[u8]| (Fixed::new(0), Fixed::new(u32::try_from(bytes.len()).expect("small")), bytes.to_vec());
    for definition in [&made().definitions[0], definition] {
        let (at, len, bytes) = whole(&record(definition));
        receiver.take_one(FrameOwned::Define(DefinePartOwned { at, len, bytes })).expect("a definition");
    }
    let mut next = first;
    let mut out = vec![];
    for block in blocks {
        assert_eq!((block.track, block.first_item), (def.number, next), "blocks follow on");
        next = block.next_item;
        // in as many frames as it needs
        let len = Fixed::new(u32::try_from(block.bytes.len()).expect("small"));
        let mut news = None;
        for (i, part) in block.bytes.chunks(FRAME_BYTES).enumerate() {
            assert!(news.is_none(), "a whole block gives its items at its last frame");
            let at = Fixed::new(u32::try_from(i * FRAME_BYTES).expect("small"));
            let part = BlockPartOwned {
                track: block.track,
                first_item: block.first_item,
                at,
                len,
                bytes: part.to_vec(),
            };
            news = receiver.take_one(FrameOwned::Block(part)).expect("a frame that is taken");
        }
        out.push(news.expect("its items"));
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

/// The flags of the samples read from `blocks`, counted from the first of them.
fn flags_back(definition: &DescribeOwned, blocks: &[SupplyBlock]) -> SampleFlags {
    let (mut all, mut at) = (SampleFlags::default(), 0);
    for news in read_back(definition, blocks) {
        let News::Samples(batch) = news else { panic!("samples") };
        batch.flags.runs().for_each(|(run, flags)| all.push(at + run.start..at + run.end, flags));
        at += batch.values.len() / 2;
    }
    all
}

/// Items `from..to`.
fn numbers(from: u64, to: u64) -> Range<ItemNum> {
    ItemNum::new(from)..ItemNum::new(to)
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
        let cut = cutter(block_max).events(&form(&events), ItemNum::ZERO, &items);
        let blocks = blocks_of(cut.expect("events that cut"));
        assert!(blocks.iter().all(|b| b.bytes.len() <= block_max), "events within {block_max}");
        assert_eq!(events_back(&events, &blocks), items, "every event in blocks of {block_max}");
        counts.push(blocks.len());
        let cut = cutter(block_max).samples(&form(&iq), (ItemNum::ZERO, grid_of(0)), samples);
        let blocks = blocks_of(cut.expect("samples that cut"));
        assert!(blocks.iter().all(|b| b.bytes.len() <= block_max), "samples within {block_max}");
        assert_eq!(samples_back(&iq, &blocks), samples, "every sample in blocks of {block_max}");
    }
    assert!(counts[0] > counts[1] && counts[1] > counts[2], "a smaller limit takes more blocks: {counts:?}");
}

#[test]
fn blocks_hold_the_flags_of_their_samples() {
    let iq = definition(IQ, IQ);
    let samples = &made().samples[..1000];
    let mut flags = SampleFlags::default();
    // over the ends of small blocks, and two that touch
    for (run, word) in [(0..3, 1), (90..260, 5), (260..261, 1 << 31), (499..500, 2)] {
        flags.push(run, word);
    }
    for block_max in [1500, 4096, 60_000] {
        let cut = cutter(block_max).flagged(&form(&iq), (ItemNum::ZERO, grid_of(0)), samples, &flags);
        let blocks = blocks_of(cut.expect("samples that cut"));
        assert!(blocks.iter().all(|b| b.bytes.len() <= block_max), "within {block_max}");
        assert_eq!(samples_back(&iq, &blocks), samples, "every sample in blocks of {block_max}");
        assert_eq!(flags_back(&iq, &blocks), flags, "every flag in blocks of {block_max}");
    }

    let cut = cutter(60_000).flagged(&form(&iq), (ItemNum::ZERO, grid_of(0)), samples, &flags);
    let chunk = blocks_of(cut.expect("samples that cut")).remove(0);
    let within = cutter(1500).chunk(&form(&iq), numbers(100, 500), &chunk.bytes, Look::Head);
    let within = blocks_of(within.expect("a start within"));
    assert_eq!(samples_back(&iq, &within), samples[200..], "the samples from there on");
    let mut rest = SampleFlags::default();
    for (run, word) in [(0..160, 5), (160..161, 1 << 31), (399..400, 2)] {
        rest.push(run, word);
    }
    assert_eq!(flags_back(&iq, &within), rest, "with their flags");
}

/// A chunk holds a bounded number of runs, so flags that change at every sample take more blocks.
#[test]
fn flags_that_change_often_take_more_blocks() {
    let iq = definition(IQ, IQ);
    let count = FLAG_RUNS_MAX + 10;
    let samples = vec![7_i16; count * 2];
    let mut flags = SampleFlags::default();
    (0..count).zip([1, 2].into_iter().cycle()).for_each(|(i, word)| flags.push(i..i + 1, word));
    let cut = cutter(1 << 20).flagged(&form(&iq), (ItemNum::ZERO, grid_of(0)), &samples, &flags);
    let blocks = blocks_of(cut.expect("samples that cut"));
    let ends: Vec<u64> = blocks.iter().map(|b| b.next_item.get()).collect();
    let wide = |n: usize| u64::try_from(n).expect("small");
    assert_eq!(ends, [wide(FLAG_RUNS_MAX), wide(count)], "a block of as many runs as go in one");
    assert_eq!(flags_back(&iq, &blocks), flags, "every flag");
}

#[test]
fn flags_of_more_samples_than_there_are_are_refused() {
    let iq = definition(IQ, IQ);
    let mut flags = SampleFlags::default();
    flags.push(3..6, 1);
    let cut = cutter(4096).flagged(&form(&iq), (ItemNum::ZERO, grid_of(0)), &[0_i16; 10], &flags);
    assert!(matches!(cut, Err(CutError::Uneven(of)) if of == track(IQ)), "{cut:?}");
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

/// `items` with 16000 bytes more in the payload of item `at`, which no codec makes shorter by much (splitmix64).
fn with_noise(mut items: EventItems, at: usize) -> EventItems {
    let noise: Vec<u8> = (0..2000_u64)
        .flat_map(|i| {
            let z = i.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)).to_le_bytes()
        })
        .collect();
    let end: u32 = items.lengths[..=at].iter().sum();
    let end = usize::try_from(end).expect("small");
    items.payload.splice(end..end, noise);
    items.lengths[at] += 16_000;
    items
}

#[test]
fn items_too_large_for_a_block_are_named_and_the_others_go() {
    let events = definition(EVENTS, EVENTS);
    let items = [7, 12, 13].into_iter().fold(some_events(0..20), with_noise);
    let cut = cutter(4096).events(&form(&events), ItemNum::new(100), &items).expect("items that cut");
    let (mut next, mut large) = (ItemNum::new(100), vec![]);
    for part in cut {
        match part {
            CutPart::Block(block) => {
                assert_eq!(block.first_item, next, "the parts follow on");
                next = block.next_item;
                let at = |n: ItemNum| usize::try_from(n.get() - 100).expect("small");
                let expected = items.part(at(block.first_item)..at(next)).expect("items there are");
                assert_eq!(events_back(&events, &[block]), expected, "each with its values");
            }
            CutPart::TooLarge { track: of, items } => {
                assert_eq!((of, items.start), (track(EVENTS), next), "the parts follow on");
                next = items.end;
                large.push(items);
            }
        }
    }
    assert_eq!(next, ItemNum::new(120), "to the last item");
    assert_eq!(large, [numbers(107, 108), numbers(112, 114)], "neighbours are named together");
}

#[test]
fn samples_too_wide_for_a_block_are_named() {
    let mut wide = definition(IQ, IQ);
    let DescribeOwned::Track(def) = &mut wide else { panic!("a track") };
    let TrackKindOwned::Series(grid) = &mut def.kind else {
        panic!("a series")
    };
    grid.channels = UNib32(3000);
    let cut = cutter(4096).samples(&form(&wide), (ItemNum::new(5), grid_of(0)), &[0_i16; 6000]);
    let expected = CutPart::TooLarge { track: track(IQ), items: numbers(5, 7) };
    assert_eq!(cut.expect("samples that are named"), [expected], "both samples");

    // 3000 bytes go in a block with its head, 12 bytes of flags beside them do not
    let mut wide = definition(IQ, IQ);
    let DescribeOwned::Track(def) = &mut wide else { panic!("a track") };
    let TrackKindOwned::Series(grid) = &mut def.kind else {
        panic!("a series")
    };
    grid.channels = UNib32(1500);
    let mut flags = SampleFlags::default();
    flags.push(1..3, 1);
    let cut = cutter(4030).flagged(&form(&wide), (ItemNum::new(5), grid_of(0)), &[0_i16; 6000], &flags);
    let cut = cut.expect("samples that cut");
    let [CutPart::Block(first), CutPart::TooLarge { items, .. }, CutPart::Block(last)] = cut.as_slice() else {
        panic!("a block on each side of what is named: {cut:?}");
    };
    let (before, after) = (first.next_item, last.first_item);
    assert_eq!(
        (before, items.clone(), after),
        (ItemNum::new(6), numbers(6, 8), ItemNum::new(8)),
        "both flagged samples"
    );
}

/// Left out, they would be lost without a word: the other side gets instants, and none marked.
#[test]
fn values_that_the_track_does_not_keep_are_refused() {
    let events = |kind| {
        let mut definition = definition(EVENTS, EVENTS);
        let DescribeOwned::Track(def) = &mut definition else {
            panic!("a track")
        };
        def.kind = TrackKindOwned::Events(kind);
        form(&definition)
    };
    let (instants, plain) = (
        events(EventsDef { ends: Ends::Instants, flags: true }),
        events(EventsDef { ends: Ends::Spans, flags: false }),
    );
    let mut items = some_events(0..20);
    items.ends = items.starts.clone();
    items.flags = vec![0; 20];
    for form in [&instants, &plain] {
        cutter(4096).events(form, ItemNum::new(100), &items).expect("nothing is lost");
    }
    items.ends[3] += 1;
    items.flags[5] = 1;
    for (form, number, column) in [(&instants, 103, "an end"), (&plain, 105, "flags")] {
        let refused = cutter(4096).events(form, ItemNum::new(100), &items);
        let named = matches!(&refused, Err(CutError::Column { track: of, item, column: c })
            if (*of, item.get(), *c) == (track(EVENTS), number, column));
        assert!(named, "{column}: {refused:?}");
    }
}

/// `items` of the track that `definition` says in one chunk, the first numbered `first`.
fn sealed(definition: &DescribeOwned, first: ItemNum, items: &EventItems) -> SupplyBlock {
    let cut = cutter(60_000).events(&form(definition), first, items).expect("events that cut");
    let mut blocks = blocks_of(cut);
    assert_eq!(blocks.len(), 1, "one chunk of all");
    blocks.remove(0)
}

#[test]
fn a_sealed_chunk_goes_as_it_is_but_for_its_number() {
    let (stored, sent) = (definition(EVENTS, EVENTS), definition(EVENTS, 9));
    let items = some_events(20..60);
    let chunk = sealed(&stored, ItemNum::new(20), &items);
    let mut cutter = cutter(60_000);
    for look in [Look::Head, Look::Items] {
        let same = cutter.chunk(&form(&stored), numbers(20, 60), &chunk.bytes, look).expect("a chunk that goes");
        assert_eq!(same, [CutPart::Block(chunk.clone())], "with its own number nothing changes");
        let other = cutter.chunk(&form(&sent), numbers(20, 60), &chunk.bytes, look).expect("a chunk that goes");
        let other = blocks_of(other);
        assert_eq!(other.len(), 1, "one block");
        assert_eq!(other[0].bytes.len(), chunk.bytes.len(), "as long as the chunk");
        assert_eq!(events_back(&sent, &other), items, "the same items in the other track");
    }
}

#[test]
fn a_chunk_that_cannot_go_whole_is_cut_again() {
    let events = definition(EVENTS, EVENTS);
    let items = some_events(0..300);
    let chunk = sealed(&events, ItemNum::ZERO, &items);
    let within = cutter(60_000).chunk(&form(&events), numbers(120, 300), &chunk.bytes, Look::Head);
    let within = blocks_of(within.expect("a start within"));
    assert_eq!(within[0].first_item.get(), 120, "from the item asked for");
    assert_eq!(events_back(&events, &within), some_events(120..300), "the items from there on");
    let smaller = cutter(1500).chunk(&form(&events), numbers(0, 300), &chunk.bytes, Look::Head);
    let smaller = blocks_of(smaller.expect("a smaller limit"));
    assert!(
        smaller.len() > 1 && smaller.iter().all(|b| b.bytes.len() <= 1500),
        "several blocks within the limit"
    );
    assert_eq!(events_back(&events, &smaller), items, "all of its items");

    let iq = definition(IQ, IQ);
    let samples = &made().samples[..1000];
    let cut = cutter(60_000).samples(&form(&iq), (ItemNum::ZERO, grid_of(0)), samples);
    let chunk = blocks_of(cut.expect("samples that cut")).remove(0);
    let within = cutter(1500).chunk(&form(&iq), numbers(33, 500), &chunk.bytes, Look::Head);
    let within = blocks_of(within.expect("a start within"));
    assert_eq!(samples_back(&iq, &within), samples[66..], "the samples from there on");
}

#[test]
fn a_chunk_that_does_not_hold_the_items_asked_for_is_refused() {
    let events = definition(EVENTS, EVENTS);
    let chunk = sealed(&events, ItemNum::new(20), &some_events(20..60));
    let other_end = [numbers(20, 59), numbers(20, 61), numbers(30, 61)];
    for items in other_end.into_iter().chain([numbers(19, 60), numbers(60, 60)]) {
        let refused = cutter(60_000).chunk(&form(&events), items.clone(), &chunk.bytes, Look::Head);
        assert!(matches!(refused, Err(CutError::Chunk(_))), "{items:?}: {refused:?}");
    }
}

/// A faulty writer can seal a chunk whose checksums are good and whose items are not.
#[test]
fn a_look_at_the_items_finds_a_chunk_that_does_not_decode() {
    let events = definition(EVENTS, EVENTS);
    let good = sealed(&events, ItemNum::ZERO, &some_events(0..40));
    let block = Block::read(&good.bytes).expect("a good block");
    let chunk = block.chunk().expect("a chunk");
    let mut head = chunk.head();
    // not the end of any of its items
    head.latest_end += 1;
    let columns = chunk.columns().map(|c| {
        let spec = ColumnSpec { kind: c.kind, codec: c.codec, param: c.param, len: c.bytes.len() };
        (spec, c.bytes)
    });
    let columns: Vec<(ColumnSpec, &[u8])> = columns.collect();
    let specs: Vec<ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
    let mut bad = vec![0; chunk_len(&head, &specs, 0)];
    let id = BlockId::new(SessionTag::writable(1), 0);
    let len = write_chunk(&mut bad, id, &head, &columns, 0).expect("a head that a writer takes");
    bad.truncate(len);

    let look = |look| cutter(60_000).chunk(&form(&events), numbers(0, 40), &bad, look);
    assert_eq!(blocks_of(look(Look::Head).expect("its head is good")).len(), 1, "it goes as it is");
    let refused = look(Look::Items);
    assert!(matches!(refused, Err(CutError::Chunk(_))), "its items are not: {refused:?}");
}

/// With limits above the default it went whole, so a resume within it must work too.
#[test]
fn a_chunk_is_cut_up_to_what_the_other_side_takes_unpacked() {
    let events = definition(EVENTS, EVENTS);
    let count = 65_535;
    // 63 MiB in the first item and 24 bytes beside each payload are more than the default of 64 MiB
    let starts: Vec<i64> = (0..count).collect();
    let items = usize::try_from(count).expect("small");
    let mut lengths = vec![0; items];
    lengths[0] = 63 << 20;
    let large = EventItems {
        ends: starts.clone(),
        starts,
        flags: vec![0; items],
        payload: vec![0; 63 << 20],
        lengths,
        relations: vec![],
    };
    let mut roomy = Cutter::new(CutLimits { block_max: 16 << 20, unpacked_max: 128 << 20 });
    let chunk = blocks_of(roomy.events(&form(&events), ItemNum::ZERO, &large).expect("zeros pack well"));
    assert_eq!(chunk.len(), 1, "one chunk of all");
    let last = numbers(65_000, 65_535);
    let rest = roomy.chunk(&form(&events), last.clone(), &chunk[0].bytes, Look::Head);
    let rest = blocks_of(rest.expect("the other side takes as much"));
    assert_eq!(events_back(&events, &rest), large.part(65_000..items).expect("items there are"), "the rest of it");
    let refused = Cutter::new(CutLimits::of(&Limits::DEFAULT)).chunk(&form(&events), last, &chunk[0].bytes, Look::Head);
    let named = matches!(&refused, Err(CutError::ChunkTooLarge { track: of, .. }) if *of == track(EVENTS));
    assert!(named, "above the default: {refused:?}");
}
