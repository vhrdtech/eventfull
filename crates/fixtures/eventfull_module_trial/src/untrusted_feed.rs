//! Frames and blocks as bytes nobody vouches for: the bodies of the fuzz targets of the feed (FEED-9).
//!
//! Both start from an honest feed and change it, as random bytes never pass a checksum. What is taken is held against a naive
//! model of where each track stands, and what is refused must say why.
//!
//! [frames]: one byte of flags (bit 0 the output side, else the inputs, bit 1 the limits of [SMALL], else the default ones, bit 2
//! the bank of [honest_bank] comes too), then steps. The honest frames are those of [honest], and those of the bank before the last.
//!
//! | Step | Bytes after it | What it does |
//! |---|---|---|
//! | 0 | count | so many honest frames |
//! | 1 | length (2), bytes | a frame as its bytes |
//! | 2 | field, value (8) | the next honest frame with a field changed, see below |
//! | 3 | count | leaves out so many honest frames |
//! | 4 | 0, or 1 for another run | attaches again, and the honest side goes on where it is told to |
//! | 5 | count | the frame before, so many times again |
//! | 6 | kind, track, a (8), b (8) | a frame made up: gap, mark, late count, end, finish, definition, block |
//! | 7 | tick (8) | a block of [ITEMS] samples after those that came, on a grid of its own that starts at the tick |
//!
//! The fields of a frame: 0 track, 1 item or time, 2 `at`, 3 `len`, 4 how many bytes stay, 5 which byte is flipped.
//!
//! [blocks]: one byte of flags (bit 0 the rest is the block itself, bits 1 and 2 the track, 3 for the bank, bit 3 its columns have ends and flags
//! whatever the track says), then edits of 12 bytes: what, the column, a place (2), a value (8). See `Chunk::edit`. The checksums
//! are made after the edits, so they are right.
//!
//! Numbers are little endian. A step or an edit cut short is the end.
//!
//! [FeedLie] and [FRAME_LIES] are what `module_feed_hostile` does wrong, as its tests ask for it.

#![expect(
    clippy::missing_panics_doc,
    reason = "tests only: a panic here is a finding or a fault of the test"
)]

use std::collections::BTreeMap;
use std::error::Error;
use std::ops::Range;

use eventfull_feed::{CutLimits, CutPart, Cutter, EventBatch, EventItems, LevelsBatch, News, Receiver, SampleBatch, TrackForm};
use eventfull_feed_api::{
    BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits, Mark, RunId,
};
use eventfull_signal::{GapCause as LevelsGap, Levels, LevelsBuf};
use eventfull_time::{Rate, Tick};
use exact_units::{Count, Fixed, MagnitudeOf};
use shrink_wrap::prelude::UNib32;
use shrink_wrap::{DeserializeShrinkWrapOwned as _, SerializeShrinkWrapOwned as _};
use ww_tape::chunk::{Column, chunk_len, write_chunk};
use ww_tape::levels::LevelBuf;
use ww_tape::payloads::{EncodedPayloads, PayloadCodec};
use ww_tape::samples::{Scalar, encode, max_encoded_len};
use ww_tape::times::EncodedTimes;
use ww_tape::{
    Block, BlockId, BlockKind, ChunkHead, ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, ClockOrigin, Codec, ColumnKind, ColumnSpec,
    DescribeOwned, ElementDesc, EndMode, Ends, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude, MapSegment, Ratio64, SampleShape,
    SchemaOwned, Segment, SeriesGrid, SessionTag, TileCoords, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};

use crate::untrusted_bank::{BANK, bank_def, honest_bank, honest_levels};

/// The track of spans with flags.
pub const EVENTS: u32 = 1;
/// The track of samples of two channels.
pub const IQ: u32 = 2;
/// The track of instants without flags.
pub const INSTANTS: u32 = 3;
/// The items of each honest track.
pub const ITEMS: u64 = 64;
/// The items of an honest block.
pub const BLOCK_ITEMS: u64 = 32;
/// The ticks between two honest events.
const STEP: i64 = 10;
/// The ticks between two honest samples.
// spirit-level: allow(C0033) in ticks, which a track keeps as a bare ratio
const PERIOD: u64 = 8;

/// Limits that a short input reaches.
pub const SMALL: Limits = Limits {
    frame: Fixed::new(4 << 10),
    block: Fixed::new(64 << 10),
    unpacked: Fixed::new(256 << 10),
    unfinished: Fixed::new(96 << 10),
    definition: Fixed::new(4 << 10),
    definitions: Fixed::new(16 << 10),
    tracks: Count::new(4),
};

/// The bytes of a frame made up, at most: over what a frame may carry by default.
const MADE_LEN_MAX: usize = 65 << 10;
/// The bytes an edit makes a column as long as, at most.
const COLUMN_LEN_MAX: usize = 64 << 10;
/// The bytes of a block that is written, at most.
const BLOCK_LEN_MAX: usize = 1 << 20;

/// What came of an input as the frames of a feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frames {
    /// The frames taken.
    pub taken: usize,
    /// The frames given as bytes that are none.
    pub unread: usize,
    /// The attaches after the first.
    pub again: usize,
    /// The items that came.
    pub items: u64,
    /// The feed is finished.
    pub finished: bool,
    /// Why a frame was refused, with every cause. Nothing is taken after it.
    pub refused: Option<String>,
}

/// Takes `input` as the frames that the other side of a feed sends.
///
/// # Panics
///
/// What the receiver gives contradicts what it gave before, or an error has no text: what the fuzz target looks for.
pub fn frames(input: &[u8]) -> Frames {
    let mut input = Bytes(input);
    let flags = input.byte().unwrap_or(0);
    let limits = if flags & 2 == 0 { Limits::DEFAULT } else { SMALL };
    let mut feed = Feed::new([flags & 1 != 0, flags & 4 != 0], limits);
    while feed.seen.refused.is_none() && feed.step(&mut input).is_some() {}
    feed.seen.finished = feed.receiver.is_finished();
    if feed.seen.finished {
        let open: Vec<u32> = feed.model.tracks.iter().filter(|(_, held)| !held.ended).map(|(track, _)| *track).collect();
        assert!(open.is_empty(), "the feed is finished, and these tracks have not ended: {open:?}");
    }
    feed.seen
}

/// An honest side whose frames are changed on their way, and the receiver.
struct Feed {
    receiver: Receiver,
    /// The frames come out of a module
    output: bool,
    /// The bank is one of the tracks
    with_bank: bool,
    run: RunId,
    model: Model,
    /// The honest frames to come
    honest: std::vec::IntoIter<FrameOwned>,
    /// The frame sent last
    last: Option<FrameOwned>,
    seen: Frames,
}

impl Feed {
    fn new([output, with_bank]: [bool; 2], limits: Limits) -> Self {
        let run = RunId { record: [1; 16], nonce: 0 };
        let mut feed = Self {
            receiver: Receiver::new(limits),
            output,
            with_bank,
            run,
            model: Model::default(),
            honest: Vec::new().into_iter(),
            last: None,
            seen: Frames::default(),
        };
        feed.attach();
        feed
    }

    /// Attaches again, with another run where `anew`.
    fn again(&mut self, anew: bool) {
        if anew {
            self.run.nonce += 1;
            self.model = Model::default();
        }
        self.attach();
        self.seen.again += 1;
    }

    /// The next step of `input`. None at its end.
    fn step(&mut self, input: &mut Bytes<'_>) -> Option<()> {
        match input.byte()? {
            0 => {
                for _ in 0..input.byte()? {
                    let frame = self.honest.next()?;
                    self.send(frame)?;
                }
            }
            1 => {
                let len = input.short()?;
                self.send_bytes(input.some(len.into()))?;
            }
            2 => {
                let (field, value) = (input.byte()?, input.long()?);
                let mut frame = self.honest.next()?;
                change(&mut frame, field, value);
                self.send(frame)?;
            }
            3 => (0..input.byte()?).try_for_each(|_| self.honest.next().map(drop))?,
            4 => self.again(input.byte()? & 1 != 0),
            5 => {
                let (times, frame) = (input.byte()?, self.last.clone()?);
                (0..times).try_for_each(|_| self.send(frame.clone()))?;
            }
            6 => {
                let (kind, track, a, b) = (input.byte()?, input.byte()?, input.long()?, input.long()?);
                self.send(made_up(kind, u32::from(track).max(1), a, b))?;
            }
            7 => {
                let tick = input.long()?.cast_signed();
                self.samples_at(tick).into_iter().try_for_each(|frame| self.send(frame))?;
            }
            // no step: passed over
            _ => {}
        }
        Some(())
    }

