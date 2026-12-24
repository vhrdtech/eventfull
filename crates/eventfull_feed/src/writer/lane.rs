//! One track of an author on its way into a feed.

use std::collections::VecDeque;

use eventfull_feed_api::{EndOwned, Gap, HowOwned, Late, Mark};
use eventfull_time::Tick;
use ww_tape::{ItemNum, SeriesGrid, TrackNum};

use super::error::{Misuse, WriteError};
use crate::batch::{EVENT_COLUMNS, EventItems};
use crate::cut::{CutError, CutLimits, Cutter};
use crate::form::{TrackForm, TrackShape};
use crate::source::{Supply, SupplyBlock};
use crate::values::{FeedSample, SampleValues};
use crate::write::EventRef;

/// The most that the head and the ends of a block with one item take, in bytes.
const BLOCK_HEAD_MAX: usize = 1024;

/// The items of a track that the other side did not take yet, and what was said of the track.
///
/// They are supplied in this order: the late count, the pieces, the open items as further pieces, the mark, the end. A
/// mark that items follow is not said: their starts say as much.
#[derive(Debug)]
pub(super) struct Lane {
    pub form: TrackForm,
    /// Blocks and gaps, in order without a hole
    pieces: VecDeque<Piece>,
    /// How many of them were supplied over this link
    supplied: usize,
    /// Items not cut into blocks yet, the last ones written
    open: Open,
    open_from: ItemNum,
    first_item: ItemNum,
    next_item: ItemNum,
    /// Items before it are not kept
    kept_from: ItemNum,
    /// Items before it were supplied, over any link
    sent: ItemNum,
    last_tick: Option<i64>,
    /// The relation values of the last event
    last_relations: Vec<u64>,
    grid: Option<SeriesGrid>,
    mark: Said<Option<i64>>,
    late: Said<u64>,
    end: Said<Option<EndOwned>>,
    /// It stands in the row of the lanes with something to supply
    pub queued: bool,
    /// The bytes it keeps
    pub held: u64,
}

/// What holds for a track, and what of it was supplied over this link.
#[derive(Debug, Default)]
struct Said<T> {
    now: T,
    supplied: T,
}

impl<T: Clone + Default + PartialEq> Said<T> {
    /// What holds, unless it was supplied. It counts as supplied then.
    fn news(&mut self) -> Option<T> {
        let news = self.waits().then(|| self.now.clone())?;
        self.supplied = news.clone();
        Some(news)
    }

    fn waits(&self) -> bool {
        self.now != self.supplied
    }

    fn again(&mut self) {
        self.supplied = T::default();
    }
}

#[derive(Debug, Clone)]
enum Piece {
    Block(SupplyBlock),
    Gap(Gap, ItemNum),
}

#[derive(Debug)]
enum Open {
    Events(EventItems),
    Samples(Option<SampleValues>),
}

/// Where something was written.
#[derive(Debug, Clone, Copy)]
struct Here {
    track: TrackNum,
    item: ItemNum,
}

impl Here {
    fn misuse(self, why: Misuse) -> WriteError {
        WriteError::Track { track: self.track, item: self.item, why }
    }

    /// Whether an item of `size` bytes goes into a block of its own, however badly it packs.
    fn fits(self, size: usize, limits: CutLimits) -> Result<(), WriteError> {
        if size <= limits.unpacked_max.min(limits.block_max.saturating_sub(BLOCK_HEAD_MAX)) {
            return Ok(());
        }
        Err(WriteError::Cut(CutError::TooLarge { track: self.track, item: self.item }))
    }
}

impl Piece {
    fn next_item(&self) -> ItemNum {
        match self {
            Self::Block(block) => block.next_item,
            Self::Gap(_, next) => *next,
        }
    }

    fn size(&self) -> u64 {
        let content = match self {
            Self::Block(block) => block.bytes.len(),
            Self::Gap(..) => 0,
        };
        wide(content.saturating_add(size_of::<Self>()))
    }
}

