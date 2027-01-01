//! Every lie of a feed is refused by name, and takes no memory before it is (FEED-9).

use crate::TakeOne as _;
use std::path::Path;

use eventfull_feed::{Fault, News, Place, Receiver, Taken, Wrong};
use eventfull_feed_api::{
    Bad, BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits, Mark, Part, RunId,
};
use eventfull_module_trial::untrusted_feed::{
    Blocks, Chunk, EVENTS, FRAME_LIES, Frames, INSTANTS, IQ, ITEMS, SMALL, block_parts, blocks, clock, define, defined_otherwise,
    definitions, form, frames, honest, honest_events, record, said, says, track_def,
};
use eventfull_testalloc::{Counting, counts};
use eventfull_time::Tick;
use exact_units::{Count, Fixed};
use ww_tape::{
    ClockMapOwned, ClockNum, ClockOrigin, DescribeOwned, DimensionOwned, ItemNum, MapSegment, RelationDefOwned, RelationIndex,
    RelationTarget, RelationValues, TrackNum,
};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What a refusal may allocate that has nothing to do with the size of a lie: the error, its causes, small columns.
const REFUSAL_MAX: u64 = 64 << 10;

const RUN: RunId = RunId { record: [1; 16], nonce: 0 };

/// What `f` gives, and the bytes this thread allocated for it: never less than it held at a time.
fn spent<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let (_, before) = counts();
    let given = f();
    let (_, after) = counts();
    (given, after - before)
}

/// The receiving end of what a module sends out.
fn receiver(limits: Limits) -> Receiver {
    let mut receiver = Receiver::new(limits);
    assert_eq!(receiver.begin_output(RUN, &[]).len(), 0, "it holds nothing yet");
    receiver
}

/// A receiver that has the definitions of `tracks`.
fn defined(tracks: &[u32], limits: Limits) -> Receiver {
    let mut receiver = receiver(limits);
    for definition in definitions(tracks) {
        tell(&mut receiver, &definition).expect("an honest definition");
    }
    receiver
}

/// Sends `definition` whole.
fn tell(receiver: &mut Receiver, definition: &DescribeOwned) -> Result<Option<News>, Fault> {
    take_all(receiver, define(&record(definition)))
}

/// Sends `frames`: the news of the last one.
fn take_all(receiver: &mut Receiver, frames: Vec<FrameOwned>) -> Result<Option<News>, Fault> {
    let mut news = None;
    for frame in frames {
        news = receiver.take_one(frame)?;
    }
    Ok(news)
}

/// Why `receiver` refuses the last of `frames`. It takes every one before.
fn refused_last(receiver: &mut Receiver, name: &str, mut frames: Vec<FrameOwned>) -> String {
    let last = frames.pop().expect("a frame");
    for (place, frame) in frames.into_iter().enumerate() {
        if let Err(fault) = receiver.take_one(frame) {
            panic!("{name}: frame {place} is refused, before the lie: {}", said(&fault));
        }
    }
    match receiver.take_one(last) {
        Ok(news) => panic!("{name}: the lie is taken: {news:?}"),
        Err(fault) => said(&fault),
    }
}

/// Why `receiver` refuses `frame`.
fn refused(receiver: &mut Receiver, frame: FrameOwned) -> Fault {
    receiver.take_one(frame).expect_err("a lie")
}

fn part(track: u32, at: u32, len: u32, bytes: usize) -> FrameOwned {
    FrameOwned::Block(BlockPartOwned {
        track: TrackNum::new(track),
        first_item: ItemNum::ZERO,
        at: Fixed::new(at),
        len: Fixed::new(len),
        bytes: vec![0; bytes],
    })
}

fn mark(track: u32, until: i64) -> FrameOwned {
    FrameOwned::Mark(Mark { track: TrackNum::new(track), until: Tick(until) })
}

fn late(track: u32, items: u64) -> FrameOwned {
    FrameOwned::Late(Late { track: TrackNum::new(track), items })
}

fn gap(track: u32, first: u64, items: u64) -> FrameOwned {
    FrameOwned::Gap(Gap {
        track: TrackNum::new(track),
        first_item: ItemNum::new(first),
        items,
        cause: GapCause::Damaged,
    })
}

