//! Items into blocks.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use eventfull_feed_api::Limits;
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::chunk::{chunk_len, write_chunk};
use ww_tape::levels::{LEVELS_CHANGES_DEFAULT, LEVELS_CHANGES_MAX, LevelBuf, LevelsChunk, LevelsChunkBuilder, LevelsPushError};
use ww_tape::payloads::EncodedPayloads;
use ww_tape::times::{EncodedRelation, EncodedTimes};
use ww_tape::{
    BlockId, BlockKind, ChunkError, ChunkHead, Codec, ColumnKind, ColumnSpec, EndMode, ItemNum, Ratio64, RelationSet, SampleError,
    SampleShape, SeriesError, SeriesGrid, SessionTag, TileCoords, TrackNum,
};

use crate::batch::{EventItems, News};
use crate::error::Wrong;
use crate::flags::SampleFlags;
use crate::form::{TrackForm, TrackShape};
use crate::levels::{LevelsBatch, LevelsParts, is_wanted, planes_of, tape_cause_of};
use crate::receiver::check;
use crate::sender::frame_max;
use crate::source::SupplyBlock;
use crate::values::{FeedSample, SampleValues, with_values};

/// The items of one block, at most: a series chunk counts them in 16 bits, and an events block of as many still
/// unpacks in a blink.
const BLOCK_ITEMS_MAX: usize = 65_535;

/// The most that the head and the ends of a block with one item take, in bytes, or those of a block of samples.
pub(crate) const BLOCK_HEAD_MAX: usize = 1024;

/// The most one block may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutLimits {
    /// Its bytes.
    pub block_max: usize,
    /// Its columns unpacked, in bytes.
    pub unpacked_max: usize,
}

impl CutLimits {
    /// What a side with `limits` takes.
    ///
    /// A block that goes in several frames is unfinished until the last one, so it is also at most
    /// [unfinished](Limits::unfinished). One that fits one frame is never unfinished.
    pub fn of(limits: &Limits) -> Self {
        let block_max = limits.block.get().min(limits.unfinished.get().max(frame_max(limits)));
        Self {
            block_max: wide(block_max),
            unpacked_max: wide(limits.unpacked.get()),
        }
    }
}

/// Encodes items as blocks of a feed, each within the limits: items that do not fit one block go into several.
#[derive(Debug)]
pub struct Cutter {
    limits: CutLimits,
    next: BlockId,
}

/// What items were cut into, in their order and without a hole.
pub type Cut = Vec<CutPart>;

/// A part of what was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutPart {
    /// A block to send.
    Block(SupplyBlock),
    /// Items of which each alone is larger than a block may be: a gap, and what follows it goes on. Of a bank what happens at
    /// one tick, with all its levels: it names no items, as those of a bank's gap are not counted.
    TooLarge {
        /// Their track.
        track: TrackNum,
        /// Their numbers.
        items: Range<ItemNum>,
    },
}

/// How much of a sealed chunk is looked at before it goes out as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Its checksums, its head and its size unpacked. A chunk that a faulty writer sealed goes out, and the other side
    /// refuses it.
    Head,
    /// Its items too: a chunk that the other side would refuse is [CutError::Chunk].
    Items,
}

/// Why items do not go into blocks.
#[derive(Debug)]
pub enum CutError {
    /// The track is of the other kind, or the samples are of another element.
    Kind(TrackNum),
    /// The columns of the items have different lengths, or the samples end within a sample.
    Uneven(TrackNum),
    /// An item has a value in a column that its track does not keep.
    Column {
        /// Its track.
        track: TrackNum,
        /// Its number.
        item: ItemNum,
        /// The column.
        column: &'static str,
    },
    /// A chunk that has to be cut is larger unpacked than both what the other side takes and what one takes that sets
    /// no limits.
    ChunkTooLarge {
        /// Its track.
        track: TrackNum,
        /// Its first item.
        item: ItemNum,
        /// Its columns unpacked, in bytes.
        unpacked: usize,
    },
    /// The numbers of the items go past the last one.
    ItemsOverflow(TrackNum),
    /// The times or relations are not in order.
    Times(ww_tape::times::EncodeError),
    /// The payloads do not encode.
    Payloads(ww_tape::payloads::EncodeError),
    /// The samples do not encode.
    Samples(SampleError),
    /// The samples do not lie on their time grid.
    Grid(SeriesError),
    /// The levels are none that the bank takes, or not in order.
    Levels(LevelsPushError),
    /// The block does not write.
    Block(ChunkError),
    /// The chunk to send is damaged or is not of the track.
    Chunk(Wrong),
}