impl Lane {
    pub fn new(form: TrackForm) -> Self {
        let open = match &form.shape {
            TrackShape::Events { stored, .. } => Open::Events(EventItems {
                relations: vec![Vec::new(); stored.iter().count()],
                ..EventItems::default()
            }),
            TrackShape::Series { .. } => Open::Samples(None),
        };
        Self {
            form,
            pieces: VecDeque::new(),
            supplied: 0,
            open,
            open_from: ItemNum::ZERO,
            first_item: ItemNum::ZERO,
            next_item: ItemNum::ZERO,
            kept_from: ItemNum::ZERO,
            sent: ItemNum::ZERO,
            last_tick: None,
            last_relations: Vec::new(),
            grid: None,
            mark: Said::default(),
            late: Said::default(),
            end: Said::default(),
            queued: false,
            held: 0,
        }
    }

    /// The place of the next item.
    fn here(&self) -> Here {
        Here { track: self.form.number, item: self.next_item }
    }

    pub fn misuse(&self, why: Misuse) -> WriteError {
        self.here().misuse(why)
    }

    pub fn has_ended(&self) -> bool {
        self.end.now.is_some()
    }

    /// The number of its first item.
    pub fn first_item(&self) -> ItemNum {
        self.first_item
    }

    /// The first item gets number `first_item`, unless one was written: then `first_item` has to be the next.
    pub fn begin(&mut self, first_item: ItemNum) -> Result<ItemNum, WriteError> {
        if self.next_item == first_item {
            return Ok(first_item);
        }
        if self.next_item != self.first_item {
            return Err(self.misuse(Misuse::Begun));
        }
        self.first_item = first_item;
        self.next_item = first_item;
        self.open_from = first_item;
        self.kept_from = first_item;
        self.sent = first_item;
        self.grid = None;
        Ok(first_item)
    }

    /// The number of the next item.
    pub fn next_item(&self) -> ItemNum {
        self.next_item
    }

    /// Takes `item`, unless a block within `limits` cannot hold it.
    pub fn push(&mut self, item: EventRef<'_>, limits: CutLimits) -> Result<(), WriteError> {
        let here = self.here();
        let (TrackShape::Events { spans, flags, stored, monotone }, Open::Events(open)) = (&self.form.shape, &mut self.open) else {
            return Err(here.misuse(Misuse::Kind));
        };
        let kept = (*spans || item.end == item.start) && (*flags || item.flags == 0) && item.relations.len() == open.relations.len();
        if !kept {
            return Err(here.misuse(Misuse::Columns));
        }
        let start = item.start.0;
        if item.end < item.start || self.last_tick.is_some_and(|last| start < last) || self.mark.now.is_some_and(|m| start < m) {
            return Err(here.misuse(Misuse::Order));
        }
        let mut relations = stored.iter().zip(item.relations.iter().zip(&self.last_relations));
        if relations.any(|(relation, (value, last))| value < last && monotone.contains(relation)) {
            return Err(here.misuse(Misuse::Order));
        }
        let size = EVENT_COLUMNS.saturating_add(size_of_val(item.relations)).saturating_add(item.payload.len());
        here.fits(size, limits)?;
        let (Some(next), Ok(length)) = (self.next_item.checked_add(1), u32::try_from(item.payload.len())) else {
            return Err(here.misuse(Misuse::Overflow));
        };
        open.starts.push(start);
        open.ends.push(item.end.0);
        open.flags.push(item.flags);
        open.lengths.push(length);
        open.payload.extend_from_slice(item.payload);
        open.relations.iter_mut().zip(item.relations).for_each(|(column, value)| column.push(*value));
        self.next_item = next;
        self.last_tick = Some(start);
        self.last_relations.clear();
        self.last_relations.extend_from_slice(item.relations);
        self.held = self.held.saturating_add(wide(size));
        Ok(())
    }