fn end(track: u32, items: u64) -> FrameOwned {
    FrameOwned::End(EndOwned {
        track: TrackNum::new(track),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

/// Sends `chunk` of `track`: why it is refused, and the bytes that took beside the frames.
fn refused_chunk(track: u32, chunk: &Chunk, limits: Limits) -> (Fault, u64) {
    let block = chunk.write().expect("ww_tape writes the lie");
    let mut receiver = defined(&[track], limits);
    let frames = block_parts(track, 0, &block, 4 << 10);
    let (taken, bytes) = spent(|| take_all(&mut receiver, frames));
    // the parts are put together, which doubles a buffer as it grows
    let together = 4 * u64::try_from(block.len()).expect("a block in memory");
    (taken.expect_err("a lie"), bytes.saturating_sub(together))
}

#[test]
fn packed_bytes_that_become_far_more_are_refused_unread() {
    let mut items = honest_events(0..1);
    items.payload = vec![0; 1 << 20];
    items.lengths = vec![1 << 20];
    let chunk = Chunk::events(EVENTS, &items, true);
    let (fault, bytes) = refused_chunk(EVENTS, &chunk, SMALL);
    let at_most = u64::from(SMALL.unpacked.get());
    assert!(
        matches!(fault.why, Wrong::Frame(Bad::TooLarge { part: Part::Block, len, at_most: most }) if len > 1 << 20 && most == at_most),
        "{fault:?}"
    );
    assert!(bytes < REFUSAL_MAX, "{bytes} bytes for a block that is refused");
}

#[test]
fn packed_bytes_that_state_another_length_are_refused() {
    let honest = Chunk::honest(EVENTS, true);
    for stated in [0_u32, 1, 755, 757, 64 << 20, u32::MAX] {
        let mut chunk = honest.clone();
        let (_, payloads) = chunk.columns.last_mut().expect("the payloads come last");
        payloads.splice(..4, stated.to_le_bytes());
        let (fault, bytes) = refused_chunk(EVENTS, &chunk, Limits::DEFAULT);
        assert!(matches!(fault.why, Wrong::Content(_)), "{stated} stated: {fault:?}");
        assert!(bytes < REFUSAL_MAX, "{stated} stated: {bytes} bytes for a block that is refused");
    }
}

#[test]
fn a_count_beyond_the_columns_takes_no_memory() {
    for track in [EVENTS, INSTANTS, IQ] {
        for count in [ITEMS + 1, 1 << 20, u64::from(u32::MAX)] {
            let mut chunk = Chunk::honest(track, false);
            chunk.head.count = u32::try_from(count).expect("a count of 32 bits");
            let (fault, bytes) = refused_chunk(track, &chunk, Limits::DEFAULT);
            assert_eq!(fault.track, Some(TrackNum::new(track)), "{count} items: {fault}");
            assert!(bytes < REFUSAL_MAX, "track {track}, {count} items: {bytes} bytes for a block that is refused");
        }
    }
}

#[test]
fn parts_that_never_end_on_every_track_hold_no_more_than_allowed() {
    let tracks: Vec<u32> = (1..=64).collect();
    let limits = Limits {
        tracks: Count::new(64),
        definitions: Fixed::new(64 << 10),
        ..SMALL
    };
    let mut receiver = defined(&tracks, limits);
    let size = 1 << 10;
    let whole = limits.block.get();
    let most = u64::from(limits.unfinished.get());
    // a second attach finds nothing of the first one held
    for attach in 0..2 {
        let rounds = (0..64).flat_map(|round| tracks.iter().map(move |track| part(*track, round * size, whole, 1 << 10)));
        let parts: Vec<FrameOwned> = rounds.take(200).collect();
        let (outcome, bytes) = spent(|| {
            let mut held = 0;
            for part in parts {
                match receiver.take_one(part) {
                    Ok(news) => assert_eq!(news, None, "a part gives nothing"),
                    Err(fault) => return (held, Some(fault)),
                }
                held += u64::from(size);
            }
            (held, None)
        });
        let (held, fault) = outcome;
        let fault = fault.expect("more than it may hold");
        assert_eq!(held, most, "attach {attach}: it holds what is allowed, and no more");
        assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Block, at_most } if at_most == most), "{fault:?}");
        assert!(bytes < 4 * most, "attach {attach}: {bytes} bytes to hold {most}");
        receiver.begin_output(RUN, &[]);
        for definition in definitions(&tracks) {
            tell(&mut receiver, &definition).expect("an honest definition");
        }
    }
}

#[test]
fn a_length_that_is_only_announced_takes_no_memory() {
    let mut receiver = defined(&[EVENTS], Limits::DEFAULT);
    let first = part(EVENTS, 0, Limits::DEFAULT.block.get(), 1);
    let (taken, bytes) = spent(|| receiver.take(first));
    assert!(taken.as_ref().is_ok_and(Taken::is_empty), "{taken:?}");
    assert!(bytes < 4 << 10, "{bytes} bytes for a part of one");
}

#[test]
fn parts_out_of_place_are_refused() {
    // the first part has 10 of 100 bytes
    for (at, name) in [(0, "again"), (5, "over it"), (11, "after a hole"), (90, "the last one")] {
        let mut receiver = defined(&[EVENTS], SMALL);
        assert!(matches!(receiver.take_one(part(EVENTS, 0, 100, 10)), Ok(None)), "the first part");
        let fault = refused(&mut receiver, part(EVENTS, at, 100, 10));
        let got = u64::from(at);
        assert!(
            matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 10, got: g } if g == got),
            "{name}: {fault:?}"
        );
    }
    let mut receiver = defined(&[EVENTS], SMALL);
    assert!(matches!(receiver.take_one(part(EVENTS, 0, 100, 10)), Ok(None)), "the first part");
    let fault = refused(&mut receiver, part(EVENTS, 10, 101, 10));
    assert!(matches!(fault.why, Wrong::Mismatch("the length its first part said")), "{fault:?}");
}

