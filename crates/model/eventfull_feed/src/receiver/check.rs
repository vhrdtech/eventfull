//! A whole block into items, every rule of its track checked.

use std::error::Error;
use std::sync::Arc;

use eventfull_feed_api::{Limits, Part};
use eventfull_time::Tick;
use ww_tape::levels::{Directory, LEVELS_CHANGES_MAX, LevelsChunk, StretchBuf, StretchEntry};
use ww_tape::payloads::Payloads;
use ww_tape::times::{EventTimes, RelationColumn, StoredRelations};
use ww_tape::{
    Block, Checked, Chunk, ChunkHead, Codec, ColumnKind, Definitions, DescribeError, EndMode, ItemNum, Ratio64, SampleShape, Samples,
    SeriesError, SeriesGrid, TileCoords,
};

use super::assemble::{size, wide};
use crate::batch::{EventBatch, EventItems, News, SampleBatch};
use crate::error::Wrong;
use crate::flags::SampleFlags;
use crate::form::{TrackForm, TrackShape};
use crate::levels::{BankLevels, LevelsBatch, LevelsRun, cause_of, change_size, frame_size, levels_of};
use crate::values::SampleValues;

/// The items of a block, and the start of its last one.
pub(crate) struct Items {
    pub news: News,
    pub next_item: ItemNum,
    pub last_tick: i64,
}

/// What a block must follow on.
pub(super) struct Follows {
    pub first_item: ItemNum,
    /// The last item starts here; None before the first
    pub last_tick: Option<i64>,
    /// Every item before this time has come
    pub mark: Option<i64>,
    /// The grid of the last samples; None before the first
    pub grid: Option<SeriesGrid>,
}

/// The items of block `bytes` of the track of `form`, which follows on `follows`.
pub(super) fn block(bytes: &[u8], form: &TrackForm, definitions: &Definitions, follows: &Follows, limits: &Limits) -> Result<Items, Wrong> {
    let block = whole(bytes)?;
    let chunk = block.chunk().ok_or(Wrong::Mismatch("a chunk of items"))?;
    let head = chunk.head();
    definitions.check_chunk_head(&head).map_err(contradiction)?;
    if head.track_number != form.number {
        return Err(Wrong::Mismatch("the track of its frame"));
    }
    if head.first_item != follows.first_item {
        return Err(Wrong::Mismatch("the first item of its frame"));
    }
    in_order(&head, form, follows)?;
    items(&chunk, form, limits)
}

/// What a bank does in block `bytes` of the track of `form`, whose first change is `first_item` in the feed.
pub(super) fn levels_block(
    bytes: &[u8],
    form: &TrackForm,
    definitions: &Definitions,
    first_item: ItemNum,
    limits: &Limits,
) -> Result<LevelsBatch, Wrong> {
    let block = whole(bytes)?;
    let chunk = block.chunk().ok_or(Wrong::Mismatch("a chunk of levels"))?;
    let head = chunk.head();
    definitions.check_chunk_head(&head).map_err(contradiction)?;
    if head.track_number != form.number {
        return Err(Wrong::Mismatch("the track of its frame"));
    }
    levels(&chunk, form, first_item, limits)
}