    /// A block of the samples after those that came, which start at `tick`. No frames when their ticks end
    /// before they do.
    fn samples_at(&self, tick: i64) -> Vec<FrameOwned> {
        let next = self.model.tracks.get(&IQ).map_or(0, |held| held.next);
        let block = Chunk::samples_at(next, tick).and_then(|chunk| chunk.write());
        block.map_or_else(Vec::new, |block| block_parts(IQ, next, &block, place(SMALL.frame.get())))
    }

    /// Starts the feed or goes on with it: the receiver must say where the model stands.
    fn attach(&mut self) {
        let told: Vec<(u32, u64, Option<Tick>)> = if self.output {
            let next = self.receiver.begin_output(self.run, &[]);
            next.iter().map(|n| (n.track.get(), n.item.get(), n.known_to)).collect()
        } else {
            let input = |n| Input {
                track: TrackNum::new(n),
                run: self.run,
                first_item: ItemNum::ZERO,
                by_module: false,
            };
            let mut inputs = vec![input(EVENTS), input(IQ)];
            inputs.extend(self.with_bank.then(|| input(BANK)));
            let positions = self.receiver.begin_inputs(&inputs);
            assert!(positions.iter().all(|p| p.run == self.run), "a position of another run");
            positions.iter().map(|p| (p.track.get(), p.next_item.get(), p.known_to)).collect()
        };
        let known: Vec<(u32, u64)> = self.model.tracks.iter().map(|(track, held)| (*track, held.next)).collect();
        let items: Vec<(u32, u64)> = told.iter().map(|(track, next, _)| (*track, *next)).collect();
        assert_eq!(items, known, "where the receiver goes on, and what it gave");
        for (track, _, known_to) in &told {
            let held = self.model.tracks.get(track).expect("compared just now");
            let (mark, known_to) = (held.mark.filter(|_| held.is_bank), known_to.map(|to| to.0));
            // what happened at the last tick was given already where a gap came there
            let is_there = mark == known_to || mark.and_then(|mark| mark.checked_sub(1)) == known_to;
            assert!(is_there, "track {track} goes on at {known_to:?} and is known up to {mark:?}");
        }
        if !self.output {
            self.model.start(EVENTS, 0);
            self.model.start(IQ, 0);
            if self.with_bank {
                self.model.start(BANK, 0);
            }
        }
        let next = [EVENTS, IQ].map(|track| self.model.tracks.get(&track).map_or(0, |held| held.next));
        let mut frames = honest(next);
        if self.with_bank {
            let bank = told.iter().find(|(track, ..)| *track == BANK);
            let known_to = bank.and_then(|(.., known_to)| known_to.map(|to| to.0));
            let last = frames.len() - 1;
            frames.splice(last..last, honest_bank(known_to, bank.map_or(0, |(_, next, _)| *next)));
        }
        self.honest = frames.into_iter();
    }

    /// Has the receiver take the frame that `bytes` are, if they are one. None when it is refused.
    fn send_bytes(&mut self, bytes: &[u8]) -> Option<()> {
        match FrameOwned::from_ww_bytes_owned(bytes) {
            Ok(frame) => self.send(frame),
            Err(error) => {
                said(&error);
                self.seen.unread += 1;
                Some(())
            }
        }
    }

    /// Has the receiver take `frame`. None when it is refused.
    fn send(&mut self, frame: FrameOwned) -> Option<()> {
        self.last = Some(frame.clone());
        match self.receiver.take(frame) {
            Ok(news) => {
                self.seen.taken += 1;
                for news in news {
                    self.seen.items += self.model.take(&news);
                }
                Some(())
            }
            Err(fault) => {
                self.seen.refused = Some(said(&fault));
                None
            }
        }
    }
}

/// `field` of `frame` changed to `value`. A field the frame does not have stays.
fn change(frame: &mut FrameOwned, field: u8, value: u64) {
    if field == 0 {
        let Some(number) = TrackNum::try_new(low(value)) else { return };
        match frame {
            FrameOwned::Block(BlockPartOwned { track, .. })
            | FrameOwned::Gap(Gap { track, .. })
            | FrameOwned::Mark(Mark { track, .. })
            | FrameOwned::Late(Late { track, .. })
            | FrameOwned::End(EndOwned { track, .. }) => *track = number,
            _ => {}
        }
        return;
    }
    if field == 1 {
        match frame {
            FrameOwned::Block(BlockPartOwned { first_item: item, .. })
            | FrameOwned::Gap(Gap { first_item: item, .. })
            | FrameOwned::End(EndOwned { items: item, .. }) => *item = ItemNum::new(value),
            FrameOwned::Mark(mark) => mark.until = Tick(value.cast_signed()),
            FrameOwned::Late(late) => late.items = value,
            _ => {}
        }
        return;
    }
    let (FrameOwned::Define(DefinePartOwned { at, len, bytes }) | FrameOwned::Block(BlockPartOwned { at, len, bytes, .. })) = frame else {
        return;
    };
    match field {
        2 => *at = Fixed::new(low(value)),
        3 => *len = Fixed::new(low(value)),
        4 => bytes.truncate(place(low(value))),
        5 => {
            if let Some(byte) = bytes.get_mut(place(low(value))) {
                *byte ^= 0x41;
            }
        }
        _ => {}
    }
}

/// A frame of `kind` with the numbers `a` and `b`, whatever they say.
fn made_up(kind: u8, track: u32, a: u64, b: u64) -> FrameOwned {
    let track = TrackNum::new(track);
    let zeros = |len: u64| vec![0; place(low(len)).min(MADE_LEN_MAX)];
    match kind {
        0 => FrameOwned::Gap(Gap {
            track,
            first_item: ItemNum::new(a),
            items: b,
            cause: GapCause::Damaged,
        }),
        1 => FrameOwned::Mark(Mark { track, until: Tick(a.cast_signed()) }),
        2 => FrameOwned::Late(Late { track, items: a }),
        3 => {
            let how = match b {
                0 => HowOwned::Finished,
                1 => HowOwned::Cancelled,
                len => HowOwned::Failed("x".repeat(place(low(len)).min(MADE_LEN_MAX))),
            };
            FrameOwned::End(EndOwned { track, items: ItemNum::new(a), how })
        }
        4 => FrameOwned::Finish,
        5 => FrameOwned::Define(DefinePartOwned { at: Fixed::new(0), len: Fixed::new(low(a)), bytes: zeros(b) }),
        _ => FrameOwned::Block(BlockPartOwned {
            track,
            first_item: ItemNum::new(a),
            at: Fixed::new(0),
            len: Fixed::new(low(b)),
            bytes: zeros(b >> 32),
        }),
    }
}

/// Where the tracks stand, by what the receiver gave.
#[derive(Debug, Default)]
struct Model {
    tracks: BTreeMap<u32, Held>,
}

/// What came of a track.
#[derive(Debug, Default)]
struct Held {
    next: u64,
    last_tick: Option<i64>,
    mark: Option<i64>,
    late: u64,
    /// The ticks between its samples, by its definition. None for events
    period: Option<Ratio64>,
    /// It is a bank of digital signals, whose mark is the time up to which it is known
    is_bank: bool,
    /// Its bank had a gap since its last batch
    in_gap: bool,
    /// Its bank had a batch, and no gap since
    holds: bool,
    /// Its end came: nothing more may
    ended: bool,
}

impl Model {
    /// Track `track` starts at `next`, unless it is there.
    fn start(&mut self, track: u32, next: u64) -> &mut Held {
        self.tracks.entry(track).or_insert(Held { next, ..Held::default() })
    }

    /// What came of `track`, which says something more.
    fn held(&mut self, track: TrackNum) -> &mut Held {
        let held = self.tracks.get_mut(&track.get()).expect("news of a track that is attached or defined");
        assert!(!held.ended, "news of track {} after its end", track.get());
        held
    }