#[test]
fn parts_near_the_end_of_32_bits_are_refused() {
    let limits = Limits { block: Fixed::new(u32::MAX), ..SMALL };
    let fault = refused(&mut defined(&[EVENTS], limits), part(EVENTS, u32::MAX, u32::MAX, 1));
    assert!(matches!(fault.why, Wrong::Frame(Bad::PastEnd(Part::Block))), "{fault:?}");
    let fault = refused(&mut defined(&[EVENTS], limits), part(EVENTS, u32::MAX - 1, u32::MAX, 1));
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 0, .. }), "{fault:?}");
}

#[test]
fn a_track_more_than_allowed_is_refused() {
    let mut receiver = defined(&[1, 2, 3, 4], SMALL);
    let fault = tell(&mut receiver, &DescribeOwned::Track(track_def(5))).expect_err("a track too many");
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Tracks, at_most: 4 }), "{fault:?}");
}

#[test]
fn a_track_nobody_attached_is_refused() {
    let mut receiver = Receiver::new(SMALL);
    let input = Input {
        track: TrackNum::new(EVENTS),
        run: RUN,
        first_item: ItemNum::ZERO,
        by_module: false,
    };
    assert_eq!(receiver.begin_inputs(&[input]).len(), 0, "it holds nothing yet");
    tell(&mut receiver, &clock(1, ClockOrigin::Boot)).expect("an honest definition");
    let fault = tell(&mut receiver, &DescribeOwned::Track(track_def(IQ))).expect_err("a track of its own");
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault:?}");
}

#[test]
fn times_over_the_whole_range_are_taken() {
    let mut items = honest_events(0..4);
    items.starts = vec![i64::MIN, -1, i64::MAX, i64::MAX];
    items.ends = vec![i64::MAX; 4];
    let block = Chunk::events(EVENTS, &items, true).write().expect("a block");
    let mut receiver = defined(&[EVENTS], SMALL);
    let news = take_all(&mut receiver, block_parts(EVENTS, 0, &block, 4 << 10)).expect("times of 64 bits");
    let Some(News::Events(batch)) = news else {
        panic!("no events: {news:?}")
    };
    assert_eq!(batch.items, items, "the items as they were sent");
    // nothing starts after the last tick there is, so an earlier one goes back
    let mut earlier = Chunk::events(EVENTS, &honest_events(0..1), true);
    earlier.head.first_item = ItemNum::new(4);
    let block = earlier.write().expect("a block");
    let fault = take_all(&mut receiver, block_parts(EVENTS, 4, &block, 4 << 10)).expect_err("times that go back");
    assert!(matches!(fault.why, Wrong::Order), "{fault:?}");
}

#[test]
fn samples_past_the_last_tick_are_refused() {
    for tick in [i64::MAX, i64::MAX - 8, i64::MIN] {
        let mut chunk = Chunk::honest(IQ, false);
        chunk.head.grid.as_mut().expect("samples have a grid").grid_tick = tick;
        chunk.head.first_tick = tick;
        chunk.head.last_tick = i64::MAX;
        chunk.head.latest_end = i64::MAX;
        let (fault, bytes) = refused_chunk(IQ, &chunk, Limits::DEFAULT);
        assert_eq!(fault.item, Some(ItemNum::ZERO), "{tick}: {fault}");
        assert!(bytes < REFUSAL_MAX, "{tick}: {bytes} bytes for a block that is refused");
    }
}

#[test]
fn item_numbers_end_at_the_last_one() {
    let at_the_last = || {
        let mut receiver = defined(&[EVENTS], SMALL);
        assert!(
            matches!(receiver.take_one(gap(EVENTS, 0, u64::MAX)), Ok(Some(News::Gap(_)))),
            "a gap to the last number"
        );
        receiver
    };
    let fault = refused(&mut at_the_last(), gap(EVENTS, u64::MAX, 1));
    assert!(matches!(fault.why, Wrong::Frame(Bad::ItemsOverflow(_))), "{fault:?}");
    let fault = refused(&mut at_the_last(), gap(EVENTS, 0, 1));
    assert!(
        matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: u64::MAX, got: 0 }),
        "{fault:?}"
    );
    assert!(
        matches!(at_the_last().take_one(end(EVENTS, u64::MAX)), Ok(Some(News::End(_)))),
        "the end at the last number"
    );
}

/// A map between two clocks, `offset` apart.
fn map(from: u32, to: u32, offset: i64) -> DescribeOwned {
    DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(from),
        to: ClockNum::new(to),
        segments: vec![MapSegment::offset(0, offset)],
    })
}

