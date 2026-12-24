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
pub(super) struct Items {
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
    let block = Block::read(bytes).map_err(Wrong::Block)?;
    if block.len() != bytes.len() {
        return Err(Wrong::Mismatch("its length"));
    }
    if block.checked() != Checked::Verified {
        return Err(Wrong::Mismatch("its checksum"));
    }
    let chunk = block.chunk().ok_or(Wrong::Mismatch("a chunk of items"))?;
    let head = chunk.head();
    definitions.check_chunk_head(&head).map_err(|e| Wrong::Definition(Box::new(e)))?;
    if head.track_number != form.number {
        return Err(Wrong::Mismatch("the track of its frame"));
    }
    if head.first_item != follows.first_item {
        return Err(Wrong::Mismatch("the first item of its frame"));
    }
    if head.level != 0 || head.tile != TileCoords::NONE {
        return Err(Wrong::Mismatch("a chunk of items"));
    }
    if head.count == 0 {
        return Err(Wrong::Mismatch("a chunk with items"));
    }
    let next_item = head.first_item.checked_add(u64::from(head.count)).ok_or(Wrong::Mismatch("the last item number"))?;
    let early = |t: &i64| head.first_tick < *t;
    if follows.mark.as_ref().is_some_and(early) || follows.last_tick.as_ref().is_some_and(early) {
        return Err(Wrong::Order);
    }
    let news = match &form.shape {
        TrackShape::Events { stored, monotone, .. } => News::Events(EventBatch {
            track: form.number,
            first_item: head.first_item,
            items: events(&chunk, (*stored, *monotone), limits)?,
        }),
        TrackShape::Series { shape, period } => {
            if follows.last_tick.is_some_and(|t| head.first_tick == t) {
                return Err(Wrong::Order);
            }
            News::Samples(samples(&chunk, form, (*shape, *period), limits)?)
        }
    };
    Ok(Items { news, next_item, last_tick: head.last_tick })
}

/// The items of an events chunk.
fn events(chunk: &Chunk<'_>, (stored, monotone): (RelationSet, RelationSet), limits: &Limits) -> Result<EventItems, Wrong> {
    let head = chunk.head();
    let count = usize::try_from(head.count).map_err(content)?;
    let relations = StoredRelations { stored, monotone };
    let kept = stored.iter().count();
    // starts, ends and relation values of 8 bytes, flags and lengths of 4
    let mut unpacked = count.saturating_mul(24 + 8 * kept);
    if let Some(c) = chunk.find(ColumnKind::Payloads, 0) {
        let len = if c.codec == Codec::LZ4 {
            ww_tape::lz4::lz4_decoded_len(c.bytes).map_err(content)?
        } else {
            c.bytes.len()
        };
        unpacked = unpacked.saturating_add(len);
    }
    unpacked_within(unpacked, limits)?;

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
fn samples(chunk: &Chunk<'_>, form: &TrackForm, (shape, period): (SampleShape, Ratio64), limits: &Limits) -> Result<SampleBatch, Wrong> {
    let head = chunk.head();
    let grid = SeriesGrid::of_chunk(&head, period).map_err(Wrong::Grid)?;
    let count = usize::try_from(head.count).map_err(content)?;
    let lanes = shape
        .lanes()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(Wrong::Mismatch("the channels of its track"))?;
    let numbers = lanes.checked_mul(count).ok_or(Wrong::Mismatch("the channels of its track"))?;
    let scalar = shape.element.scalar();
    let number = usize::try_from(shape.element.container_bits().div_ceil(8)).map_err(content)?;
    unpacked_within(numbers.saturating_mul(number), limits)?;
    let column = chunk.find(ColumnKind::Samples, 0).ok_or(Wrong::Mismatch("a chunk with samples"))?;
    let column = Samples::of(&column, shape, count).map_err(content)?;
    Ok(SampleBatch {
        track: form.number,
        first_item: head.first_item,
        first_tick: head.first_tick,
        grid,
        shape,
        values: SampleValues::decode(scalar, &column, numbers).map_err(content)?,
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