impl fmt::Display for CutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind(track) => write!(f, "track {}: items of another kind", track.get()),
            Self::Uneven(track) => write!(f, "track {}: the columns do not hold the same number of items", track.get()),
            Self::Column { track, item, column } => {
                write!(f, "track {} item {}: {column}, which its track does not keep", track.get(), item.get())
            }
            Self::ChunkTooLarge { track, item, unpacked } => {
                let (track, item) = (track.get(), item.get());
                write!(f, "track {track} item {item}: its chunk of {unpacked} bytes unpacked is too large to cut")
            }
            Self::ItemsOverflow(track) => write!(f, "track {}: item numbers past the last one", track.get()),
            Self::Times(_) => f.write_str("the times do not encode"),
            Self::Payloads(_) => f.write_str("the payloads do not encode"),
            Self::Samples(_) => f.write_str("the samples do not encode"),
            Self::Grid(e) => write!(f, "the samples do not lie on their time grid: {e}"),
            Self::Levels(_) => f.write_str("the levels do not fit their bank"),
            Self::Block(_) => f.write_str("the block does not write"),
            Self::Chunk(_) => f.write_str("the chunk does not read"),
        }
    }
}

impl Error for CutError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Kind(_) | Self::Uneven(_) | Self::Column { .. } | Self::ChunkTooLarge { .. } | Self::ItemsOverflow(_) | Self::Grid(_) => {
                None
            }
            Self::Times(e) => Some(e),
            Self::Payloads(e) => Some(e),
            Self::Samples(e) => Some(e),
            Self::Levels(e) => Some(e),
            Self::Block(e) => Some(e),
            Self::Chunk(e) => Some(e),
        }
    }
}

impl Cutter {
    /// A cutter of blocks within `limits`.
    pub fn new(limits: CutLimits) -> Self {
        Self { limits, next: BlockId::new(SessionTag::writable(1), 0) }
    }

    /// `items` of the track of `form`, the first numbered `first_item`, as blocks.
    ///
    /// A relation that never decreases may start again, as in a recording of another program that did: a new block
    /// starts there, as within a block its values must be in order. An end apart from the start and flags are refused
    /// where the track keeps none: they would be lost without a word.
    pub fn events(&mut self, form: &TrackForm, first_item: ItemNum, items: &EventItems) -> Result<Cut, CutError> {
        let TrackShape::Events { spans, flags, stored, monotone } = &form.shape else {
            return Err(CutError::Kind(form.number));
        };
        let count = items.len();
        let mut offsets = Vec::with_capacity(count + 1);
        let mut end = 0_usize;
        offsets.push(end);
        for len in &items.lengths {
            end = usize::try_from(*len).ok().and_then(|l| end.checked_add(l)).ok_or(CutError::Uneven(form.number))?;
            offsets.push(end);
        }
        let even = [items.ends.len(), items.flags.len(), items.lengths.len()].iter().all(|n| *n == count)
            && end == items.payload.len()
            && items.relations.len() == stored.iter().count()
            && items.relations.iter().all(|r| r.len() == count);
        if !even {
            return Err(CutError::Uneven(form.number));
        }
        if let Some((at, column)) = not_kept(items, &form.shape) {
            let item = numbered(form, first_item, at)?;
            return Err(CutError::Column { track: form.number, item, column });
        }
        let mut cutting = EventCut {
            cutter: self,
            form,
            first_item,
            items,
            offsets,
            spans: *spans,
            flags: *flags,
            relations: (*stored, *monotone),
            out: Vec::new(),
        };
        let mut start = 0;
        for end in restarts(items, *stored, *monotone).into_iter().chain([count]) {
            for from in (start..end).step_by(BLOCK_ITEMS_MAX) {
                cutting.range(from..from.saturating_add(BLOCK_ITEMS_MAX).min(end))?;
            }
            start = end;
        }
        Ok(cutting.out)
    }