#[test]
fn a_clock_that_maps_to_itself_ends_nowhere_else() {
    let mut receiver = defined(&[EVENTS], SMALL);
    tell(&mut receiver, &clock(2, ClockOrigin::Boot)).expect("a clock");
    // to itself, and round over another
    for (from, to) in [(1, 1), (1, 2), (2, 1)] {
        tell(&mut receiver, &map(from, to, 5)).expect("a map, if of no use");
    }
    let needs = receiver.definitions().needs(TrackNum::new(EVENTS));
    assert_eq!(needs.len(), 6, "two clocks, three maps and the track, each once: {needs:?}");
}

#[test]
fn an_epoch_clock_linked_to_itself_is_refused() {
    let mut receiver = defined(&[EVENTS], SMALL);
    let clock = tell(&mut receiver, &clock(2, ClockOrigin::Epoch));
    let fault = clock.and_then(|_| tell(&mut receiver, &map(2, 2, 5))).expect_err("an epoch after itself");
    assert!(matches!(fault.why, Wrong::Definition(_)), "{fault:?}");
    assert!(said(&fault).contains("epoch clock 2"), "{}", said(&fault));
}

#[test]
fn epoch_clock_comes_with_its_link() {
    let mut receiver = defined(&[EVENTS], SMALL);
    tell(&mut receiver, &clock(2, ClockOrigin::Epoch)).expect("the clock, its link comes next");
    tell(&mut receiver, &map(2, 1, 5)).expect("the link");
    assert_eq!(
        receiver.definitions().needs(TrackNum::new(EVENTS)).len(),
        2,
        "the track still needs its clock alone"
    );
}

#[test]
fn a_map_to_a_clock_that_is_not_there_is_refused() {
    let mut receiver = defined(&[EVENTS], SMALL);
    let fault = tell(&mut receiver, &map(1, 9, 5)).expect_err("a map to nothing");
    assert!(matches!(fault.why, Wrong::Definition(_)), "{fault:?}");
}

#[test]
fn a_track_that_relates_to_itself_is_taken_once() {
    let mut def = track_def(EVENTS);
    def.relations = vec![RelationDefOwned {
        name: "parent".to_owned(),
        target: Some(RelationTarget { run: RUN.record, track: form(EVENTS).id }),
        values: RelationValues::None,
        monotone: false,
        index: RelationIndex::None,
    }];
    let mut receiver = receiver(SMALL);
    tell(&mut receiver, &clock(1, ClockOrigin::Boot)).expect("a clock");
    let news = tell(&mut receiver, &DescribeOwned::Track(def)).expect("a track whose items have parents in it");
    assert!(matches!(news, Some(News::Define(_))), "{news:?}");
    assert_eq!(receiver.definitions().needs(TrackNum::new(EVENTS)).len(), 2, "its clock and itself");
}

#[test]
fn a_definition_of_many_small_parts_takes_a_bounded_amount() {
    let mut def = track_def(EVENTS);
    let dimension = |_| DimensionOwned { name: "a".to_owned(), value: String::new() };
    def.dimensions = (0..900).map(dimension).collect();
    let bytes = record(&DescribeOwned::Track(def));
    let len = u64::try_from(bytes.len()).expect("a record in memory");
    assert!(len <= u64::from(SMALL.definition.get()), "a definition within its limit: {len}");
    let mut receiver = receiver(SMALL);
    tell(&mut receiver, &clock(1, ClockOrigin::Boot)).expect("a clock");
    let parts = define(&bytes);
    let (_, spent) = spent(|| take_all(&mut receiver, parts));
    assert!(spent < 128 * u64::from(SMALL.definition.get()), "{spent} bytes for a definition of {len}");
}

#[test]
fn definitions_that_come_again_count_every_time() {
    let mut receiver = defined(&[EVENTS], SMALL);
    let again = clock(1, ClockOrigin::Boot);
    let fault = (0..10_000).find_map(|_| tell(&mut receiver, &again).err()).expect("an end to the same definition");
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Definition, .. }), "{fault:?}");
}

/// The bytes allocated to take `count` clocks that the clock of a track maps to, where the track is `twice` in a tape.
fn spent_on_maps(count: u32) -> u64 {
    let mut receiver = receiver(Limits::DEFAULT);
    let mut def = track_def(EVENTS);
    def.defined_twice = true;
    let mut frames = define(&record(&clock(1, ClockOrigin::Boot)));
    frames.extend(define(&record(&DescribeOwned::Track(def))));
    for n in 2..count + 2 {
        frames.extend(define(&record(&clock(n, ClockOrigin::Boot))));
        frames.extend(define(&record(&map(1, n, 5))));
    }
    let (taken, bytes) = spent(|| take_all(&mut receiver, frames));
    taken.expect("definitions within the limits");
    bytes
}