    /// Takes `news`, which must follow on what came before. How many items it has.
    fn take(&mut self, news: &News) -> u64 {
        match news {
            News::Define(definition) => {
                if let DescribeOwned::Track(def) = &**definition {
                    let held = self.start(def.number.get(), 0);
                    held.period = match &def.kind {
                        TrackKindOwned::Series(grid) => Some(grid.period),
                        _ => None,
                    };
                    held.is_bank = matches!(def.kind, TrackKindOwned::Levels(_));
                }
                0
            }
            News::Restart(track) => {
                assert!(self.tracks.remove(&track.get()).is_some(), "another run for a track that was held");
                0
            }
            News::Events(batch) => {
                assert_events(batch);
                let ticks = batch.items.starts.first().copied().zip(batch.items.starts.last().copied());
                self.held(batch.track).follow(batch.first_item, batch.items.len(), ticks)
            }
            News::Samples(batch) => {
                let count = samples(batch);
                let held = self.held(batch.track);
                let period = held.period.expect("samples of a track that is defined as a series");
                let number = u32::try_from(count).expect("a count of 32 bits");
                let ticks = batch.grid.chunk_ticks(period, batch.first_item, number).expect("samples whose ticks are times");
                assert_eq!(ticks.0, batch.first_tick, "the first tick of samples and their grid");
                held.follow(batch.first_item, count, Some(ticks))
            }
            News::Levels(batch) => self.held(batch.track).levels(batch),
            News::Gap(gap) => {
                let held = self.held(gap.track);
                assert_eq!(gap.first_item.get(), held.next, "the first item of a gap");
                assert_eq!(gap.items == 0, held.is_bank, "a gap of nothing, or a bank's that counts items");
                assert!(!held.in_gap, "a gap of a bank is said once");
                held.in_gap = held.is_bank;
                held.holds = false;
                held.next = held.next.checked_add(gap.items).expect("a gap ends at an item number");
                0
            }
            News::Mark(mark) => {
                let held = self.held(mark.track);
                assert!(held.mark.is_none_or(|m| m < mark.until.0), "a mark that says nothing new");
                held.mark = Some(mark.until.0);
                0
            }
            News::Late(late) => {
                let held = self.held(late.track);
                assert!(held.late < late.items, "a late count that says nothing new");
                held.late = late.items;
                0
            }
            News::End(end) => {
                let held = self.held(end.track);
                assert_eq!(end.items.get(), held.next, "the items of a track that ended");
                held.ended = true;
                0
            }
        }
    }
}

impl Held {
    /// A bank goes on where it was known up to, or later behind a gap and where nothing was known before.
    fn levels(&mut self, batch: &LevelsBatch) -> u64 {
        assert!(self.is_bank, "levels of a track that is no bank");
        assert_eq!(batch.first_item.get(), self.next, "the first change of a batch");
        assert!(batch.from < batch.to, "a batch of no time");
        let goes_on = |known_to: i64| batch.from.0 == known_to || (!self.holds && batch.from.0 > known_to);
        assert!(self.mark.is_none_or(goes_on), "a bank leaves a hole nobody spoke of");
        for run in &batch.runs {
            let ticks = run.changes.ticks();
            assert!(ticks.is_sorted(), "the changes of a signal in order");
            let end = run.gap.map(|(at, _)| at.0);
            let all = || ticks.iter().copied().chain(end);
            assert!(all().all(|tick| (batch.from.0..batch.to.0).contains(&tick)), "what happens lies within the batch");
            assert!(ticks.last().zip(end).is_none_or(|(last, end)| *last <= end), "a level where none is known");
        }
        let count = u64::try_from(batch.len()).expect("a count of changes in memory");
        self.next = self.next.checked_add(count).expect("change numbers that end");
        self.mark = Some(batch.to.0);
        self.in_gap = false;
        self.holds = true;
        count
    }

    /// `count` items come, the first numbered `first`, with the ticks of the first and the last one.
    fn follow(&mut self, first: ItemNum, count: usize, ticks: Option<(i64, i64)>) -> u64 {
        assert_eq!(first.get(), self.next, "the first item of a batch");
        let count = u64::try_from(count).expect("a count of items in memory");
        assert_ne!(count, 0, "a batch of nothing");
        let (first_tick, last_tick) = ticks.expect("the first and the last of some items");
        assert!(self.last_tick.is_none_or(|t| t <= first_tick), "times go back");
        assert!(self.mark.is_none_or(|t| t <= first_tick), "an item before the mark");
        self.next = self.next.checked_add(count).expect("item numbers that end");
        self.last_tick = Some(last_tick);
        count
    }
}

/// The columns of `batch` agree with each other.
fn assert_events(batch: &EventBatch) {
    let items = &batch.items;
    let count = items.len();
    assert_eq!(items.ends.len(), count, "an end for each item");
    assert_eq!(items.flags.len(), count, "flags for each item");
    assert_eq!(items.lengths.len(), count, "a length for each item");
    assert!(items.relations.iter().all(|r| r.len() == count), "a relation value for each item");
    assert!(items.starts.is_sorted(), "starts in order");
    assert!(items.starts.iter().zip(&items.ends).all(|(s, e)| s <= e), "ends after their starts");
    let bytes: u64 = items.lengths.iter().map(|len| u64::from(*len)).sum();
    assert_eq!(Ok(items.payload.len()), usize::try_from(bytes), "the bytes of the payloads");
}

/// The samples of `batch`, which are whole.
fn samples(batch: &SampleBatch) -> usize {
    let lanes = batch
        .shape
        .lanes()
        .and_then(|n| usize::try_from(n).ok())
        .expect("the channels of a track that is taken");
    assert!(batch.values.len().is_multiple_of(lanes), "whole samples");
    batch.values.len() / lanes
}

/// What came of an input as a block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    /// The edits done.
    pub edits: usize,
    /// There is a block: ww_tape writes what the edits left, or the input is the block.
    pub written: bool,
    /// The items that came.
    pub items: u64,
    /// Why the block was refused, with every cause.
    pub refused: Option<String>,
}

/// Takes `input` as a block of a feed whose definitions are honest. A block that is taken goes into blocks again and comes out as
/// the same items.
///
/// # Panics
///
/// The items contradict each other or their track, change on the way through another feed, or an error has no text: what the
/// fuzz target looks for.
pub fn blocks(input: &[u8]) -> Blocks {
    let mut input = Bytes(input);
    let flags = input.byte().unwrap_or(0);
    let track = match (flags >> 1) & 3 {
        1 => IQ,
        2 => INSTANTS,
        3 => BANK,
        _ => EVENTS,
    };
    let mut seen = Blocks::default();
    let (first, block) = if flags & 1 != 0 {
        (0, Some(input.0.to_vec()))
    } else {
        let mut chunk = Chunk::honest(track, flags & 8 != 0);
        while let Some(edit) = Edit::read(&mut input) {
            chunk.edit(edit);
            seen.edits += 1;
        }
        (chunk.starts_at, chunk.write())
    };
    let Some(block) = block else { return seen };
    seen.written = true;
    match through(track, first, [block.as_slice()]) {
        Ok(news) => {
            seen.items = items_of(&news);
            assert_cut_again(track, first, &news);
        }
        Err(refused) => seen.refused = Some(refused),
    }
    seen
}

/// What a receiver of [SMALL] gives of `blocks` of `track`, whose first item is `first`, or why it refuses one.
fn through<'b>(track: u32, first: u64, blocks: impl IntoIterator<Item = &'b [u8]>) -> Result<Vec<News>, String> {
    let mut receiver = Receiver::new(SMALL);
    let run = RunId { record: [1; 16], nonce: 0 };
    let positions = receiver.begin_inputs(&[Input {
        track: TrackNum::new(track),
        run,
        first_item: ItemNum::new(first),
        by_module: false,
    }]);
    assert!(positions.is_empty(), "it holds nothing yet");
    let mut model = Model::default();
    model.start(track, first);
    for definition in definitions(&[track]) {
        for frame in define(&record(&definition)) {
            for news in receiver.take(frame).expect("an honest definition") {
                model.take(&news);
            }
        }
    }
    let mut all = Vec::new();
    for block in blocks {
        let next = model.held(TrackNum::new(track)).next;
        for frame in block_parts(track, next, block, place(SMALL.frame.get())) {
            for news in receiver.take(frame).map_err(|fault| said(&fault))? {
                model.take(&news);
                all.push(news);
            }
        }
    }
    Ok(all)
}