    /// [flagged](Self::flagged) samples without flags.
    pub fn samples<T: FeedSample>(&mut self, form: &TrackForm, at: (ItemNum, SeriesGrid), values: &[T]) -> Result<Cut, CutError> {
        self.flagged(form, at, values, &SampleFlags::default())
    }

    /// `values`, whole samples on `grid`, the first numbered `first_item`, as blocks of raw columns, each block with the
    /// `flags` of its samples.
    ///
    /// A block ends before a run of flags that a chunk has no room for. A sample that fits a block, but not beside its
    /// flags, is too large.
    pub fn flagged<T: FeedSample>(
        &mut self,
        form: &TrackForm,
        (first_item, grid): (ItemNum, SeriesGrid),
        values: &[T],
        flags: &SampleFlags,
    ) -> Result<Cut, CutError> {
        let (shape, _, lanes) = series_of(form)?;
        if shape.element.scalar() != T::SCALAR {
            return Err(CutError::Kind(form.number));
        }
        let count = values.len() / lanes;
        if !values.len().is_multiple_of(lanes) || flags.end() > count {
            return Err(CutError::Uneven(form.number));
        }
        // a sample takes no more raw than unpacked
        let sample = lanes.saturating_mul(size_of::<T>()).max(1);
        let room = self.limits.block_max.saturating_sub(BLOCK_HEAD_MAX);
        let most = (room.min(self.limits.unpacked_max) / sample).min(BLOCK_ITEMS_MAX);
        let mut out = Cut::new();
        let mut from = 0;
        while from < count {
            let end = if most == 0 {
                from
            } else {
                flags.block_end(from..from.saturating_add(most).min(count), room, sample)
            };
            let at = numbered(form, first_item, from)?;
            if end == from {
                // neither does the rest of its run fit, or any sample
                from = if most == 0 { count } else { flags.run_end(from) };
                too_large(&mut out, form.number, at..numbered(form, first_item, from)?);
                continue;
            }
            let part = values.get(from.saturating_mul(lanes)..end.saturating_mul(lanes)).unwrap_or_default();
            let block = self.series_block(form, (at, grid), part, &flags.column(from..end))?;
            out.push(CutPart::Block(block));
            from = end;
        }
        Ok(out)
    }

    /// The block of the samples `part`, the first numbered `at` on `grid`, with the flags column `flags`, empty for none.
    fn series_block<T: FeedSample>(
        &mut self,
        form: &TrackForm,
        (at, grid): (ItemNum, SeriesGrid),
        part: &[T],
        flags: &[u8],
    ) -> Result<SupplyBlock, CutError> {
        let (shape, period, lanes) = series_of(form)?;
        let samples = part.len() / lanes;
        let count = u32::try_from(samples).unwrap_or(u32::MAX);
        let mut column = vec![0; ww_tape::samples::max_encoded_len(Codec::RAW, shape, samples).map_err(CutError::Samples)?];
        let len = ww_tape::samples::encode(Codec::RAW, shape, part, &mut column).map_err(CutError::Samples)?;
        column.truncate(len);
        let (first_tick, last_tick) = grid.chunk_ticks(period, at, count).map_err(CutError::Grid)?;
        let head = ChunkHead {
            kind: BlockKind::Series,
            track_id: form.id,
            track_number: form.number,
            first_item: at,
            count,
            first_tick,
            last_tick,
            latest_end: last_tick,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: Some(grid),
            tile: TileCoords::NONE,
            level: 0,
        };
        let spec = |kind, codec, len| ColumnSpec { kind, codec, param: 0, len };
        let mut columns = vec![(spec(ColumnKind::Samples, Codec::RAW, len), column.as_slice())];
        if !flags.is_empty() {
            columns.push((spec(ColumnKind::Flags, Codec::FLAG_RUNS, flags.len()), flags));
        }
        self.block(&head, &columns)
    }