/// What a bank does in `chunk`, of the track of `form`, whose first change is `first_item`. A stretch that is damaged is a gap of
/// its signal.
pub(crate) fn levels(chunk: &Chunk<'_>, form: &TrackForm, first_item: ItemNum, limits: &Limits) -> Result<LevelsBatch, Wrong> {
    let TrackShape::Levels(shape) = &form.shape else {
        return Err(Wrong::Mismatch("the kind of its track"));
    };
    let head = chunk.head();
    if head.level != 0 || head.tile != TileCoords::NONE {
        return Err(Wrong::Mismatch("a chunk of levels"));
    }
    if head.latest_end < head.first_tick {
        return Err(Wrong::Order);
    }
    // the directory takes memory before it says what the stretches take
    let directory = plain_len(chunk, ColumnKind::LEVEL_DIRECTORY)? / STRETCH_LEN_MIN * size_of::<StretchEntry>();
    unpacked_within(frame_size(shape).saturating_add(directory), limits)?;
    let read = LevelsChunk::read(*chunk, shape).map_err(content)?;
    unpacked_within(unpacked_levels(read.directory(), form), limits)?;
    let mut runs: Vec<LevelsRun> = Vec::new();
    let mut stretch = StretchBuf::default();
    for entry in read.directory().entries() {
        let signal = shape.signal(entry.signal).ok_or(Wrong::Mismatch("a signal of its bank"))?;
        let words = signal.width.words();
        if runs.last().is_none_or(|run| run.signal != entry.signal || run.gap.is_some()) {
            runs.push(LevelsRun::new(entry.signal, words));
        }
        let Some(run) = runs.last_mut() else { continue };
        if entry.is_gap() {
            run.gap = Some((Tick(entry.first), cause_of(entry.cause)));
            continue;
        }
        match read.changes(entry, &mut stretch) {
            Ok(()) => {}
            Err(ww_tape::levels::LevelsReadError::Damaged(_)) => {
                run.gap = Some((Tick(entry.first), eventfull_signal::GapCause::Damaged));
                continue;
            }
            Err(e) => return Err(content(e)),
        }
        for (i, tick) in stretch.ticks().iter().enumerate() {
            let level = stretch.levels().part(i, 1, words).ok_or(Wrong::Mismatch("a level for each change"))?;
            run.changes.push(*tick, levels_of(level));
        }
    }
    Ok(LevelsBatch {
        track: form.number,
        first_item,
        from: Tick(head.first_tick),
        to: Tick(head.latest_end),
        start: BankLevels::of(Arc::clone(shape), Arc::new(read.frame().clone())),
        runs,
    })
}

/// The fewest bytes of a stretch in the directory of a levels chunk: six numbers.
const STRETCH_LEN_MIN: usize = 6;

/// The bytes of the column `kind` of `chunk` once unpacked.
fn plain_len(chunk: &Chunk<'_>, kind: ColumnKind) -> Result<usize, Wrong> {
    let column = chunk.find(kind, 0).ok_or(Wrong::Mismatch("the columns of a chunk of levels"))?;
    match column.codec {
        Codec::LZ4 => ww_tape::lz4::lz4_decoded_len(column.bytes).map_err(content),
        _ => Ok(column.bytes.len()),
    }
}

/// The bytes that the levels and the changes of `directory` take unpacked, of a bank of `form`.
pub(crate) fn unpacked_levels(directory: &Directory, form: &TrackForm) -> usize {
    let TrackShape::Levels(shape) = &form.shape else { return 0 };
    let size = |e: &StretchEntry| {
        let changes = usize::try_from(e.changes.min(LEVELS_CHANGES_MAX)).unwrap_or(usize::MAX);
        shape.signal(e.signal).map_or(0, change_size).saturating_mul(changes)
    };
    directory.entries().iter().map(size).fold(frame_size(shape), usize::saturating_add)
}

/// What a head that the definitions refuse gets wrong: the definition itself is good.
fn contradiction(error: DescribeError) -> Wrong {
    match error {
        DescribeError::Kind { error, .. } => Wrong::Grid(error),
        DescribeError::WrongKind { .. } | DescribeError::StateChunk { .. } => Wrong::Mismatch("the kind of its track"),
        other => Wrong::Definition(Box::new(other)),
    }
}