#[test]
fn the_work_of_a_definition_does_not_grow_with_those_before() {
    let (some, twice) = (spent_on_maps(400), spent_on_maps(800));
    assert!(twice < 3 * some, "{some} bytes for 400 clocks, {twice} for 800");
}

#[test]
fn ends_and_flags_that_the_track_does_not_have_are_refused() {
    let (fault, _) = refused_chunk(INSTANTS, &Chunk::honest(INSTANTS, true), SMALL);
    assert!(matches!(fault.why, Wrong::Mismatch(_)), "ends and flags: {fault:?}");
    let mut items = honest_events(0..ITEMS);
    items.ends.clone_from(&items.starts);
    let (fault, _) = refused_chunk(INSTANTS, &Chunk::events(INSTANTS, &items, true), SMALL);
    assert!(matches!(fault.why, Wrong::Mismatch(_)), "flags alone: {fault:?}");
}

#[test]
fn a_mark_that_goes_back_is_refused() {
    let mut receiver = defined(&[EVENTS], SMALL);
    for until in [i64::MIN, 0, i64::MAX] {
        let news = receiver.take_one(mark(EVENTS, until)).expect("a mark that goes on");
        assert!(matches!(news, Some(News::Mark(_))), "{until}: {news:?}");
    }
    assert!(matches!(receiver.take_one(mark(EVENTS, i64::MAX)), Ok(None)), "the same mark says nothing");
    let fault = refused(&mut receiver, mark(EVENTS, i64::MAX - 1));
    assert!(matches!(fault.why, Wrong::Order), "{fault:?}");
}

#[test]
fn a_late_count_that_goes_back_is_refused() {
    let mut receiver = defined(&[EVENTS], SMALL);
    let news = receiver.take_one(late(EVENTS, u64::MAX)).expect("a count");
    assert!(matches!(news, Some(News::Late(_))), "{news:?}");
    let fault = refused(&mut receiver, late(EVENTS, u64::MAX - 1));
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Late, expected: u64::MAX, .. }), "{fault:?}");
}

#[test]
fn an_end_with_a_wrong_count_is_refused() {
    for items in [0, ITEMS - 1, ITEMS + 1, u64::MAX] {
        let mut receiver = receiver(SMALL);
        // all but the two ends and the finish
        let mut frames = honest([0, 0]);
        frames.truncate(frames.len() - 3);
        take_all(&mut receiver, frames).expect("an honest feed");
        let fault = refused(&mut receiver, end(EVENTS, items));
        assert!(
            matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: ITEMS, got } if got == items),
            "{items}: {fault:?}"
        );
    }
}

#[test]
fn nothing_comes_after_finish() {
    let finished = honest([0, 0]);
    let definition = finished.first().cloned().expect("a definition");
    let after = [
        definition,
        part(EVENTS, 0, 10, 1),
        gap(EVENTS, ITEMS, 1),
        mark(EVENTS, 1 << 40),
        late(EVENTS, 9),
    ];
    let after = after.into_iter().chain([end(EVENTS, ITEMS), FrameOwned::Finish]);
    for frame in after {
        let mut receiver = receiver(SMALL);
        take_all(&mut receiver, finished.clone()).expect("an honest feed");
        assert!(receiver.is_finished(), "it said that nothing follows");
        let name = format!("{frame:?}");
        let fault = refused(&mut receiver, frame);
        assert!(matches!(fault.why, Wrong::Ended), "{name}: {fault:?}");
    }
}

#[test]
fn nothing_is_taken_after_a_lie_until_a_new_attach() {
    let honest = honest([0, 0]);
    let mut receiver = receiver(SMALL);
    let fault = refused(&mut receiver, part(9, 0, 10, 1));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault:?}");
    for frame in &honest {
        let fault = refused(&mut receiver, frame.clone());
        assert!(matches!(fault.why, Wrong::Ended), "{frame:?}: {fault:?}");
    }
    assert!(!receiver.is_finished(), "a feed that broke has no good end");
    receiver.begin_output(RUN, &[]);
    take_all(&mut receiver, honest).expect("an honest feed in a new attach");
    assert!(receiver.is_finished(), "it said that nothing follows");
}

#[test]
fn a_gap_of_no_known_cause_is_refused() {
    let mut receiver = defined(&[EVENTS], SMALL);
    let gap = Gap {
        track: TrackNum::new(EVENTS),
        first_item: ItemNum::ZERO,
        items: 1,
        cause: GapCause::Unknown(77),
    };
    let fault = refused(&mut receiver, FrameOwned::Gap(gap));
    assert!(matches!(fault.why, Wrong::Frame(Bad::Unknown(Part::Gap))), "{fault:?}");
}