    /// `items` of `chunk`, as blocks. The chunk is of the track of `form`, whatever number it gives it.
    ///
    /// `items` go from the first one wanted, at or after the start of the chunk, to its end as its directory says. A chunk
    /// that ends elsewhere is [CutError::Chunk]. It goes as it is but for the number of its track, unless the first one
    /// wanted lies within it or it is larger than a block may be. `look` says how much of it is looked at before that.
    pub fn chunk(&mut self, form: &TrackForm, items: Range<ItemNum>, chunk: &[u8], look: Look) -> Result<Cut, CutError> {
        let whole = check::whole(chunk).map_err(CutError::Chunk)?;
        let not_items = || CutError::Chunk(Wrong::Mismatch("a chunk of items"));
        let read = whole.chunk().ok_or_else(not_items)?;
        let head = read.head();
        let next_item = head.first_item.checked_add(u64::from(head.count));
        let next_item = next_item.ok_or(CutError::ItemsOverflow(form.number))?;
        if next_item != items.end {
            return Err(CutError::Chunk(Wrong::Mismatch("the end that its directory says")));
        }
        if head.track_id != form.id || !(head.first_item..next_item).contains(&items.start) {
            return Err(CutError::Chunk(Wrong::Mismatch("the items asked for")));
        }
        let unpacked = check::unpacked(&read, form).map_err(CutError::Chunk)?;
        let limits = self.limits;
        let fits = items.start == head.first_item && chunk.len() <= limits.block_max && unpacked <= limits.unpacked_max;
        if fits && look == Look::Head {
            return Ok(vec![as_it_is(form, items, chunk)?]);
        }
        let most = u32::try_from(limits.unpacked_max).unwrap_or(u32::MAX).max(Limits::DEFAULT.unpacked.get());
        if unpacked > wide(most) {
            return Err(CutError::ChunkTooLarge { track: form.number, item: head.first_item, unpacked });
        }
        let within = Limits { unpacked: Fixed::new(most), ..Limits::DEFAULT };
        let news = check::items(&read, form, &within).map_err(CutError::Chunk)?.news;
        if fits {
            return Ok(vec![as_it_is(form, items, chunk)?]);
        }
        // below the count of the chunk, 32 bits
        let skip = usize::try_from(items.start.get() - head.first_item.get()).unwrap_or(usize::MAX);
        match news {
            News::Events(batch) => {
                let rest = batch.items.part(skip..batch.items.len()).ok_or_else(not_items)?;
                self.events(form, items.start, &rest)
            }
            News::Samples(batch) => self.values(form, (items.start, batch.grid), (&batch.values, &batch.flags), skip),
            _ => Err(not_items()),
        }
    }

    /// What a bank does in `batch`, of the signals `wanted`, which ascend: None takes all.
    ///
    /// A batch that is larger than a block goes in several, one after the other in time. What happens at one tick stays in
    /// one block.
    pub fn levels(&mut self, form: &TrackForm, batch: LevelsBatch, wanted: Option<&[u32]>) -> Result<Cut, CutError> {
        let mut out = Cut::new();
        let mut next = batch.first_item;
        self.levels_into(form, batch, wanted, (&mut next, &mut out))?;
        Ok(out)
    }

    /// Puts the blocks of `batch` behind `out`, the first change numbered `next`.
    fn levels_into(
        &mut self,
        form: &TrackForm,
        mut batch: LevelsBatch,
        wanted: Option<&[u32]>,
        (next, out): (&mut ItemNum, &mut Cut),
    ) -> Result<(), CutError> {
        batch.first_item = *next;
        if let Some(block) = self.levels_block(form, &batch, wanted)? {
            *next = block.next_item;
            out.push(CutPart::Block(block));
            return Ok(());
        }
        let (from, to) = (batch.from, batch.to);
        let mut parts = LevelsParts::new(batch);
        let cuts = parts.cuts();
        // what happens at the end stays with what is before it
        let inner = cuts.partition_point(|t| *t < to.0);
        let Some(mid) = cuts.get(..inner).and_then(|cuts| cuts.get(cuts.len() / 2)) else {
            too_large(out, form.number, *next..*next);
            return Ok(());
        };
        let first = parts.part(from, Tick(*mid));
        self.levels_into(form, first, wanted, (next, out))?;
        let rest = parts.part(Tick(*mid), to);
        self.levels_into(form, rest, wanted, (next, out))
    }