/// Whether the times of `head` follow on: not before the last item or the mark, and samples on the grid of those before
/// or on a new one after a gap in time.
///
/// A relation that never decreases is checked within each block only: it can start again in a later one. A tape may hold
/// a break of it, marked in one of its chunks, and a chunk that is cut or lost takes the mark with it: a check over blocks
/// would refuse a run that the store took.
fn in_order(head: &ChunkHead, form: &TrackForm, follows: &Follows) -> Result<(), Wrong> {
    let early = |t: i64| head.first_tick < t;
    if follows.mark.is_some_and(early) || follows.last_tick.is_some_and(early) {
        return Err(Wrong::Order);
    }
    let TrackShape::Series { period, .. } = &form.shape else {
        return Ok(());
    };
    let grid = SeriesGrid::of_chunk(head, *period).map_err(Wrong::Grid)?;
    let (Some(before), Some(last_tick)) = (follows.grid, follows.last_tick) else {
        return Ok(());
    };
    if grid.same_grid(&before) || ww_tape::series::is_gap(*period, last_tick, head.first_tick) {
        return Ok(());
    }
    Err(Wrong::Grid(SeriesError::GridTooClose { first_item: head.first_item }))
}

/// Block `bytes`, its checksums good.
pub(crate) fn whole(bytes: &[u8]) -> Result<Block<'_>, Wrong> {
    let block = Block::read(bytes).map_err(Wrong::Block)?;
    if block.len() != bytes.len() {
        return Err(Wrong::Mismatch("its length"));
    }
    if block.checked() != Checked::Verified {
        return Err(Wrong::Mismatch("its checksum"));
    }
    Ok(block)
}

/// The items of `chunk`, of the track of `form`.
pub(crate) fn items(chunk: &Chunk<'_>, form: &TrackForm, limits: &Limits) -> Result<Items, Wrong> {
    let head = chunk.head();
    if head.level != 0 || head.tile != TileCoords::NONE {
        return Err(Wrong::Mismatch("a chunk of items"));
    }
    if head.count == 0 {
        return Err(Wrong::Mismatch("a chunk with items"));
    }
    let next_item = head.first_item.checked_add(u64::from(head.count)).ok_or(Wrong::Mismatch("the last item number"))?;
    unpacked_within(unpacked(chunk, form)?, limits)?;
    let news = match &form.shape {
        TrackShape::Events { .. } => News::Events(EventBatch {
            track: form.number,
            first_item: head.first_item,
            items: events(chunk, &form.shape)?,
        }),
        TrackShape::Series { shape, period } => News::Samples(samples(chunk, form, (*shape, *period))?),
        TrackShape::Levels(_) => return Err(Wrong::Mismatch("the kind of its track")),
    };
    Ok(Items { news, next_item, last_tick: head.last_tick })
}

/// The bytes the columns of `chunk` take unpacked, as its head and columns say.
pub(crate) fn unpacked(chunk: &Chunk<'_>, form: &TrackForm) -> Result<usize, Wrong> {
    let count = usize::try_from(chunk.head().count).map_err(content)?;
    match &form.shape {
        TrackShape::Events { stored, .. } => {
            // starts, ends and relation values of 8 bytes, flags and lengths of 4
            let columns = count.saturating_mul(24 + 8 * stored.iter().count());
            let payload = match chunk.find(ColumnKind::Payloads, 0) {
                Some(c) if c.codec == Codec::LZ4 => ww_tape::lz4::lz4_decoded_len(c.bytes).map_err(content)?,
                Some(c) => c.bytes.len(),
                None => 0,
            };
            Ok(columns.saturating_add(payload))
        }
        TrackShape::Series { shape, .. } => {
            let number = usize::try_from(shape.element.container_bits().div_ceil(8)).map_err(content)?;
            Ok(numbers(*shape, count)?.saturating_mul(number))
        }
        TrackShape::Levels(_) => Err(Wrong::Mismatch("the kind of its track")),
    }
}

/// The numbers that `count` samples of `shape` are.
fn numbers(shape: SampleShape, count: usize) -> Result<usize, Wrong> {
    let lanes = shape.lanes().and_then(|n| usize::try_from(n).ok());
    lanes.and_then(|n| n.checked_mul(count)).ok_or(Wrong::Mismatch("the channels of its track"))
}