#[test]
fn frames_of_an_earlier_attach_are_refused() {
    let all = honest([0, 0]);
    // the first events block has come, and half of the first samples block
    let (before, after) = all.split_at(9);
    let resumed = || {
        let mut receiver = receiver(SMALL);
        take_all(&mut receiver, before.to_vec()).expect("an honest feed");
        let next = receiver.begin_output(RUN, &[]);
        assert_eq!(next.iter().map(|n| n.item.get()).collect::<Vec<_>>(), [32, 0], "whole blocks alone count");
        receiver
    };
    // before the definitions of this attach
    let old_part = after.first().cloned().expect("the other half of the samples block");
    let fault = refused(&mut resumed(), old_part.clone());
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault:?}");
    // after them
    let (definitions, blocks) = before.split_at(6);
    let resumed_and_defined = || {
        let mut receiver = resumed();
        take_all(&mut receiver, definitions.to_vec()).expect("the definitions again");
        receiver
    };
    let fault = refused(&mut resumed_and_defined(), old_part);
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 0, .. }), "{fault:?}");
    // a block that came before
    let old_block = blocks.first().cloned().expect("the first events block");
    let fault = refused(&mut resumed_and_defined(), old_block);
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: 32, got: 0 }), "{fault:?}");
}

#[test]
fn a_part_of_a_definition_does_not_live_through_an_attach() {
    let mut receiver = receiver(SMALL);
    let mut parts = define(&record(&clock(1, ClockOrigin::Boot)));
    let second = parts.pop().expect("two parts");
    take_all(&mut receiver, parts).expect("the first part");
    receiver.begin_output(RUN, &[]);
    let fault = refused(&mut receiver, second);
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 0, .. }), "{fault:?}");
}

#[test]
fn a_definition_of_no_kind_is_refused() {
    let mut receiver = receiver(SMALL);
    let fault = said(&refused_record(&mut receiver, vec![0xff; 64]));
    assert_eq!(fault, "a bad definition: a definition of a kind this writer doesn't know");
    assert!(receiver.definitions().tracks().next().is_none(), "no track is held");
}

/// Why `receiver` refuses `record` as a definition.
fn refused_record(receiver: &mut Receiver, record: Vec<u8>) -> Fault {
    let len = u32::try_from(record.len()).expect("a short record");
    let frame = FrameOwned::Define(DefinePartOwned { at: Fixed::new(0), len: Fixed::new(len), bytes: record });
    refused(receiver, frame)
}

/// A receiver in its second attach, which took the first events block in the one before.
fn gone_on() -> Receiver {
    let mut receiver = receiver(SMALL);
    let mut frames = honest([0, 0]);
    // the definitions, and the two parts of the block
    frames.truncate(8);
    take_all(&mut receiver, frames).expect("an honest feed");
    let next = receiver.begin_output(RUN, &[]);
    assert_eq!(
        next.first().map(|n| (n.track.get(), n.item.get())),
        Some((EVENTS, 32)),
        "it goes on after the block"
    );
    receiver
}

#[test]
fn a_track_defined_otherwise_after_a_resume_is_refused() {
    let fault = refused_last(&mut gone_on(), "another track", defined_otherwise());
    assert_eq!(fault, "track 1: defined again, and otherwise");
}

#[test]
fn a_clock_defined_otherwise_after_a_resume_is_refused() {
    let DescribeOwned::Clock(mut other) = clock(1, ClockOrigin::Boot) else {
        panic!("a clock")
    };
    other.label = "another".into();
    let lie = [DescribeOwned::Clock(other), DescribeOwned::Track(track_def(EVENTS))];
    let frames = lie.iter().flat_map(|definition| define(&record(definition))).collect();
    let fault = refused_last(&mut gone_on(), "a track on another clock", frames);
    assert_eq!(fault, "track 1: defined again, and otherwise");
}

#[test]
fn a_bundle_whose_bytes_do_not_have_its_hash_is_refused() {
    let bundle = DescribeOwned::Bundle { hash: vec![7; 32], bytes: vec![1, 2, 3] };
    let fault = tell(&mut defined(&[EVENTS], SMALL), &bundle).expect_err("a bundle under a false hash");
    assert!(matches!(fault.why, Wrong::Mismatch(_)), "{fault:?}");
}

/// The seeds in `folder` with their names, in order.
fn seeds(folder: &str) -> Vec<(String, Vec<u8>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    let mut seeds: Vec<(String, Vec<u8>)> = std::fs::read_dir(&folder)
        .expect("the seeds folder")
        .map(|entry| {
            let entry = entry.expect("an entry");
            (entry.file_name().to_string_lossy().into_owned(), std::fs::read(entry.path()).expect("a seed"))
        })
        .collect();
    seeds.sort();
    seeds
}