    /// The block of `batch`; None where it would be too large.
    fn levels_block(&mut self, form: &TrackForm, batch: &LevelsBatch, wanted: Option<&[u32]>) -> Result<Option<SupplyBlock>, CutError> {
        let TrackShape::Levels(shape) = &form.shape else {
            return Err(CutError::Kind(form.number));
        };
        if batch.start.shape() != shape {
            return Err(CutError::Kind(form.number));
        }
        if batch.len() > wide(LEVELS_CHANGES_DEFAULT) || batch.unpacked(wanted) > self.limits.unpacked_max {
            return Ok(None);
        }
        let mut builder = LevelsChunkBuilder::new(Arc::clone(shape), batch.from.0, LEVELS_CHANGES_MAX);
        let mut room = LevelBuf::default();
        for (signal, _) in (0_u32..).zip(shape.signals()).filter(|(signal, _)| is_wanted(wanted, *signal)) {
            if let Some(level) = batch.start.level(signal, &mut room) {
                builder.set_start(signal, planes_of(level)).map_err(CutError::Levels)?;
            }
        }
        for run in batch.runs.iter().filter(|run| is_wanted(wanted, run.signal)) {
            let changes = run.changes.changes();
            let levels = crate::levels::planes_of_changes(changes);
            let gap = run.gap.map(|(from, cause)| (from.0, tape_cause_of(cause)));
            let pushed = builder.push(run.signal, changes.ticks, levels).map(drop);
            match pushed.and_then(|()| gap.map_or(Ok(()), |(from, cause)| builder.gap(run.signal, from, cause))) {
                Ok(()) => {}
                Err(LevelsPushError::Full) => return Ok(None),
                Err(e) => return Err(CutError::Levels(e)),
            }
        }
        let columns = builder.finish(batch.to.0).map_err(CutError::Levels)?;
        let head = columns.head(form.id, form.number, batch.first_item);
        let specs = columns.columns().map(|(spec, _)| spec);
        if chunk_len(&head, &specs, 0) > self.limits.block_max {
            return Ok(None);
        }
        let block = self.block(&head, &columns.columns())?;
        Ok(Some(SupplyBlock { known_to: Some(batch.to), ..block }))
    }

    /// What a bank does in `chunk` from tick `from` on, of the signals `wanted`, its first change numbered `first_item`. The
    /// chunk is of the track of `form`, whatever numbers it gives the track and its changes.
    ///
    /// It goes as it is but for the number of its track, where it starts at `from`, all of it is wanted, and it is no larger
    /// than a block may be. `look` says how much of it is looked at before that.
    pub fn levels_chunk(
        &mut self,
        form: &TrackForm,
        (first_item, from): (ItemNum, Tick),
        chunk: &[u8],
        wanted: Option<&[u32]>,
        look: Look,
    ) -> Result<Cut, CutError> {
        let TrackShape::Levels(shape) = &form.shape else {
            return Err(CutError::Kind(form.number));
        };
        let whole = check::whole(chunk).map_err(CutError::Chunk)?;
        let read = whole.chunk().ok_or(CutError::Chunk(Wrong::Mismatch("a chunk of levels")))?;
        let head = read.head();
        if head.track_id != form.id || from.0 < head.first_tick || from.0 > head.latest_end {
            return Err(CutError::Chunk(Wrong::Mismatch("the time asked for")));
        }
        let limits = self.limits;
        let decode = |unpacked_max| {
            let within = Limits { unpacked: Fixed::new(unpacked_max), ..Limits::DEFAULT };
            check::levels(&read, form, first_item, &within).map_err(CutError::Chunk)
        };
        if from.0 == head.first_tick && wanted.is_none() && chunk.len() <= limits.block_max {
            let levels = LevelsChunk::read(read, shape).map_err(|e| CutError::Chunk(Wrong::Content(Box::new(e))))?;
            if check::unpacked_levels(levels.directory(), form) <= limits.unpacked_max {
                if look == Look::Items {
                    decode(u32::MAX)?;
                }
                let next = first_item.checked_add(u64::from(head.count)).ok_or(CutError::ItemsOverflow(form.number))?;
                let CutPart::Block(block) = as_it_is(form, first_item..next, chunk)? else {
                    return Err(CutError::Kind(form.number));
                };
                return Ok(vec![CutPart::Block(SupplyBlock { known_to: Some(Tick(head.latest_end)), ..block })]);
            }
        }
        // what a chunk unpacks to is bounded by the tape
        let batch = decode(u32::MAX)?;
        let batch = if from > batch.from { batch.after(from) } else { batch };
        self.levels(form, LevelsBatch { first_item, ..batch }, wanted)
    }

