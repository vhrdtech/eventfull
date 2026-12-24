//! A whole block into items, every rule of its track checked.

use std::error::Error;

use eventfull_feed_api::{Limits, Part};
use ww_tape::payloads::Payloads;
use ww_tape::times::{EventTimes, RelationColumn, StoredRelations};
use ww_tape::{
    Block, Checked, Chunk, Codec, ColumnKind, Definitions, ItemNum, Ratio64, RelationSet, SampleShape, Samples, SeriesGrid, TileCoords,
};

use super::assemble::{size, wide};
use crate::batch::{EventBatch, EventItems, News, SampleBatch};
use crate::error::Wrong;
use crate::form::{TrackForm, TrackShape};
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
}

/// The items of block `bytes` of the track of `form`, which follows on `follows`.
pub(super) fn block(bytes: &[u8], form: &TrackForm, definitions: &Definitions, follows: &Follows, limits: &Limits) -> Result<Items, Wrong> {
    let block = whole(bytes)?;
    let chunk = block.chunk().ok_or(Wrong::Mismatch("a chunk of items"))?;
    let head = chunk.head();
    definitions.check_chunk_head(&head).map_err(|e| Wrong::Definition(Box::new(e)))?;
    if head.track_number != form.number {
        return Err(Wrong::Mismatch("the track of its frame"));
    }
    if head.first_item != follows.first_item {
        return Err(Wrong::Mismatch("the first item of its frame"));
    }
    let early = |t: &i64| head.first_tick < *t;
    if follows.mark.as_ref().is_some_and(early) || follows.last_tick.as_ref().is_some_and(early) {
        return Err(Wrong::Order);
    }
    let series = matches!(form.shape, TrackShape::Series { .. });
    if series && follows.last_tick.is_some_and(|t| head.first_tick == t) {
        return Err(Wrong::Order);
    }
    items(&chunk, form, limits)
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
        TrackShape::Events { stored, monotone, .. } => News::Events(EventBatch {
            track: form.number,
            first_item: head.first_item,
            items: events(chunk, (*stored, *monotone))?,
        }),
        TrackShape::Series { shape, period } => News::Samples(samples(chunk, form, (*shape, *period))?),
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
    }
}

/// The numbers that `count` samples of `shape` are.
fn numbers(shape: SampleShape, count: usize) -> Result<usize, Wrong> {
    let lanes = shape.lanes().and_then(|n| usize::try_from(n).ok());
    lanes.and_then(|n| n.checked_mul(count)).ok_or(Wrong::Mismatch("the channels of its track"))
}

/// The items of an events chunk.
fn events(chunk: &Chunk<'_>, (stored, monotone): (RelationSet, RelationSet)) -> Result<EventItems, Wrong> {
    let head = chunk.head();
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

/// The samples of a series chunk.
fn samples(chunk: &Chunk<'_>, form: &TrackForm, (shape, period): (SampleShape, Ratio64)) -> Result<SampleBatch, Wrong> {
    let head = chunk.head();
    let grid = SeriesGrid::of_chunk(&head, period).map_err(Wrong::Grid)?;
    let count = usize::try_from(head.count).map_err(content)?;
    let numbers = numbers(shape, count)?;
    let column = chunk.find(ColumnKind::Samples, 0).ok_or(Wrong::Mismatch("a chunk with samples"))?;
    let column = Samples::of(&column, shape, count).map_err(content)?;
    Ok(SampleBatch {
        track: form.number,
        first_item: head.first_item,
        first_tick: head.first_tick,
        grid,
        shape,
        values: SampleValues::decode(shape.element.scalar(), &column, numbers).map_err(content)?,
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