/// The items of an events chunk of a track of `shape`.
fn events(chunk: &Chunk<'_>, shape: &TrackShape) -> Result<EventItems, Wrong> {
    let TrackShape::Events { spans, flags, stored, monotone } = shape else {
        return Err(Wrong::Mismatch("the kind of its track"));
    };
    let (stored, monotone) = (*stored, *monotone);
    let head = chunk.head();
    if !spans && head.end_mode != EndMode::Absent {
        return Err(Wrong::Mismatch("a track whose items have no end"));
    }
    if !flags && chunk.find(ColumnKind::Flags, 0).is_some() {
        return Err(Wrong::Mismatch("a track whose items have no flags"));
    }
    let count = usize::try_from(head.count).map_err(content)?;
    let relations = StoredRelations { stored, monotone };
    let times = EventTimes::read(chunk).map_err(content)?;
    if times.len() != count {
        return Err(Wrong::Mismatch("the count of its columns"));
    }
    let mut items = EventItems {
        starts: (0..count).map(|i| times.start(i)).collect(),
        ends: (0..count).map(|i| times.end(i)).collect(),
        flags: (0..count).map(|i| times.flag(i)).collect(),
        ..EventItems::default()
    };
    let ordered = items.starts.is_sorted() && items.starts.iter().zip(&items.ends).all(|(s, e)| s <= e);
    if !ordered {
        return Err(Wrong::Order);
    }
    if items.starts.first() != Some(&head.first_tick) || items.starts.last() != Some(&head.last_tick) {
        return Err(Wrong::Mismatch("the times of its items"));
    }
    if items.ends.iter().max() != Some(&head.latest_end) {
        return Err(Wrong::Mismatch("the latest end of its items"));
    }
    let payloads = Payloads::read(chunk).map_err(content)?.ok_or(Wrong::Mismatch("a chunk with payloads"))?;
    if payloads.len() != count {
        return Err(Wrong::Mismatch("the count of its columns"));
    }
    for i in 0..count {
        let payload = payloads.get(i).ok_or(Wrong::Mismatch("the count of its columns"))?;
        items.lengths.push(u32::try_from(payload.len()).map_err(content)?);
        items.payload.extend_from_slice(payload);
    }
    relations.check(chunk).map_err(content)?;
    for relation in stored {
        let column = RelationColumn::read(chunk, relations, relation).map_err(content)?;
        let column = column.ok_or(Wrong::Mismatch("the relations of its track"))?;
        items.relations.push((0..count).map(|i| column.get(i)).collect());
    }
    Ok(items)
}

/// The samples of a series chunk and their flags.
fn samples(chunk: &Chunk<'_>, form: &TrackForm, (shape, period): (SampleShape, Ratio64)) -> Result<SampleBatch, Wrong> {
    let head = chunk.head();
    let grid = SeriesGrid::of_chunk(&head, period).map_err(Wrong::Grid)?;
    let count = usize::try_from(head.count).map_err(content)?;
    let numbers = numbers(shape, count)?;
    let column = chunk.find(ColumnKind::Samples, 0).ok_or(Wrong::Mismatch("a chunk with samples"))?;
    let column = Samples::of(&column, shape, count).map_err(content)?;
    // checked against the count of the chunk, and no more than its bytes hold
    let flags = SampleFlags::of_chunk(chunk.flag_runs().map_err(content)?).map_err(content)?;
    Ok(SampleBatch {
        track: form.number,
        first_item: head.first_item,
        first_tick: head.first_tick,
        grid,
        shape,
        values: SampleValues::decode(shape.element.scalar(), &column, numbers).map_err(content)?,
        flags,
    })
}

fn unpacked_within(unpacked: usize, limits: &Limits) -> Result<(), Wrong> {
    if unpacked <= size(limits.unpacked) {
        return Ok(());
    }
    let too_large = eventfull_feed_api::Bad::TooLarge {
        part: Part::Block,
        len: wide(unpacked),
        at_most: u64::from(limits.unpacked.get()),
    };
    Err(Wrong::Frame(too_large))
}

fn content(e: impl Error + Send + Sync + 'static) -> Wrong {
    Wrong::Content(Box::new(e))
}