    /// [flagged](Self::flagged) samples of `values` with their `flags`, from sample `skip` on, which `at` is of.
    pub fn values(
        &mut self,
        form: &TrackForm,
        at: (ItemNum, SeriesGrid),
        (values, flags): (&SampleValues, &SampleFlags),
        skip: usize,
    ) -> Result<Cut, CutError> {
        if skip == 0 {
            return with_values!(values, v => self.flagged(form, at, v, flags));
        }
        let (_, _, lanes) = series_of(form)?;
        let flags = flags.part(skip..flags.end().max(skip));
        with_values!(values, v => self.flagged(form, at, v.get(skip.saturating_mul(lanes)..).unwrap_or_default(), &flags))
    }

    /// The block of `head` and `columns`.
    fn block(&mut self, head: &ChunkHead, columns: &[(ColumnSpec, &[u8])]) -> Result<SupplyBlock, CutError> {
        let specs: Vec<ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
        let mut bytes = vec![0; chunk_len(head, &specs, 0)];
        let len = write_chunk(&mut bytes, self.next, head, columns, 0).map_err(CutError::Block)?;
        bytes.truncate(len);
        self.next = self.next.next();
        let next_item = head.first_item.checked_add(u64::from(head.count));
        Ok(SupplyBlock {
            track: head.track_number,
            first_item: head.first_item,
            next_item: next_item.ok_or(CutError::ItemsOverflow(head.track_number))?,
            known_to: None,
            bytes: Arc::from(bytes),
        })
    }
}

/// `chunk`, which holds `items`, as a block of the track of `form`.
fn as_it_is(form: &TrackForm, items: Range<ItemNum>, chunk: &[u8]) -> Result<CutPart, CutError> {
    let mut bytes = chunk.to_vec();
    ww_tape::set_track(&mut bytes, form.number).map_err(|e| CutError::Chunk(Wrong::Block(e)))?;
    Ok(CutPart::Block(SupplyBlock {
        track: form.number,
        first_item: items.start,
        next_item: items.end,
        known_to: None,
        bytes: Arc::from(bytes),
    }))
}

/// Items of an events track on their way into blocks.
struct EventCut<'a> {
    cutter: &'a mut Cutter,
    form: &'a TrackForm,
    first_item: ItemNum,
    items: &'a EventItems,
    /// Where each payload starts, and the end of the last
    offsets: Vec<usize>,
    spans: bool,
    flags: bool,
    /// The relations kept, and those of them that never decrease
    relations: (RelationSet, RelationSet),
    out: Cut,
}

impl EventCut<'_> {
    /// Items `range` as one block, or as halves where one would be too large.
    fn range(&mut self, range: Range<usize>) -> Result<(), CutError> {
        if let Some(block) = self.whole(range.clone())? {
            self.out.push(CutPart::Block(block));
            return Ok(());
        }
        if range.len() < 2 {
            let (item, next) = (self.number(range.start)?, self.number(range.end)?);
            too_large(&mut self.out, self.form.number, item..next);
            return Ok(());
        }
        let mid = range.start + range.len() / 2;
        self.range(range.start..mid)?;
        self.range(mid..range.end)
    }

    /// Items `range` as one block; None where it would be too large.
    fn whole(&mut self, range: Range<usize>) -> Result<Option<SupplyBlock>, CutError> {
        let items = self.items;
        let bytes = self.offset(range.start)..self.offset(range.end);
        // starts, ends and relation values of 8 bytes, flags and lengths of 4
        let columns = 24 + 8 * items.relations.len();
        if range.len().saturating_mul(columns).saturating_add(bytes.len()) > self.cutter.limits.unpacked_max {
            return Ok(None);
        }
        let ends = self.spans.then(|| part(&items.ends, &range));
        let flags = self.flags.then(|| part(&items.flags, &range));
        let times = EncodedTimes::encode(part(&items.starts, &range), ends, flags).map_err(CutError::Times)?;
        let payloads = range.clone().map(|i| part(&items.payload, &(self.offset(i)..self.offset(i + 1))));
        let payloads = match EncodedPayloads::encode(payloads) {
            Ok(p) => p,
            Err(ww_tape::payloads::EncodeError::TooLong { .. }) => return Ok(None),
            Err(e) => return Err(CutError::Payloads(e)),
        };
        let (stored, monotone) = self.relations;
        let relations: Result<Vec<EncodedRelation>, _> = stored
            .iter()
            .zip(&items.relations)
            .map(|(relation, values)| EncodedRelation::encode(relation, part(values, &range), monotone.contains(relation)))
            .collect();
        let relations = relations.map_err(CutError::Times)?;
        let head = times.head.chunk_head(self.form.id, self.form.number, self.number(range.start)?);
        let columns: Vec<(ColumnSpec, &[u8])> = times
            .columns()
            .chain(payloads.columns())
            .chain(relations.iter().map(EncodedRelation::column))
            .collect();
        let specs: Vec<ColumnSpec> = columns.iter().map(|(spec, _)| *spec).collect();
        if chunk_len(&head, &specs, 0) > self.cutter.limits.block_max {
            return Ok(None);
        }
        self.cutter.block(&head, &columns).map(Some)
    }

    fn offset(&self, item: usize) -> usize {
        *self.offsets.get(item).expect("an offset for each item and the end")
    }

    fn number(&self, item: usize) -> Result<ItemNum, CutError> {
        numbered(self.form, self.first_item, item)
    }
}