/// The items of `news`.
fn items_of(news: &[News]) -> u64 {
    let count = |news: &News| match news {
        News::Events(batch) => batch.items.len(),
        News::Samples(batch) => samples(batch),
        News::Levels(batch) => batch.len(),
        _ => 0,
    };
    news.iter().map(|news| u64::try_from(count(news)).expect("a count of items in memory")).sum()
}

/// `news`, one batch of `track`, is the same after it went into blocks and through another feed.
fn assert_cut_again(track: u32, first: u64, news: &[News]) {
    let form = form(track);
    let mut cutter = Cutter::new(CutLimits::of(&SMALL));
    let cut = match news {
        [News::Events(batch)] => {
            if track == INSTANTS {
                assert_eq!(batch.items.ends, batch.items.starts, "the ends of instants");
                assert!(batch.items.flags.iter().all(|f| *f == 0), "flags in a track without flags");
            }
            cutter.events(&form, batch.first_item, &batch.items)
        }
        [News::Samples(batch)] => cutter.values(&form, (batch.first_item, batch.grid), (&batch.values, &batch.flags), 0),
        [News::Levels(batch)] => cutter.levels(&form, batch.clone(), None),
        // a block of which parts are missing, or of a bank in which no time goes by
        [] => return,
        other => panic!("one block gave {other:?}"),
    };
    let cut = cut.unwrap_or_else(|error| panic!("items that were taken do not go into blocks: {}", said(&error)));
    let mut blocks = Vec::with_capacity(cut.len());
    for part in cut {
        match part {
            CutPart::Block(block) => blocks.push(block.bytes),
            // another encoder may pack one large item tighter
            CutPart::TooLarge { .. } => return,
        }
    }
    let again = through(track, first, blocks.iter().map(|block| &**block)).expect("blocks that were just cut");
    if track == BANK {
        // a change to the level that is there already is none, and goes into no block
        let did = Did::of(news);
        assert_eq!(Did::of(&again), did, "what the bank does after another feed");
        assert_eq!(items_of(&again), did.items(), "the count of its changes");
        return;
    }
    if again.len() == 1 {
        assert_eq!(again, news, "the items after another feed");
    }
    assert_eq!(items_of(&again), items_of(news), "the count of the items after another feed");
}

/// From when on a signal has a level, or why it is not known from there.
type Change = (i64, Result<LevelsBuf, LevelsGap>);

/// What a bank does: the levels at its start, and the changes of each signal.
#[derive(Debug, Default, PartialEq)]
struct Did {
    start: Vec<Option<LevelsBuf>>,
    changes: BTreeMap<u32, Vec<Change>>,
}

impl Did {
    /// What `news` say, batches that follow each other. What changes nothing is not in it.
    fn of(news: &[News]) -> Self {
        let mut did = Self::default();
        let mut now = Vec::new();
        for news in news {
            let News::Levels(batch) = news else {
                panic!("the track is a bank: {news:?}")
            };
            let mut room = LevelBuf::default();
            let signals = (0..).zip(batch.start.shape().signals());
            let start: Vec<_> = signals.map(|(signal, _)| batch.start.level(signal, &mut room).map(held)).collect();
            if did.start.is_empty() {
                did.start.clone_from(&start);
                now = start;
            } else {
                assert_eq!(start, now, "a batch starts with the levels at the end of the one before it");
            }
            for run in &batch.runs {
                let signal = usize::try_from(run.signal).expect("small");
                let now = now.get_mut(signal).expect("a signal of the bank");
                let changes = run.changes.changes();
                let levels = changes.iter().map(|(tick, level)| (tick, Ok(held(level))));
                for (tick, level) in levels.chain(run.gap.map(|(at, cause)| (at.0, Err(cause)))) {
                    let after = level.as_ref().ok().cloned();
                    if *now != after {
                        *now = after;
                        did.changes.entry(run.signal).or_default().push((tick, level));
                    }
                }
            }
        }
        did
    }

    /// The items that it takes.
    fn items(&self) -> u64 {
        let count = self.changes.values().flatten().filter(|(_, level)| level.is_ok()).count();
        u64::try_from(count).expect("a count of items in memory")
    }
}

fn held(level: Levels<'_>) -> LevelsBuf {
    let mut held = LevelsBuf::default();
    held.set(level);
    held
}

/// A change of a [Chunk].
#[derive(Debug, Clone, Copy)]
struct Edit {
    what: u8,
    column: u8,
    at: u16,
    value: u64,
}

impl Edit {
    fn read(input: &mut Bytes<'_>) -> Option<Self> {
        Some(Self {
            what: input.byte()?,
            column: input.byte()?,
            at: input.short()?,
            value: input.long()?,
        })
    }
}

/// A chunk to be written as a block, true or not.
#[derive(Debug, Clone)]
pub struct Chunk {
    /// Its head.
    pub head: ChunkHead,
    /// Its columns. The length in a spec is ignored: the bytes are as long as they are.
    pub columns: Vec<(ColumnSpec, Vec<u8>)>,
    /// The item at which the feed starts.
    pub starts_at: u64,
}

impl Chunk {
    /// The honest items of `track`. With `ends_and_flags` an events chunk has those, whatever the track says.
    pub fn honest(track: u32, ends_and_flags: bool) -> Self {
        if track == IQ {
            return Self::iq();
        }
        if track == BANK {
            return Self::levels();
        }
        Self::events(track, &honest_events(0..ITEMS), ends_and_flags || track == EVENTS)
    }

    /// `items` as a chunk of `track` whose payloads are packed.
    pub fn events(track: u32, items: &EventItems, ends_and_flags: bool) -> Self {
        let form = form(track);
        let ends = ends_and_flags.then_some(items.ends.as_slice());
        let flags = ends_and_flags.then_some(items.flags.as_slice());
        let times = EncodedTimes::encode(&items.starts, ends, flags).expect("items in order");
        let payloads = EncodedPayloads::encode_with(PayloadCodec::Named(Codec::LZ4), items.payloads()).expect("payloads that pack");
        let columns = times.columns().chain(payloads.columns()).map(|(spec, bytes)| (spec, bytes.to_vec())).collect();
        Self {
            head: times.head.chunk_head(form.id, form.number, ItemNum::ZERO),
            columns,
            starts_at: 0,
        }
    }