    /// The next samples are on `grid`. Their place in time is checked with their values.
    pub fn start_samples(&mut self, grid: SeriesGrid, cutter: &mut Cutter) -> Result<(), WriteError> {
        if matches!(self.open, Open::Events(_)) {
            return Err(self.misuse(Misuse::Kind));
        }
        self.cut(cutter)?;
        self.grid = Some(grid);
        Ok(())
    }

    /// Takes `values`, unless a block within `limits` cannot hold one sample.
    pub fn push_samples<T: FeedSample>(&mut self, values: &[T], limits: CutLimits) -> Result<(), WriteError> {
        let here = self.here();
        let (TrackShape::Series { shape, period }, Open::Samples(open)) = (&self.form.shape, &mut self.open) else {
            return Err(here.misuse(Misuse::Kind));
        };
        let lanes = shape.lanes().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0);
        let Some(lanes) = lanes.filter(|_| shape.element.scalar() == T::SCALAR) else {
            return Err(here.misuse(Misuse::Kind));
        };
        if !values.len().is_multiple_of(lanes) {
            return Err(here.misuse(Misuse::Uneven));
        }
        here.fits(lanes.saturating_mul(size_of::<T>()), limits)?;
        let Some(before_last) = (values.len() / lanes).checked_sub(1) else {
            return Ok(());
        };
        let Some(grid) = self.grid else {
            return Err(here.misuse(Misuse::NoStretch));
        };
        let last = self.next_item.checked_add(wide(before_last));
        let ends = last.and_then(|last| Some((last.checked_add(1)?, grid.tick(*period, last)?)));
        let (Some(first_tick), Some((next, last_tick))) = (grid.tick(*period, self.next_item), ends) else {
            return Err(here.misuse(Misuse::Overflow));
        };
        if self.last_tick.is_some_and(|last| first_tick <= last) || self.mark.now.is_some_and(|m| first_tick < m) {
            return Err(here.misuse(Misuse::Order));
        }
        match open.as_mut().map(T::of_mut) {
            Some(Some(open)) => open.extend_from_slice(values),
            // open values are of the element of the track, as these are
            Some(None) => return Err(here.misuse(Misuse::Kind)),
            None => *open = Some(T::wrap(values.to_vec())),
        }
        self.next_item = next;
        self.last_tick = Some(last_tick);
        self.held = self.held.saturating_add(wide(size_of_val(values)));
        Ok(())
    }

    pub fn gap(&mut self, gap: Gap, cutter: &mut Cutter) -> Result<(), WriteError> {
        if gap.first_item != self.next_item {
            return Err(self.misuse(Misuse::Gap));
        }
        let next = gap.first_item.checked_add(gap.items).ok_or_else(|| self.misuse(Misuse::Overflow))?;
        self.cut(cutter)?;
        self.keep(Piece::Gap(gap, next));
        self.next_item = next;
        self.open_from = next;
        Ok(())
    }

    /// One before the last says nothing new.
    pub fn mark(&mut self, until: Tick) {
        self.mark.now = self.mark.now.max(Some(until.0));
    }

    /// One below the last says nothing new.
    pub fn late(&mut self, items: u64) {
        self.late.now = self.late.now.max(items);
    }

    /// The end of the track as it is now.
    pub fn ending(&self, how: HowOwned) -> EndOwned {
        EndOwned { track: self.form.number, items: self.next_item, how }
    }

    /// Ends the track. The same end again changes nothing.
    pub fn end(&mut self, end: EndOwned) -> Result<(), WriteError> {
        if self.end.now.as_ref().is_some_and(|before| *before != end) {
            return Err(self.misuse(Misuse::Ended));
        }
        self.end.now = Some(end);
        Ok(())
    }

    /// Whether there is something to supply.
    pub fn waits(&self) -> bool {
        self.late.waits() || self.supplied < self.pieces.len() || self.open_from < self.next_item || self.mark.waits() || self.end.waits()
    }

    pub fn supply(&mut self, cutter: &mut Cutter) -> Result<Option<Supply>, WriteError> {
        let track = self.form.number;
        if let Some(items) = self.late.news() {
            return Ok(Some(Supply::Late(Late { track, items })));
        }
        if self.supplied >= self.pieces.len() {
            self.cut(cutter)?;
        }
        if let Some(piece) = self.pieces.get(self.supplied) {
            self.supplied += 1;
            self.sent = self.sent.max(piece.next_item());
            return Ok(Some(match piece {
                Piece::Block(block) => Supply::Block(block.clone()),
                Piece::Gap(gap, _) => Supply::Gap(*gap),
            }));
        }
        if let Some(until) = self.mark.news().flatten() {
            return Ok(Some(Supply::Mark(Mark { track, until: Tick(until) })));
        }
        Ok(self.end.news().flatten().map(Supply::End))
    }

    /// The other side has every item before `next_item`.
    pub fn taken(&mut self, next_item: ItemNum) {
        while let Some(piece) = self.pieces.pop_front_if(|p| p.next_item() <= next_item) {
            self.held = self.held.saturating_sub(piece.size());
            self.supplied = self.supplied.saturating_sub(1);
            self.kept_from = piece.next_item();
        }
    }

    /// Whether the feed can go on at item `asked`.
    pub fn can_go_on(&self, asked: ItemNum) -> Result<(), WriteError> {
        let track = self.form.number;
        if asked > self.sent {
            return Err(WriteError::Ahead { track, asked });
        }
        if asked < self.kept_from {
            return Err(WriteError::Gone { track, asked });
        }
        Ok(())
    }

    /// Goes on over a new link at item `from`, checked before. With `smaller` the blocks are cut anew, to fit. After an
    /// error every item from `from` on is still kept.
    pub fn go_on(&mut self, from: ItemNum, cutter: &mut Cutter, smaller: bool) -> Result<(), WriteError> {
        self.taken(from);
        self.supplied = 0;
        self.mark.again();
        self.late.again();
        self.end.again();
        let mut pieces = VecDeque::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            match piece {
                Piece::Block(block) if smaller || block.first_item < from => {
                    let blocks = cutter.chunk(&self.form, block.first_item.max(from), &block.bytes);
                    pieces.extend(blocks.map_err(WriteError::Cut)?.into_iter().map(Piece::Block));
                }
                Piece::Gap(gap, next) if gap.first_item < from => {
                    // the gap goes past `from`, else it was taken
                    let items = next.get() - from.get();
                    pieces.push_back(Piece::Gap(Gap { first_item: from, items, ..*gap }, *next));
                }
                whole => pieces.push_back(whole.clone()),
            }
        }
        let size = |pieces: &VecDeque<Piece>| pieces.iter().map(Piece::size).fold(0, u64::saturating_add);
        self.held = self.held.saturating_sub(size(&self.pieces)).saturating_add(size(&pieces));
        self.pieces = pieces;
        self.kept_from = self.kept_from.max(from);
        Ok(())
    }

    fn keep(&mut self, piece: Piece) {
        self.held = self.held.saturating_add(piece.size());
        self.pieces.push_back(piece);
    }

    /// Cuts the open items into blocks. After an error they are still open.
    fn cut(&mut self, cutter: &mut Cutter) -> Result<(), WriteError> {
        if self.open_from == self.next_item {
            return Ok(());
        }
        let (blocks, size) = match (&self.open, self.grid) {
            (Open::Events(items), _) => (cutter.events(&self.form, self.open_from, items), items.size()),
            (Open::Samples(Some(values)), Some(grid)) => (cutter.values(&self.form, (self.open_from, grid), values, 0), values.size()),
            // no sample is open without values and a grid
            (Open::Samples(_), _) => return Err(self.misuse(Misuse::NoStretch)),
        };
        let blocks = blocks.map_err(WriteError::Cut)?;
        match &mut self.open {
            Open::Events(items) => items.clear(),
            Open::Samples(values) => *values = None,
        }
        self.open_from = self.next_item;
        self.held = self.held.saturating_sub(wide(size));
        for block in blocks {
            self.keep(Piece::Block(block));
        }
        Ok(())
    }
}

/// `n` as the wide number it fits.
fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}