/// Says after `out` that each of `items` of `track` is too large, neighbours together.
fn too_large(out: &mut Cut, track: TrackNum, items: Range<ItemNum>) {
    match out.last_mut() {
        Some(CutPart::TooLarge { items: before, .. }) => before.end = items.end,
        _ => out.push(CutPart::TooLarge { track, items }),
    }
}

/// The shape and the period of a series track and the numbers of one of its samples, never 0.
fn series_of(form: &TrackForm) -> Result<(SampleShape, Ratio64, usize), CutError> {
    let TrackShape::Series { shape, period } = &form.shape else {
        return Err(CutError::Kind(form.number));
    };
    let lanes = shape.lanes().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0);
    Ok((*shape, *period, lanes.ok_or(CutError::Kind(form.number))?))
}

/// The number of item `at` of those from `first_item` on.
fn numbered(form: &TrackForm, first_item: ItemNum, at: usize) -> Result<ItemNum, CutError> {
    let number = u64::try_from(at).ok().and_then(|i| first_item.checked_add(i));
    number.ok_or(CutError::ItemsOverflow(form.number))
}

/// The first of `items` with an end apart from its start or with flags, where a track of `shape` keeps none,
/// and which of the two it is.
fn not_kept(items: &EventItems, shape: &TrackShape) -> Option<(usize, &'static str)> {
    let TrackShape::Events { spans, flags, .. } = *shape else {
        return None;
    };
    let end = || items.ends.iter().zip(&items.starts).position(|(end, start)| end != start);
    let flag = || items.flags.iter().position(|f| *f != 0);
    let end = (!spans).then(end).flatten().map(|at| (at, "an end"));
    end.or_else(|| (!flags).then(flag).flatten().map(|at| (at, "flags")))
}

fn wide(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The items at which a relation of `monotone` is below its value of the item before, ascending.
fn restarts(items: &EventItems, stored: RelationSet, monotone: RelationSet) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for (_, values) in stored.iter().zip(&items.relations).filter(|(relation, _)| monotone.contains(*relation)) {
        let pairs = values.iter().zip(values.iter().skip(1));
        out.extend((1..).zip(pairs).filter(|(_, (before, value))| value < before).map(|(item, _)| item));
    }
    out
}

