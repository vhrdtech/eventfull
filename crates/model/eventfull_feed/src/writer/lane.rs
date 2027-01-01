//! One track of an author on its way into a feed.

use std::collections::VecDeque;

use eventfull_feed_api::{Bad, EndOwned, Gap, GapCause, HowOwned, Late, Mark, Next, Part};
use eventfull_time::Tick;
use ww_tape::flag_runs::FLAG_RUN_LEN;
use ww_tape::series::is_gap;
use ww_tape::{ItemNum, Ratio64, SeriesGrid, TrackNum};

use super::bank::Bank;
use super::error::{Misuse, WriteError};
use super::written::Direction;
use crate::batch::{EVENT_COLUMNS, EventItems};
use crate::cut::{BLOCK_HEAD_MAX, Cut, CutLimits, CutPart, Cutter, Look};
use crate::flags::SampleFlags;
use crate::form::{TrackForm, TrackShape};
use crate::levels::LevelsBatch;
use crate::source::{Supply, SupplyBlock};
use crate::values::{FeedSample, SampleValues};
use crate::write::EventRef;

/// The items of a track that the other side did not take yet, and what was said of the track.
///
/// They are supplied in this order: the late count, the pieces, the open items as further pieces, the mark, the end. A
/// mark that items follow is not said: their starts say as much.
#[derive(Debug)]
pub(super) struct Lane {
    pub form: TrackForm,
    direction: Direction,
    /// Of a bank of digital signals: what stands for its blocks, gaps and marks
    bank: Option<Bank>,
    /// Blocks and gaps, in order without a hole
    pieces: VecDeque<Piece>,
    /// How many of them were supplied over this link
    supplied: usize,
    /// Items not cut into blocks yet, the last ones written
    open: Open,
    open_from: ItemNum,
    first_item: ItemNum,
    /// The author said where it begins
    begun: bool,
    /// Where the other side waits for its first item, before the author began it
    asked: Option<ItemNum>,
    next_item: ItemNum,
    /// Items before it are not kept
    kept_from: ItemNum,
    /// Items before it were supplied, over any link
    sent: ItemNum,
    last_tick: Option<i64>,
    /// The relation values of the last event of an output, empty after a gap
    last_relations: Vec<u64>,
    /// The grid of the next samples
    grid: Option<SeriesGrid>,
    /// The grid of the last sample
    last_grid: Option<SeriesGrid>,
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
    Samples {
        values: Option<SampleValues>,
        /// Those of `values`, counted from the first of them
        flags: SampleFlags,
    },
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
        Err(self.misuse(Misuse::TooLarge))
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
    /// A track that begins where the other side `asked`, or at item 0.
    pub fn new(form: TrackForm, direction: Direction, asked: Option<ItemNum>) -> Self {
        let open = match &form.shape {
            TrackShape::Events { stored, .. } => Open::Events(EventItems {
                relations: vec![Vec::new(); stored.iter().count()],
                ..EventItems::default()
            }),
            // a bank has no open items
            TrackShape::Series { .. } | TrackShape::Levels(_) => Open::Samples { values: None, flags: SampleFlags::default() },
        };
        let bank = matches!(form.shape, TrackShape::Levels(_)).then(Bank::default);
        let first_item = asked.unwrap_or(ItemNum::ZERO);
        Self {
            form,
            direction,
            bank,
            pieces: VecDeque::new(),
            supplied: 0,
            open,
            open_from: first_item,
            first_item,
            begun: false,
            asked,
            next_item: first_item,
            kept_from: first_item,
            sent: first_item,
            last_tick: None,
            last_relations: Vec::new(),
            grid: None,
            last_grid: None,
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

    pub fn is_bank(&self) -> bool {
        self.bank.is_some()
    }

    pub fn has_ended(&self) -> bool {
        self.end.now.is_some()
    }

    /// The first item gets number `first_item`, unless one was written: then `first_item` has to be the next. Where the
    /// other side waits for the first item already, it has to be that one.
    pub fn begin(&mut self, first_item: ItemNum) -> Result<ItemNum, WriteError> {
        if let Some(bank) = &mut self.bank {
            // a bank goes on by its time, and its changes are counted as they go
            bank.begin(first_item);
            return Ok(first_item);
        }
        let track = self.form.number;
        match self.asked {
            Some(asked) if asked > first_item => return Err(WriteError::Ahead { track, asked }),
            Some(asked) if asked < first_item => return Err(WriteError::Gone { track, asked }),
            _ => {}
        }
        if self.next_item != first_item {
            if self.next_item != self.first_item {
                return Err(self.misuse(Misuse::Begun));
            }
            self.start_at(first_item);
        }
        self.begun = true;
        Ok(first_item)
    }

    /// Nothing was written yet, and the first item gets number `first_item`.
    fn start_at(&mut self, first_item: ItemNum) {
        self.first_item = first_item;
        self.next_item = first_item;
        self.open_from = first_item;
        self.kept_from = first_item;
        self.sent = first_item;
        self.grid = None;
    }

    /// Whether it begins where the other side says: an input of which the author said and wrote nothing.
    fn begins_as_asked(&self) -> bool {
        self.direction == Direction::Inputs && !self.begun && self.next_item == self.first_item
    }

    /// The number of the next item.
    pub fn next_item(&self) -> ItemNum {
        self.next_item
    }

    /// Takes `item`. An output has to keep it within a block of `limits`, and to keep the order of its relations.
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
        // an input goes as it was recorded: its relations may start again
        let made = self.direction == Direction::Output;
        let mut relations = stored.iter().zip(item.relations.iter().zip(&self.last_relations));
        if made && relations.any(|(relation, (value, last))| value < last && monotone.contains(relation)) {
            return Err(here.misuse(Misuse::Order));
        }
        let size = EVENT_COLUMNS.saturating_add(size_of_val(item.relations)).saturating_add(item.payload.len());
        if made {
            here.fits(size, limits)?;
        }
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
        if made {
            self.last_relations.clear();
            self.last_relations.extend_from_slice(item.relations);
        }
        self.held = self.held.saturating_add(wide(size));
        Ok(())
    }

    /// The next samples are on `grid`: on the one before where it goes on at the same tick, else more than a period after
    /// the last sample. The other side takes no other start.
    pub fn start_samples(&mut self, grid: SeriesGrid, cutter: &mut Cutter) -> Result<(), WriteError> {
        let TrackShape::Series { period, .. } = self.form.shape else {
            return Err(self.misuse(Misuse::Kind));
        };
        let grid = self.next_grid(period, grid)?;
        self.cut(cutter)?;
        self.grid = Some(grid);
        Ok(())
    }

    /// The grid that the samples from the next one on get for `grid`.
    fn next_grid(&self, period: Ratio64, grid: SeriesGrid) -> Result<SeriesGrid, WriteError> {
        let tick = grid.tick(period, self.next_item).ok_or_else(|| self.misuse(Misuse::Overflow))?;
        if self.mark.now.is_some_and(|mark| tick < mark) {
            return Err(self.misuse(Misuse::Order));
        }
        let (Some(before), Some(last_tick)) = (self.last_grid, self.last_tick) else {
            return Ok(grid);
        };
        if before.same_grid(&grid) {
            Ok(grid)
        } else if before.tick(period, self.next_item) == Some(tick) {
            Ok(before.rescaled(grid.scale))
        } else if is_gap(period, last_tick, tick) {
            Ok(grid)
        } else {
            Err(self.misuse(Misuse::Order))
        }
    }

    /// Takes `values`, each sample with `flags`. One sample of an output has to go into a block of `limits` with its flags.
    pub fn push_flagged<T: FeedSample>(&mut self, values: &[T], flags: u32, limits: CutLimits) -> Result<(), WriteError> {
        let here = self.here();
        let (TrackShape::Series { shape, period }, Open::Samples { values: open, flags: flagged }) = (&self.form.shape, &mut self.open)
        else {
            return Err(here.misuse(Misuse::Kind));
        };
        let lanes = shape.lanes().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0);
        let Some(lanes) = lanes.filter(|_| shape.element.scalar() == T::SCALAR) else {
            return Err(here.misuse(Misuse::Kind));
        };
        if !values.len().is_multiple_of(lanes) {
            return Err(here.misuse(Misuse::Uneven));
        }
        if self.direction == Direction::Output {
            let run = if flags == 0 { 0 } else { FLAG_RUN_LEN };
            here.fits(lanes.saturating_mul(size_of::<T>()), limits)?;
            // its flags take bytes of the block, and are none of what its columns are counted as unpacked
            here.fits(
                lanes.saturating_mul(size_of::<T>()).saturating_add(run),
                CutLimits { unpacked_max: usize::MAX, ..limits },
            )?;
        }
        let count = values.len() / lanes;
        let Some(before_last) = count.checked_sub(1) else {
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
        // with a period below one tick two samples share one
        if self.last_tick.is_some_and(|last| first_tick < last) || self.mark.now.is_some_and(|m| first_tick < m) {
            return Err(here.misuse(Misuse::Order));
        }
        let from = open.as_ref().map_or(0, SampleValues::len) / lanes;
        match open.as_mut().map(T::of_mut) {
            Some(Some(open)) => open.extend_from_slice(values),
            // open values are of the element of the track, as these are
            Some(None) => return Err(here.misuse(Misuse::Kind)),
            None => *open = Some(T::wrap(values.to_vec())),
        }
        let size = flagged.size();
        flagged.push(from..from.saturating_add(count), flags);
        let grown = flagged.size().saturating_sub(size).saturating_add(size_of_val(values));
        self.next_item = next;
        self.last_tick = Some(last_tick);
        self.last_grid = Some(grid);
        self.held = self.held.saturating_add(wide(grown));
        Ok(())
    }

    /// Takes what a bank does in `batch`.
    pub fn push_levels(&mut self, batch: &LevelsBatch, cutter: &mut Cutter) -> Result<(), WriteError> {
        let Some(bank) = &mut self.bank else {
            return Err(self.misuse(Misuse::Kind));
        };
        self.held = self.held.saturating_add(bank.push(&self.form, batch, self.direction, cutter)?);
        Ok(())
    }

    pub fn gap(&mut self, gap: Gap, cutter: &mut Cutter) -> Result<(), WriteError> {
        if self.bank.is_none() && gap.items == 0 {
            return Err(WriteError::Refused(Bad::Empty(Part::Gap)));
        }
        if self.bank.is_some() != (gap.items == 0) || (self.bank.is_none() && gap.cause == GapCause::NotRecorded) {
            return Err(self.misuse(Misuse::Gap));
        }
        if let Some(bank) = &mut self.bank {
            self.held = self.held.saturating_add(bank.gap(gap.cause));
            return Ok(());
        }
        if gap.first_item != self.next_item {
            return Err(self.misuse(Misuse::Gap));
        }
        let next = gap.first_item.checked_add(gap.items).ok_or_else(|| self.misuse(Misuse::Overflow))?;
        self.cut(cutter)?;
        self.keep(Piece::Gap(gap, next));
        self.next_item = next;
        self.open_from = next;
        // what comes after items that are lost need not go on from those before them
        self.last_relations.clear();
        Ok(())
    }

    /// One before the last says nothing new.
    pub fn mark(&mut self, until: Tick) {
        if let Some(bank) = &mut self.bank {
            self.held = self.held.saturating_add(bank.mark(until.0));
            return;
        }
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
        self.bank.as_ref().is_some_and(Bank::waits)
            || self.late.waits()
            || self.supplied < self.pieces.len()
            || self.open_from < self.next_item
            || self.mark.waits()
            || self.end.waits()
    }

    pub fn supply(&mut self, cutter: &mut Cutter) -> Result<Option<Supply>, WriteError> {
        let track = self.form.number;
        if let Some(items) = self.late.news() {
            return Ok(Some(Supply::Late(Late { track, items })));
        }
        if let Some(bank) = &mut self.bank {
            if let Some(supply) = bank.supply(&self.form, self.direction, cutter)? {
                return Ok(Some(supply));
            }
            // the changes are counted as they were supplied over this link
            let items = bank.next_item();
            return Ok(self.end.news().flatten().map(|end| Supply::End(EndOwned { items, ..end })));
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

    /// The other side has everything before `next`.
    pub fn taken(&mut self, next: Next) {
        if let Some(bank) = &mut self.bank {
            self.held = self.held.saturating_sub(bank.taken(next.known_to));
        } else {
            self.items_taken(next.item);
        }
    }

    fn items_taken(&mut self, next_item: ItemNum) {
        while let Some(piece) = self.pieces.pop_front_if(|p| p.next_item() <= next_item) {
            self.held = self.held.saturating_sub(piece.size());
            self.supplied = self.supplied.saturating_sub(1);
            self.kept_from = piece.next_item();
        }
    }

    /// Whether the feed can go on at `asked`, None for the beginning.
    pub fn can_go_on(&self, asked: Option<Next>) -> Result<(), WriteError> {
        if let Some(bank) = &self.bank {
            return bank.can_go_on(&self.form, asked, self.direction);
        }
        let asked = asked.map_or(self.first_item, |next| next.item);
        let track = self.form.number;
        if self.begins_as_asked() {
            return Ok(());
        }
        if asked > self.sent {
            return Err(WriteError::Ahead { track, asked });
        }
        if asked < self.kept_from {
            return Err(WriteError::Gone { track, asked });
        }
        Ok(())
    }

    /// Goes on over a new link at item `asked`, checked before, or at the first item.
    ///
    /// With `smaller` everything kept is cut anew, to fit: an item that does not is an error of an output. After an error
    /// every item from there on is still kept.
    pub fn go_on(&mut self, asked: Option<Next>, wanted: Option<Vec<u32>>, cutter: &mut Cutter, smaller: bool) -> Result<(), WriteError> {
        if let Some(signals) = &wanted {
            self.form.check_wanted(signals).map_err(WriteError::Wanted)?;
        }
        if let Some(bank) = &mut self.bank {
            self.held = self.held.saturating_sub(bank.go_on(asked, wanted));
            self.late.again();
            self.end.again();
            return Ok(());
        }
        let asked = asked.map(|next| next.item);
        let from = asked.unwrap_or(self.first_item);
        self.asked = asked.filter(|_| self.begins_as_asked());
        if self.asked.is_some() {
            self.start_at(from);
        }
        self.items_taken(from);
        self.supplied = 0;
        self.mark.again();
        self.late.again();
        self.end.again();
        let cut_before = self.pieces.len();
        if smaller {
            self.cut(cutter)?;
        }
        let mut pieces = VecDeque::with_capacity(self.pieces.len());
        for (place, piece) in self.pieces.iter().enumerate() {
            match piece {
                Piece::Block(block) if (smaller && place < cut_before) || block.first_item < from => {
                    let items = block.first_item.max(from)..block.next_item;
                    let cut = cutter.chunk(&self.form, items, &block.bytes, Look::Head).map_err(WriteError::Cut)?;
                    pieces.extend(self.pieces_of(cut)?);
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

    /// The pieces of `cut`. Items too large for the other side are a gap in an input, and an error in an output.
    fn pieces_of(&self, cut: Cut) -> Result<Vec<Piece>, WriteError> {
        let track = self.form.number;
        let piece = |part| match part {
            CutPart::Block(block) => Ok(Piece::Block(block)),
            CutPart::TooLarge { items, .. } if self.direction == Direction::Output => {
                Err(Here { track, item: items.start }.misuse(Misuse::TooLarge))
            }
            CutPart::TooLarge { items, .. } => {
                let count = items.end.get().saturating_sub(items.start.get());
                Ok(Piece::Gap(
                    Gap {
                        track,
                        first_item: items.start,
                        items: count,
                        cause: GapCause::TooLarge,
                    },
                    items.end,
                ))
            }
        };
        cut.into_iter().map(piece).collect()
    }

    fn keep(&mut self, piece: Piece) {
        self.held = self.held.saturating_add(piece.size());
        self.pieces.push_back(piece);
    }

    /// Cuts the open items into pieces. After an error they are still open.
    fn cut(&mut self, cutter: &mut Cutter) -> Result<(), WriteError> {
        if self.open_from == self.next_item {
            return Ok(());
        }
        let (cut, size) = match (&self.open, self.grid) {
            (Open::Events(items), _) => (cutter.events(&self.form, self.open_from, items), items.size()),
            (Open::Samples { values: Some(values), flags }, Some(grid)) => {
                let cut = cutter.values(&self.form, (self.open_from, grid), (values, flags), 0);
                (cut, values.size().saturating_add(flags.size()))
            }
            // no sample is open without values and a grid
            (Open::Samples { .. }, _) => return Err(self.misuse(Misuse::NoStretch)),
        };
        let pieces = self.pieces_of(cut.map_err(WriteError::Cut)?)?;
        match &mut self.open {
            Open::Events(items) => items.clear(),
            Open::Samples { values, flags } => (*values, *flags) = (None, SampleFlags::default()),
        }
        self.open_from = self.next_item;
        self.held = self.held.saturating_sub(wide(size));
        for piece in pieces {
            self.keep(piece);
        }
        Ok(())
    }
}

/// `n` as the wide number it fits.
fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}