    /// The honest bank in one block, taken apart.
    fn levels() -> Self {
        let cut = Cutter::new(CutLimits::of(&SMALL)).levels(&form(BANK), honest_levels(), None);
        let cut = cut.expect("an honest bank goes into blocks");
        let [CutPart::Block(block)] = cut.as_slice() else {
            panic!("the honest bank is one block: {cut:?}")
        };
        let read = Block::read(&block.bytes).expect("a block that was just cut");
        let chunk = read.chunk().expect("a chunk of levels");
        let column = |column: Column<'_>| {
            let bytes = column.bytes.to_vec();
            (
                ColumnSpec {
                    kind: column.kind,
                    codec: column.codec,
                    param: column.param,
                    len: bytes.len(),
                },
                bytes,
            )
        };
        Self {
            head: chunk.head(),
            columns: chunk.columns().map(column).collect(),
            starts_at: 0,
        }
    }

    fn iq() -> Self {
        let form = form(IQ);
        let values = honest_samples(0..ITEMS);
        let shape = SampleShape::new(ElementDesc::of_scalar(Scalar::I16, 1), 2);
        let most = max_encoded_len(Codec::RAW, shape, values.len() / 2).expect("samples that have a raw form");
        let mut bytes = vec![0; most];
        let len = encode(Codec::RAW, shape, &values, &mut bytes).expect("samples that have a raw form");
        bytes.truncate(len);
        let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
        let last_tick = (ITEMS - 1).saturating_mul(PERIOD).cast_signed();
        let head = ChunkHead {
            kind: BlockKind::Series,
            track_id: form.id,
            track_number: form.number,
            first_item: ItemNum::ZERO,
            count: low(ITEMS),
            first_tick: 0,
            last_tick,
            latest_end: last_tick,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: Some(grid),
            tile: TileCoords::NONE,
            level: 0,
        };
        let spec = ColumnSpec {
            kind: ColumnKind::Samples,
            codec: Codec::RAW,
            param: 0,
            len: bytes.len(),
        };
        Self { head, columns: vec![(spec, bytes)], starts_at: 0 }
    }

    /// The honest samples as those numbered from `next` on, on a grid that starts at `tick`. None when the ticks or the numbers
    /// end before they do.
    fn samples_at(next: u64, tick: i64) -> Option<Self> {
        let mut chunk = Self::iq();
        let grid = SeriesGrid::start(next, tick, Magnitude::ONE);
        let head = &mut chunk.head;
        head.first_item = ItemNum::new(next);
        (head.first_tick, head.last_tick) = grid.chunk_ticks(period(), head.first_item, head.count).ok()?;
        head.latest_end = head.last_tick;
        head.grid = Some(grid);
        chunk.starts_at = next;
        Some(chunk)
    }

    /// Does `edit`. By number, first those of the head: 0 count, 1 first item (the feed starts there too when the column is not
    /// 0), 2 first tick, 3 last tick, 4 latest end, 5 track number, 6 time mode, 7 end mode, 8 and 9 item and tick of the grid,
    /// 10 level. Then those of a column: 11 codec, 12 kind, 13 param, 14 length, 15 four bytes at the place, 16 one byte there,
    /// 17 left out, 18 there twice.
    fn edit(&mut self, edit: Edit) {
        let Edit { what, column, at, value } = edit;
        let [byte, ..] = value.to_le_bytes();
        let head = &mut self.head;
        match what {
            0 => head.count = low(value),
            1 => {
                head.first_item = ItemNum::new(value);
                if column != 0 {
                    self.starts_at = value;
                }
            }
            2 => head.first_tick = value.cast_signed(),
            3 => head.last_tick = value.cast_signed(),
            4 => head.latest_end = value.cast_signed(),
            5 => head.track_number = TrackNum::try_new(low(value)).unwrap_or(head.track_number),
            6 => head.time_mode = byte,
            7 => head.end_mode = EndMode::from_u8(byte).unwrap_or(head.end_mode),
            8 | 9 => {
                if let Some(grid) = &mut head.grid {
                    if what == 8 {
                        grid.grid_index = value;
                    } else {
                        grid.grid_tick = value.cast_signed();
                    }
                }
            }
            10 => head.level = byte,
            _ => self.edit_column(edit, usize::from(at)),
        }
    }

    fn edit_column(&mut self, edit: Edit, at: usize) {
        let Some(index) = usize::from(edit.column).checked_rem(self.columns.len()) else {
            return;
        };
        let Some((spec, bytes)) = self.columns.get_mut(index) else { return };
        let value = edit.value.to_le_bytes();
        let [byte, second, ..] = value;
        match edit.what {
            11 => spec.codec = Codec(byte),
            12 => spec.kind = ColumnKind::from_u8(byte),
            13 => spec.param = u16::from_le_bytes([byte, second]),
            14 => bytes.resize(place(low(edit.value)).min(COLUMN_LEN_MAX), 0),
            15 | 16 => {
                let len = if edit.what == 15 { 4 } else { 1 };
                for (to, from) in bytes.iter_mut().skip(at).zip(value.iter().take(len)) {
                    *to = *from;
                }
            }
            17 => drop(self.columns.remove(index)),
            18 => {
                let twice = (*spec, bytes.clone());
                self.columns.push(twice);
            }
            _ => {}
        }
    }

    /// The block, its checksums right. None when ww_tape does not write such a chunk.
    pub fn write(&self) -> Option<Vec<u8>> {
        let columns: Vec<(ColumnSpec, &[u8])> = self
            .columns
            .iter()
            .map(|(spec, bytes)| (ColumnSpec { len: bytes.len(), ..*spec }, bytes.as_slice()))
            .collect();
        let specs: Vec<ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
        let len = chunk_len(&self.head, &specs, 0);
        if len > BLOCK_LEN_MAX {
            return None;
        }
        let mut block = vec![0; len];
        match write_chunk(&mut block, BlockId::new(SessionTag::writable(1), 0), &self.head, &columns, 0) {
            Ok(len) => {
                block.truncate(len);
                Some(block)
            }
            Err(error) => {
                said(&error);
                None
            }
        }
    }
}

/// The frames of an honest feed of [EVENTS] and [IQ], which go on at the items `next`.
///
/// They are the definitions (6 frames from the start),
/// a block of each track (4), a mark and a late count (2), another block of each (4), the ends (2), `Finish`. Each definition and
/// block comes in two parts.
pub fn honest(next: [u64; 2]) -> Vec<FrameOwned> {
    let mut frames: Vec<FrameOwned> = definitions(&[EVENTS, IQ]).iter().flat_map(|d| define(&record(d))).collect();
    let mut cutter = Cutter::new(CutLimits::of(&SMALL));
    for block in [0..BLOCK_ITEMS, BLOCK_ITEMS..ITEMS] {
        for (track, next) in [EVENTS, IQ].into_iter().zip(next) {
            let from = block.start.max(next);
            if from >= block.end {
                continue;
            }
            let (form, at) = (form(track), ItemNum::new(from));
            let cut = if track == IQ {
                cutter.samples(&form, (at, SeriesGrid::start(0, 0, Magnitude::ONE)), &honest_samples(from..block.end))
            } else {
                cutter.events(&form, at, &honest_events(from..block.end))
            };
            for part in cut.expect("honest items go into blocks") {
                let CutPart::Block(block) = part else {
                    panic!("an honest item is too large: {part:?}")
                };
                frames.extend(block_parts(track, block.first_item.get(), &block.bytes, block.bytes.len().div_ceil(2)));
            }
        }
        if block.start == 0 {
            let track = TrackNum::new(EVENTS);
            frames.push(FrameOwned::Mark(Mark { track, until: Tick(BLOCK_ITEMS.cast_signed() * STEP) }));
            frames.push(FrameOwned::Late(Late { track, items: 1 }));
        }
    }
    for (track, next) in [EVENTS, IQ].into_iter().zip(next) {
        frames.push(FrameOwned::End(EndOwned {
            track: TrackNum::new(track),
            items: ItemNum::new(next.max(ITEMS)),
            how: HowOwned::Finished,
        }));
    }
    frames.push(FrameOwned::Finish);
    frames
}

/// The honest events numbered `range`.
pub fn honest_events(range: Range<u64>) -> EventItems {
    let mut items = EventItems::default();
    for i in range {
        let start = i.cast_signed() * STEP;
        let payload = low(i).to_le_bytes().repeat(place(low(i % 7)));
        items.starts.push(start);
        items.ends.push(start + (i % 5).cast_signed());
        items.flags.push(low(i % 3));
        items.lengths.push(u32::try_from(payload.len()).expect("a short payload"));
        items.payload.extend(payload);
    }
    items
}

/// The honest samples numbered `range`, two numbers each.
pub fn honest_samples(range: Range<u64>) -> Vec<i16> {
    range.flat_map(|i| i16::try_from(i).map(|v| [v, -v]).expect("an honest sample")).collect()
}

/// The clock and the honest definitions of `tracks`.
pub fn definitions(tracks: &[u32]) -> Vec<DescribeOwned> {
    let host = clock(1, ClockOrigin::Boot);
    std::iter::once(host)
        .chain(tracks.iter().map(|track| DescribeOwned::Track(track_def(*track))))
        .collect()
}

/// Clock `number` of 1 GHz.
pub fn clock(number: u32, origin: ClockOrigin) -> DescribeOwned {
    DescribeOwned::Clock(ClockDefOwned {
        number: ClockNum::new(number),
        key: ClockKey::new(number.into()),
        rate: Rate::new(Magnitude::pow10(9)),
        resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
        origin,
        label: String::new(),
        owner: [0; 32],
    })
}