/// `range` of a column whose length was checked.
fn part<'a, T>(column: &'a [T], range: &Range<usize>) -> &'a [T] {
    column.get(range.clone()).expect("the columns are as long as the items")
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::convert::Infallible;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    use eventfull_feed_api::{EndOwned, HowOwned, Input, RunId};
    use exact_units::MagnitudeOf;
    use shrink_wrap::prelude::*;
    use ww_tape::samples::Scalar;
    use ww_tape::{
        ClockDefOwned, ClockKey, ClockNum, ClockOrigin, DescribeOwned, ElementDesc, EventsDef, ItemsOwned, Magnitude, RelationDefOwned,
        RelationIndex, RelationValues, Segment, TrackDefOwned, TrackKindOwned, TrackRepeat,
    };

    use super::*;
    use crate::{Begin, Receiver, Sender, Source, Supply};

    /// Supplies what it holds.
    struct Listed(VecDeque<Supply>);

    impl Source for Listed {
        type Error = Infallible;

        fn begin(&mut self, _: &Begin) -> Result<(), Infallible> {
            Ok(())
        }

        fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
            Poll::Ready(Ok(self.0.pop_front()))
        }

        fn wake_at(&self) -> Option<Duration> {
            None
        }

        fn taken(&mut self, _: eventfull_feed_api::Next) {}
    }

    /// Track 1 of instants, with two relations that never decrease and between them one that may.
    fn definitions() -> [DescribeOwned; 2] {
        let clock = ClockDefOwned {
            number: ClockNum::new(1),
            key: ClockKey::new(1),
            rate: eventfull_time::Rate::new(Magnitude::pow10(9)),
            resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
            origin: ClockOrigin::Boot,
            label: "host".into(),
            owner: [0; 32],
        };
        let relation = |name: &str, monotone| RelationDefOwned {
            name: name.into(),
            target: None,
            values: RelationValues::Stored,
            monotone,
            index: RelationIndex::None,
        };
        let track = TrackDefOwned {
            number: TrackNum::new(1),
            key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
            label: "events".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: vec![relation("frame", true), relation("key", false), relation("packet", true)],
            defined_twice: false,
        };
        [DescribeOwned::Clock(clock), DescribeOwned::Track(track)]
    }

    #[test]
    fn a_track_whose_rising_relations_start_again_arrives_whole() {
        let records = definitions().map(|d| d.to_ww_bytes_owned().expect("a definition encodes"));
        let form = TrackForm::read(&records[1]).expect("a track that a feed carries");
        let starts: Vec<i64> = (0..100).map(|i| i * 10).collect();
        let items = EventItems {
            ends: starts.clone(),
            starts,
            flags: vec![0; 100],
            payload: (0..100).collect(),
            lengths: vec![1; 100],
            // "frame" starts again at items 40 and 80, "packet" at 65; "key" falls all the time and may
            relations: vec![
                (0..100).map(|i| i % 40).collect(),
                (0..100).rev().collect(),
                (0..100).map(|i| if i < 65 { 1000 + i } else { i }).collect(),
            ],
        };
        let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
        let cut = cutter.events(&form, ItemNum::ZERO, &items).expect("items that cut");
        let blocks = cut.into_iter().map(|part| match part {
            CutPart::Block(block) => block,
            CutPart::TooLarge { items, .. } => panic!("no item is too large: {items:?}"),
        });
        let blocks: Vec<SupplyBlock> = blocks.collect();
        let firsts: Vec<u64> = blocks.iter().map(|b| b.first_item.get()).collect();
        assert_eq!(firsts, [0, 40, 65, 80], "a block starts where a relation does, and nowhere else");

        let track = TrackNum::new(1);
        let mut supplies: VecDeque<Supply> = records.into_iter().map(|r| Supply::Define(Arc::from(r))).collect();
        supplies.extend(blocks.into_iter().map(Supply::Block));
        supplies.push_back(Supply::End(EndOwned { track, items: ItemNum::new(100), how: HowOwned::Finished }));
        let mut sender = Sender::new(Listed(supplies));
        let begin = Begin {
            go_on: vec![],
            limits: Limits::DEFAULT,
            delay_max: Duration::ZERO,
            wanted: vec![],
        };
        sender.begin(&begin).expect("the source begins");
        let mut receiver = Receiver::new(Limits::DEFAULT);
        let run = RunId { record: [1; 16], nonce: 0 };
        receiver.begin_inputs(&[Input { track, run, first_item: ItemNum::ZERO, by_module: false }]);
        let mut arrived = EventItems { relations: vec![vec![]; 3], ..EventItems::default() };
        let mut cx = Context::from_waker(Waker::noop());
        while let Poll::Ready(Ok(Some(frame))) = sender.poll_frame(&mut cx, Duration::ZERO) {
            for news in receiver.take(frame).expect("a frame that a receiver takes") {
                let News::Events(batch) = news else { continue };
                arrived.starts.extend(batch.items.starts);
                arrived.ends.extend(batch.items.ends);
                arrived.flags.extend(batch.items.flags);
                arrived.payload.extend(batch.items.payload);
                arrived.lengths.extend(batch.items.lengths);
                arrived.relations.iter_mut().zip(batch.items.relations).for_each(|(all, part)| all.extend(part));
            }
        }
        assert!(receiver.is_finished(), "to the end");
        assert_eq!(arrived, items, "each item with its values");
    }
}