/// Each lie among the seeds of the frames, and what the refusal [says], whole.
const SEED_LIES: &[(&str, &str)] = &[
    ("after-finish", "it comes after the end"),
    ("attach-before-item", "track 1 item 32: item 0 came, item 32 was next"),
    ("attach-before-part", "track 1 item 0: the track is not attached or not defined"),
    ("attach-before-part-defined", "track 1 item 0: byte # came, byte 0 was next"),
    ("bank-after-its-end", "track 4 item 64: it comes after the end"),
    ("bank-block-before-a-mark", "track 4 item 33: times go back"),
    ("bank-end-too-few", "track 4 item 64: item 63 came, item 64 was next"),
    ("bank-gap-counts", "track 4 item 33: it contradicts a gap of a bank, which counts no items"),
    ("bank-gap-elsewhere", "track 4 item 33: item 0 came, item 33 was next"),
    ("bank-hole", "track 4 item 0: item 33 came, item 0 was next"),
    ("bank-mark-back", "track 4 item 33: times go back"),
    ("bank-mark-last", "track 4 item 33: times go back"),
    ("block-before-definition", "track 1 item 0: the track is not attached or not defined"),
    ("block-too-long", "track 1 item 0: a bad frame: block: 4294967295, at most 65536"),
    ("definition-too-long", "a bad frame: definition: 4294967295, at most 4096"),
    ("end-long-reason", "track 1 item 64: a bad frame: reason: 5000, at most 300"),
    ("end-too-few", "track 1 item 64: item 63 came, item 64 was next"),
    ("end-too-many", "track 1 item 64: item 18446744073709551615 came, item 64 was next"),
    ("end-twice", "track 1 item 64: it comes after the end"),
    ("finish-early", "track 1 item 0: it contradicts the end of every track"),
    ("finish-twice", "it comes after the end"),
    ("gap-empty", "track 1 item 0: a bad frame: gap: empty"),
    ("gap-in-a-block", "track 1 item 0: it contradicts the block that had begun"),
    (
        "gap-past-the-end",
        "track 1 item 18446744073709551615: a bad frame: track 1: item numbers past the last one",
    ),
    ("item-ahead", "track 1 item 0: item 5 came, item 0 was next"),
    ("item-before-a-gap", "track 1 item 40: item 0 came, item 40 was next"),
    ("item-last", "track 1 item 0: item 18446744073709551615 came, item 0 was next"),
    ("late-back", "track 1 item 32: late count 0 came, late count 1 was next"),
    ("mark-after-items", "track 1 item 0: times go back"),
    ("mark-back", "track 1 item 32: times go back"),
    ("part-again", "track 1 item 0: byte 0 came, byte # was next"),
    ("part-empty", "track 1 item 0: a bad frame: frame: empty"),
    ("part-far-ahead", "track 1 item 0: a bad frame: block: bytes past its length"),
    ("part-left-out", "track 1 item 0: byte # came, byte 0 was next"),
    ("part-of-another-length", "track 1 item 0: it contradicts the length its first part said"),
    ("samples-overlap", "track 2 item 64: times go back"),
    ("track-undefined", "track 9 item 0: the track is not attached or not defined"),
];

/// The lie `name` of `lies` is refused as it says there; an honest seed is not refused, and `raw-*` may come out either way.
fn assert_refusal(name: &str, refused: Option<&str>, lies: &[(&str, &str)]) {
    let lie = lies.iter().find(|(lie, _)| *lie == name);
    match (lie, refused) {
        (Some((_, why)), Some(refused)) => assert!(says(refused, why), "{name}: {refused}, not {why}"),
        (Some((_, why)), None) => panic!("{name} is taken, not refused: {why}"),
        (None, refused) if name.starts_with("honest") => assert_eq!(refused, None, "{name}"),
        (None, _) => assert!(name.starts_with("raw-"), "{name}: a seed that says nothing of what must come of it"),
    }
}

/// Every lie of `lies` has its seed.
fn assert_all_there(seeds: &[(String, Vec<u8>)], lies: &[(&str, &str)]) {
    for (lie, _) in lies {
        assert!(seeds.iter().any(|(name, _)| name == lie), "no seed {lie}");
    }
}

#[test]
fn the_corpus_of_frames_replays() {
    let seeds = seeds("seeds-frames");
    assert_all_there(&seeds, SEED_LIES);
    for (name, seed) in &seeds {
        let came = frames(seed);
        assert_refusal(name, came.refused.as_deref(), SEED_LIES);
        assert_eq!(came, frames(seed), "{name}: the same twice");
        let whole = |taken, again, items| Frames { taken, again, items, finished: true, ..Frames::default() };
        match name.as_str() {
            "honest" | "honest-output" => assert_eq!(came, whole(19, 0, 2 * ITEMS), "{name}"),
            "honest-resume" => assert_eq!(came, whole(25, 1, 2 * ITEMS), "{name}"),
            "honest-resume-in-a-block" => assert_eq!(came, whole(28, 1, 2 * ITEMS), "{name}"),
            "honest-another-run" => assert_eq!(came, whole(29, 1, 3 * ITEMS), "{name}"),
            "honest-bank" | "honest-bank-output" => assert_eq!(came, whole(27, 0, 3 * ITEMS), "{name}"),
            "honest-bank-resume" | "honest-bank-resume-after-a-mark" => assert_eq!(came, whole(39, 1, 3 * ITEMS), "{name}"),
            // behind a gap the source sends the change at the tick of the gap again, and it is given once
            "honest-bank-resume-behind-a-gap" | "honest-bank-resume-in-a-block" => assert_eq!(came, whole(40, 1, 3 * ITEMS), "{name}"),
            _ => {}
        }
    }
}