/// The definition of `track`: [IQ], [EVENTS], [BANK], and instants without flags for any other.
pub fn track_def(track: u32) -> TrackDefOwned {
    let (scalar, kind) = match track {
        IQ => {
            let grid = GridDefOwned {
                channels: UNib32(2),
                period: period(),
                scale: Magnitude::ONE,
                summaries: None,
                media: None,
                axes: vec![],
            };
            (Scalar::I16, TrackKindOwned::Series(grid))
        }
        EVENTS => (Scalar::U8, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true })),
        _ => (Scalar::U8, TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false })),
    };
    let (items, kind) = if track == BANK {
        (ItemsOwned::RawBytes, TrackKindOwned::Levels(bank_def()))
    } else {
        (ItemsOwned::Numbers { element: ElementDesc::of_scalar(scalar, 1), unit: None }, kind)
    };
    let name = format!("track-{track}");
    TrackDefOwned {
        number: TrackNum::new(track),
        key: track_key(0xfeed, &[Segment::Name(&name)]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: name,
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

fn period() -> Ratio64 {
    Ratio64::new(PERIOD, 1).expect("a period")
}

/// The form of the blocks of `track`.
pub fn form(track: u32) -> TrackForm {
    TrackForm::read(&record(&DescribeOwned::Track(track_def(track)))).expect("a track that a feed carries")
}

/// `definition` as a tape holds it.
pub fn record(definition: &DescribeOwned) -> Vec<u8> {
    definition.to_ww_bytes_owned().expect("a definition has a wire form")
}

/// The definition `record` in two parts.
pub fn define(record: &[u8]) -> Vec<FrameOwned> {
    let len = Fixed::new(u32::try_from(record.len()).expect("a short definition"));
    let part = |(at, bytes)| FrameOwned::Define(DefinePartOwned { at, len, bytes });
    parts(record, record.len().div_ceil(2)).into_iter().map(part).collect()
}

/// `block` of `track` in parts of `most` bytes, whatever is in it.
pub fn block_parts(track: u32, first_item: u64, block: &[u8], most: usize) -> Vec<FrameOwned> {
    let len = Fixed::new(u32::try_from(block.len()).expect("a block of 32 bits"));
    let (track, first_item) = (TrackNum::new(track), ItemNum::new(first_item));
    let part = |(at, bytes)| FrameOwned::Block(BlockPartOwned { track, first_item, at, len, bytes });
    parts(block, most).into_iter().map(part).collect()
}

/// `bytes` in parts of `most`, each with its place. No bytes are one part of none.
fn parts(bytes: &[u8], most: usize) -> Vec<(exact_units::Bytes<u32>, Vec<u8>)> {
    if bytes.is_empty() {
        return vec![(Fixed::new(0), vec![])];
    }
    let mut at = 0_u32;
    let mut all = Vec::new();
    for part in bytes.chunks(most.max(1)) {
        all.push((Fixed::new(at), part.to_vec()));
        at = u32::try_from(part.len())
            .ok()
            .and_then(|len| at.checked_add(len))
            .expect("bytes of a frame, 32 bits");
    }
    all
}

/// `error` with every cause.
///
/// # Panics
///
/// One of them has no text.
pub fn said(error: &dyn Error) -> String {
    let mut text = error.to_string();
    assert!(!text.is_empty(), "{error:?} says nothing");
    let mut cause = error.source();
    while let Some(error) = cause {
        let more = error.to_string();
        assert!(!more.is_empty(), "{error:?} says nothing");
        text.push_str(": ");
        text.push_str(&more);
        cause = error.source();
    }
    text
}

/// Whether `text` is `pattern`, where each `#` stands for a number.
pub fn says(text: &str, pattern: &str) -> bool {
    let mut pieces = pattern.split('#');
    let Some(mut rest) = pieces.next().and_then(|first| text.strip_prefix(first)) else {
        return false;
    };
    for piece in pieces {
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() == rest.len() {
            return false;
        }
        let Some(after) = after.strip_prefix(piece) else { return false };
        rest = after;
    }
    rest.is_empty()
}

/// What `module_feed_hostile` does wrong in an attach. The caller asks for it with the run of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedLie {
    /// It sends the frames of the lie with this place in [FRAME_LIES].
    Frames(u64),
    /// Its output stops after one honest frame and does not end.
    Stops,
    /// Its output ends after the definitions.
    Closes,
    /// It says it took a frame that was never sent.
    CountAbove,
    /// It says it took two frames, once they came, then one.
    CountBack,
    /// Between honest counts it sends counts of other attaches. Its frames are the honest ones from the first item, wherever
    /// the caller goes on.
    OtherCounts,
    /// Its first count is of another attach.
    OtherStart,
    /// Its first count is of this attach and not 0.
    LateStart,
    /// Its first attach sends the honest frames. One that goes on sends [defined_otherwise].
    DefinesAnew,
    /// Its answer names a track twice.
    TrackTwice,
    /// Its answer names more tracks than there may be.
    TracksTooMany,
    /// It refuses with [MISLEADING] and a text far too long.
    Misleading,
    /// Its answer goes on with an input in another run than the one attached.
    PositionOfAnotherRun,
    /// Its answer goes on with an input before the first item attached.
    PositionTooEarly,
    /// Its answer goes on with a track that was not attached.
    PositionNotAttached,
    /// Its answer goes on with an input past every item there is.
    PositionPast,
    /// Every limit of its answer is this number.
    Limits(u32),
}

/// Turns the text after it around where it is shown.
pub const MISLEADING: char = '\u{202e}';
/// The value that has `ping` of `module_feed_hostile` write large frames of the output until the host closes the link. It
/// goes on after the frame of [FeedLie::Stops].
pub const FLOOD: u32 = 0xf100_d000;
/// The same with the smallest frames.
pub const FLOOD_SMALL: u32 = 0xf100_d001;
/// The same with counts of the frames taken, in place of frames.
pub const FLOOD_COUNTS: u32 = 0xf100_d002;
/// The value that has `ping` write one item of the output that is no frame, after the frame of [FeedLie::Stops].
pub const NO_FRAME: u32 = 0xf100_d003;
/// The same for an item of the counts that is no count, after the first one.
pub const NO_COUNT: u32 = 0xf100_d004;

impl FeedLie {
    /// The lies that are not in frames.
    const OTHERS: [Self; 18] = [
        Self::Stops,
        Self::Closes,
        Self::CountAbove,
        Self::CountBack,
        Self::OtherCounts,
        Self::OtherStart,
        Self::LateStart,
        Self::DefinesAnew,
        Self::TrackTwice,
        Self::TracksTooMany,
        Self::Misleading,
        Self::PositionOfAnotherRun,
        Self::PositionTooEarly,
        Self::PositionNotAttached,
        Self::PositionPast,
        Self::Limits(0),
        Self::Limits(1),
        Self::Limits(u32::MAX),
    ];

    /// The run of the output that asks for it.
    pub fn output(self) -> RunId {
        if let Self::Frames(nonce) = self {
            return RunId { record: [0; 16], nonce };
        }
        let place = Self::OTHERS.iter().position(|lie| *lie == self).expect("each lie is in the list");
        RunId {
            record: [1; 16],
            nonce: u64::try_from(place).expect("a short list"),
        }
    }

    /// What `output` asks for.
    pub fn of(output: RunId) -> Option<Self> {
        if output.record == [0; 16] {
            return Some(Self::Frames(output.nonce));
        }
        Self::OTHERS.get(usize::try_from(output.nonce).ok()?).copied()
    }
}

/// A lie in the frames of a feed whose limits are [SMALL].
#[derive(Debug, Clone, Copy)]
pub struct FrameLie {
    /// What is wrong.
    pub name: &'static str,
    /// What the refusal [says], whole.
    pub refusal: &'static str,
    /// The frames of the feed: the last one is refused, and every one before it is taken.
    pub frames: fn() -> Vec<FrameOwned>,
}

/// A lie in every field of a frame, and in the order of the frames.
pub const FRAME_LIES: &[FrameLie] = &[
    FrameLie {
        name: "a definition that does not begin at its first byte",
        refusal: "byte 1 came, byte 0 was next",
        frames: || changed_definition(0, |part| part.at = Fixed::new(1)),
    },
    FrameLie {
        name: "the length of a definition",
        refusal: "a bad frame: definition: 4294967295, at most 4096",
        frames: || changed_definition(0, |part| part.len = Fixed::new(u32::MAX)),
    },
    FrameLie {
        name: "a clock that is linked to itself",
        refusal: "a bad definition: epoch clock 2: no epoch link (an exact offset map from it to the previous epoch's clock)",
        frames: || {
            let own = ClockNum::new(2);
            let link = ClockMapOwned { from: own, to: own, segments: vec![MapSegment::offset(0, 5)] };
            after(DEFINED, define_all(&[clock(2, ClockOrigin::Epoch), DescribeOwned::Map(link)]))
        },
    },
    FrameLie {
        name: "another definition of a track",
        refusal: "track 1: defined again, and otherwise",
        frames: || after(DEFINED, define_all(&[otherwise()])),
    },
    FrameLie {
        name: "more tracks than allowed",
        refusal: "track 5: tracks: more than 4 held",
        frames: || define_all(&definitions(&[1, 2, 3, 4, 5])),
    },
    FrameLie {
        name: "a block of a track that nobody defined",
        refusal: "track 9 item 0: the track is not attached or not defined",
        frames: || changed_block(DEFINED, |part| part.track = TrackNum::new(9)),
    },
    FrameLie {
        name: "a block past the next item",
        refusal: "track 1 item 32: item 33 came, item 32 was next",
        frames: || changed_block(SECOND_BLOCK, |part| part.first_item = ItemNum::new(BLOCK_ITEMS + 1)),
    },
    FrameLie {
        name: "a block with the last item number",
        refusal: "track 1 item 0: item 18446744073709551615 came, item 0 was next",
        frames: || changed_block(DEFINED, |part| part.first_item = ItemNum::new(u64::MAX)),
    },
    FrameLie {
        name: "a part of a block again",
        refusal: "track 1 item 0: byte 0 came, byte # was next",
        frames: || after(DEFINED + 1, first_block().into_iter().take(1)),
    },
    FrameLie {
        name: "a part of a block over the one before",
        refusal: "track 1 item 0: byte # came, byte # was next",
        frames: || changed_block(DEFINED + 1, |part| part.at = Fixed::new(part.at.get() - 1)),
    },
    FrameLie {
        name: "a part of a block past its length",
        refusal: "track 1 item 0: a bad frame: block: bytes past its length",
        frames: || changed_block(DEFINED + 1, |part| part.at = Fixed::new(u32::MAX)),
    },
    FrameLie {
        name: "the length of a block",
        refusal: "track 1 item 0: a bad frame: block: 4294967295, at most 65536",
        frames: || changed_block(DEFINED, |part| part.len = Fixed::new(u32::MAX)),
    },
    FrameLie {
        name: "another length of a block that has begun",
        refusal: "track 1 item 0: it contradicts the length its first part said",
        frames: || changed_block(DEFINED + 1, |part| part.len = Fixed::new(part.len.get() + 1)),
    },
    FrameLie {
        name: "a part of nothing",
        refusal: "track 1 item 0: a bad frame: frame: empty",
        frames: || changed_block(DEFINED, |part| part.bytes.clear()),
    },
    FrameLie {
        name: "the bytes of a block",
        refusal: "track 1 item 0: a bad block: the block CRC doesn't match",
        frames: || changed_block(DEFINED + 1, |part| part.bytes.iter_mut().for_each(|byte| *byte ^= 0x55)),
    },
    FrameLie {
        name: "a block that unpacks to far more than it may",
        refusal: "track 1 item 0: a bad frame: block: 1048600, at most 262144",
        frames: || {
            let mut items = honest_events(0..1);
            items.payload = vec![0; 1 << 20];
            items.lengths = vec![1 << 20];
            after(DEFINED, chunk_parts(EVENTS, &Chunk::events(EVENTS, &items, true)))
        },
    },
    FrameLie {
        name: "samples that go on past the last tick",
        refusal: "track 2 item 0: the time grid of the samples: sample 63: tick past i64",
        frames: || {
            let mut chunk = Chunk::honest(IQ, false);
            chunk.head.grid.as_mut().expect("samples have a grid").grid_tick = i64::MAX;
            chunk.head.first_tick = i64::MAX;
            chunk.head.last_tick = i64::MAX;
            chunk.head.latest_end = i64::MAX;
            after(DEFINED, chunk_parts(IQ, &chunk))
        },
    },
    FrameLie {
        name: "blocks that never end on every track",
        refusal: "track 1 item 0: block: more than 98304 held",
        frames: endless_blocks,
    },
    FrameLie {
        name: "a gap past the last item number",
        refusal: "track 1 item 18446744073709551615: a bad frame: track 1: item numbers past the last one",
        frames: || after(DEFINED, [lie_gap(0, u64::MAX), lie_gap(u64::MAX, 1)]),
    },
    FrameLie {
        name: "a gap of nothing",
        refusal: "track 1 item 0: a bad frame: gap: empty",
        frames: || after(DEFINED, [lie_gap(0, 0)]),
    },
    FrameLie {
        name: "a mark that goes back",
        refusal: "track 1 item 32: times go back",
        frames: || after(SECOND_BLOCK, [lie_mark(BLOCK_ITEMS.cast_signed() * STEP - 1)]),
    },
    FrameLie {
        name: "items before a mark at the last tick",
        refusal: "track 1 item 0: times go back",
        frames: || after(DEFINED, std::iter::once(lie_mark(i64::MAX)).chain(first_block())),
    },
    FrameLie {
        name: "a late count that goes back",
        refusal: "track 1 item 32: late count 0 came, late count 1 was next",
        frames: || after(SECOND_BLOCK, [lie_late(0)]),
    },
    FrameLie {
        name: "an end with a wrong count",
        refusal: "track 1 item 64: item 63 came, item 64 was next",
        frames: || after(ENDS, [lie_end(ITEMS - 1, HowOwned::Finished)]),
    },
    FrameLie {
        name: "an end with a reason far too long",
        refusal: "track 1 item 64: a bad frame: reason: 5000, at most 300",
        frames: || after(ENDS, [lie_end(ITEMS, HowOwned::Failed("x".repeat(5000)))]),
    },
    FrameLie {
        name: "a frame of a track that ended",
        refusal: "track 1 item 64: it comes after the end",
        frames: || after(ENDS, [lie_end(ITEMS, HowOwned::Finished), lie_late(2)]),
    },
    FrameLie {
        name: "the end of the feed before the ends of its tracks",
        refusal: "track 1 item 64: it contradicts the end of every track",
        frames: || after(ENDS, [FrameOwned::Finish]),
    },
    FrameLie {
        name: "a frame after the end of the feed",
        refusal: "it comes after the end",
        frames: || honest([0, 0]).into_iter().chain([lie_mark(i64::MAX)]).collect(),
    },
    FrameLie {
        name: "another definition of a clock",
        refusal: "defined again, and otherwise",
        frames: || after(DEFINED, define_all(&[clock(1, ClockOrigin::Epoch)])),
    },
    FrameLie {
        name: "a schema whose bytes do not have its hash",
        refusal: "a bad definition: a schema whose hash isn't BLAKE3 of its bytes, or whose media type isn't valid",
        frames: || {
            let schema = SchemaOwned {
                hash: vec![0; 32],
                media_type: "application/schema+json".to_owned(),
                bytes: b"{}".to_vec(),
            };
            after(DEFINED, define_all(&[DescribeOwned::Schema(schema)]))
        },
    },
    FrameLie {
        name: "a bundle with other bytes under the same hash",
        refusal: "defined again, and otherwise",
        frames: || {
            let hash = ww_self::signature::api_hash(&[1]).to_vec();
            let bundle = |byte| DescribeOwned::Bundle { hash: hash.clone(), bytes: vec![byte] };
            after(DEFINED, define_all(&[bundle(1), bundle(2)]))
        },
    },
    FrameLie {
        name: "a gap of a track that nobody defined",
        refusal: "track 9 item 0: the track is not attached or not defined",
        frames: || after(DEFINED, [made_up(0, 9, 0, 1)]),
    },
    FrameLie {
        name: "a mark of a track that nobody defined",
        refusal: "track 9: the track is not attached or not defined",
        frames: || after(DEFINED, [made_up(1, 9, 0, 0)]),
    },
    FrameLie {
        name: "a late count of a track that nobody defined",
        refusal: "track 9: the track is not attached or not defined",
        frames: || after(DEFINED, [made_up(2, 9, 0, 0)]),
    },
    FrameLie {
        name: "an end of a track that nobody defined",
        refusal: "track 9 item 0: the track is not attached or not defined",
        frames: || after(DEFINED, [made_up(3, 9, 0, 0)]),
    },
    FrameLie {
        name: "a gap past the next item",
        refusal: "track 1 item 0: item 5 came, item 0 was next",
        frames: || after(DEFINED, [lie_gap(5, 1)]),
    },
    FrameLie {
        name: "a gap over items that came",
        refusal: "track 1 item 32: item 0 came, item 32 was next",
        frames: || after(SECOND_BLOCK, [lie_gap(0, 1)]),
    },
    FrameLie {
        name: "a gap of no known cause",
        refusal: "track 1 item 0: a bad frame: gap: of an unknown kind",
        frames: || {
            let (track, first_item) = (TrackNum::new(EVENTS), ItemNum::ZERO);
            let cause = GapCause::Unknown(77);
            after(DEFINED, [FrameOwned::Gap(Gap { track, first_item, items: 1, cause })])
        },
    },
    FrameLie {
        name: "an end of no known kind",
        refusal: "track 1 item 64: a bad frame: end: of an unknown kind",
        frames: || after(ENDS, [lie_end(ITEMS, HowOwned::Unknown(77))]),
    },
    FrameLie {
        name: "a frame of no known kind",
        refusal: "a bad frame: frame: of an unknown kind",
        frames: || after(DEFINED, [FrameOwned::Unknown(77)]),
    },
];

/// The honest frames that define: the first block comes after them.
const DEFINED: usize = 6;
/// The honest frames before the second block of [EVENTS]: a block of each track, the mark and the late count.
const SECOND_BLOCK: usize = 12;
/// The honest frames before the ends.
const ENDS: usize = 16;
/// The parts of [endless_blocks] until one is over what may be held: 24 of [LIE_PART_LEN] fill it.
const ENDLESS_PARTS: usize = 25;
/// The bytes of a part of a lie, within the limits.
const LIE_PART_LEN: usize = 4 << 10;

/// The first `count` honest frames, then `lies`.
fn after(count: usize, lies: impl IntoIterator<Item = FrameOwned>) -> Vec<FrameOwned> {
    honest([0, 0]).into_iter().take(count).chain(lies).collect()
}

/// The honest frames up to the one at `place`, which `lie` changed.
fn changed_definition(place: usize, lie: impl FnOnce(&mut DefinePartOwned)) -> Vec<FrameOwned> {
    let mut frames = after(place + 1, []);
    let Some(FrameOwned::Define(part)) = frames.last_mut() else {
        panic!("frame {place} is no definition")
    };
    lie(part);
    frames
}

/// The honest frames up to the one at `place`, which `lie` changed.
fn changed_block(place: usize, lie: impl FnOnce(&mut BlockPartOwned)) -> Vec<FrameOwned> {
    let mut frames = after(place + 1, []);
    let Some(FrameOwned::Block(part)) = frames.last_mut() else {
        panic!("frame {place} is no block")
    };
    lie(part);
    frames
}

/// The two parts of the first block of [EVENTS].
fn first_block() -> Vec<FrameOwned> {
    honest([0, 0]).into_iter().skip(DEFINED).take(2).collect()
}

fn define_all(definitions: &[DescribeOwned]) -> Vec<FrameOwned> {
    definitions.iter().flat_map(|definition| define(&record(definition))).collect()
}

/// The parts of `chunk` as the first block of `track`.
fn chunk_parts(track: u32, chunk: &Chunk) -> Vec<FrameOwned> {
    block_parts(track, 0, &chunk.write().expect("ww_tape writes the lie"), LIE_PART_LEN)
}

/// The track [EVENTS] as one of instants.
fn otherwise() -> DescribeOwned {
    let mut other = track_def(INSTANTS);
    other.number = TrackNum::new(EVENTS);
    DescribeOwned::Track(other)
}

/// The definitions of a feed that goes on, in which [EVENTS] is another track than before.
pub fn defined_otherwise() -> Vec<FrameOwned> {
    define_all(&[clock(1, ClockOrigin::Boot), otherwise()])
}

/// Blocks of as many tracks as allowed, a part of each in turn, up to the first that is too much.
fn endless_blocks() -> Vec<FrameOwned> {
    let tracks = [1, 2, 3, 4];
    let whole = vec![0; place(SMALL.block.get())];
    let blocks = tracks.map(|track| block_parts(track, 0, &whole, LIE_PART_LEN));
    let mut parts: Vec<(u32, FrameOwned)> = blocks.into_iter().flat_map(|parts| (0_u32..).zip(parts)).collect();
    // stable: the tracks stay in order within a round
    parts.sort_by_key(|(round, _)| *round);
    let mut frames = define_all(&definitions(&tracks));
    frames.extend(parts.into_iter().map(|(_, part)| part).take(ENDLESS_PARTS));
    frames
}

fn lie_gap(first_item: u64, items: u64) -> FrameOwned {
    let (track, first_item) = (TrackNum::new(EVENTS), ItemNum::new(first_item));
    FrameOwned::Gap(Gap { track, first_item, items, cause: GapCause::Damaged })
}

fn lie_mark(until: i64) -> FrameOwned {
    FrameOwned::Mark(Mark { track: TrackNum::new(EVENTS), until: Tick(until) })
}

fn lie_late(items: u64) -> FrameOwned {
    FrameOwned::Late(Late { track: TrackNum::new(EVENTS), items })
}

fn lie_end(items: u64, how: HowOwned) -> FrameOwned {
    FrameOwned::End(EndOwned { track: TrackNum::new(EVENTS), items: ItemNum::new(items), how })
}

/// The low 32 bits of `value`.
fn low(value: u64) -> u32 {
    let [a, b, c, d, ..] = value.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

/// `n` as a place in memory.
fn place(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// What is left of an input.
struct Bytes<'i>(&'i [u8]);

impl<'i> Bytes<'i> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*first)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take().map(|[byte]| byte)
    }

    fn short(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    fn long(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }

    /// The next `len` bytes, or as many as there are.
    fn some(&mut self, len: usize) -> &'i [u8] {
        let (some, rest) = self.0.split_at(self.0.len().min(len));
        self.0 = rest;
        some
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The samples from item `next` on, which start at `tick`, as a receiver of nothing before them gives them.
    fn samples_from(next: u64, tick: i64) -> News {
        let block = Chunk::samples_at(next, tick).and_then(|chunk| chunk.write()).expect("a block of samples");
        let mut news = through(IQ, next, [block.as_slice()]).expect("samples by themselves");
        assert_eq!(news.len(), 1, "one batch: {news:?}");
        news.remove(0)
    }

    fn model_of(track: u32) -> Model {
        let mut model = Model::default();
        model.take(&News::Define(Box::new(DescribeOwned::Track(track_def(track)))));
        model
    }

    #[test]
    #[should_panic(expected = "times go back")]
    fn the_model_sees_samples_over_those_before() {
        let mut model = model_of(IQ);
        model.take(&samples_from(0, 0));
        // after the first of them and before the last, tick 504
        model.take(&samples_from(ITEMS, 100));
    }

    #[test]
    #[should_panic(expected = "news of track 1 after its end")]
    fn the_model_sees_news_after_an_end() {
        let mut model = model_of(EVENTS);
        let track = TrackNum::new(EVENTS);
        model.take(&News::End(EndOwned { track, items: ItemNum::ZERO, how: HowOwned::Finished }));
        model.take(&News::Late(Late { track, items: 1 }));
    }

    #[test]
    fn a_pattern_is_the_whole_text() {
        assert!(says("byte 0 came, byte 512 was next", "byte 0 came, byte # was next"), "a number for the mark");
        for text in [
            "byte 0 came, byte  was next",
            "byte 0 came, byte 5 was next: more",
            "a byte 0 came, byte 5 was next",
            "",
        ] {
            assert!(!says(text, "byte 0 came, byte # was next"), "{text}");
        }
        assert!(says("at most 3", "at most #"), "a number at the end");
        assert!(!says("at most", "at most #"), "no number");
    }
}