/// Each lie among the seeds of the blocks, and what the refusal [says], whole.
const BLOCK_LIES: &[(&str, &str)] = &[
    (
        "bank-column-cut",
        "track 4 item 0: its content is refused: level frame: a frame of another length than the bank's: a frame of another length than the bank's",
    ),
    (
        "bank-count-huge",
        "track 4 item 0: its content is refused: changes: 4294967295 read from the file is over 4194304: 4294967295 read from the file is over 4194304",
    ),
    (
        "bank-count-one-less",
        "track 4 item 0: its content is refused: level directory: stretches that don't add up to the chunk: stretches that don't add up to the chunk",
    ),
    (
        "bank-levels-left-out",
        "track 4 item 0: its content is refused: no level frame column where one is due",
    ),
    (
        "bank-starts-later",
        "track 4 item 0: its content is refused: level directory: stretches that don't add up to the chunk: stretches that don't add up to the chunk",
    ),
    ("count-huge", "track 1 item 0: a bad frame: block: #, at most 262144"),
    (
        "count-iq-huge",
        "track 2 item 0: the time grid of the samples: chunk at sample 0: first or last tick not its samples' on its grid",
    ),
    (
        "count-iq-one-more",
        "track 2 item 0: the time grid of the samples: chunk at sample 0: first or last tick not its samples' on its grid",
    ),
    (
        "count-one-less",
        "track 1 item 0: its content is refused: the starts column breaks the format: period doesn't reach the last tick",
    ),
    (
        "count-one-more",
        "track 1 item 0: its content is refused: the starts column breaks the format: period doesn't reach the last tick",
    ),
    ("grid-tick-last", "track 2 item 0: the time grid of the samples: sample 63: tick past i64"),
    ("instants-with-ends", "track 3 item 0: it contradicts a track whose items have no end"),
    ("item-of-another-place", "track 1 item 0: it contradicts the first item of its frame"),
    (
        "lz4-says-huge",
        "track 1 item 0: its content is refused: decoded length 4294967295 over what the column holds",
    ),
    (
        "lz4-says-less",
        "track 1 item 0: its content is refused: lz4 payloads column doesn't decode: malformed block, or another decoded length",
    ),
    (
        "lz4-says-more",
        "track 1 item 0: its content is refused: lz4 payloads column doesn't decode: malformed block, or another decoded length",
    ),
    ("payloads-left-out", "track 1 item 0: its content is refused: no payloads column"),
    ("starts-left-out", "track 1 item 0: its content is refused: no starts column"),
    ("track-of-another", "track 1 item 0: a bad definition: track 2 is not open"),
];

/// The seeds of lies that ww_tape does not write.
const UNWRITTEN: &[&str] = &["grid-item-ahead"];

#[test]
fn the_corpus_of_blocks_replays() {
    let seeds = seeds("seeds-blocks");
    assert_all_there(&seeds, BLOCK_LIES);
    for (name, seed) in &seeds {
        let came = blocks(seed);
        if UNWRITTEN.contains(&name.as_str()) {
            assert_eq!(came, Blocks { edits: 1, ..Blocks::default() }, "{name}");
            continue;
        }
        assert_refusal(name, came.refused.as_deref(), BLOCK_LIES);
        assert_eq!(came, blocks(seed), "{name}: the same twice");
        if name.starts_with("honest") {
            assert_eq!(came.items, ITEMS, "{name}: the items");
        }
        if BLOCK_LIES.iter().any(|(lie, _)| lie == name) {
            assert!(came.written, "{name}: ww_tape writes it");
        }
    }
}

/// What a whole feed with a lie may allocate: less than its largest block becomes when it is unpacked.
const LIE_MAX: u64 = 1 << 20;

#[test]
fn every_lie_of_the_hostile_module_is_refused_by_name() {
    for lie in FRAME_LIES {
        let mut receiver = receiver(SMALL);
        let frames = (lie.frames)();
        let (fault, bytes) = spent(|| refused_last(&mut receiver, lie.name, frames));
        assert!(says(&fault, lie.refusal), "{}: {fault}, not {}", lie.name, lie.refusal);
        assert!(bytes < LIE_MAX, "{}: {bytes} bytes for a feed that is refused", lie.name);
        let next = honest([0, 0]).into_iter().next().expect("a frame");
        let after = refused(&mut receiver, next);
        assert!(matches!(after.why, Wrong::Ended), "{}: the feed goes on: {after:?}", lie.name);
    }
}
