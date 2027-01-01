//! A signal in columns, for drawing it zoomed out: [Column], [ColumnsBuf].

use alloc::vec::Vec;

use eventfull_time::Tick;

use crate::bits::Place;
use crate::planes::ChangesBuf;
use crate::search::span;
use crate::{LevelSet, Levels, LevelsBuf, ReadError, Repeats, SignalCursor, SignalInfo, SignalRead, Step};

/// What a signal did in one column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Column {
    /// It changed at a tick of the column.
    ///
    /// It is certain: a pulse in the column is never left out. In a column with a gap it may be a change that the gap
    /// hides on another wire. Changes within one tick may count that end at the level before it.
    pub changed: bool,
    /// It is not known at some tick of the column, or just before it.
    pub gap: bool,
    /// The levels its wires had, from those just before the column on; those within one tick may count too.
    pub seen: LevelSet,
}

/// The levels of all wires at one end of each column, where they are known.
#[derive(Debug, Clone, Default)]
struct Ends {
    levels: ChangesBuf,
    is_known: Vec<bool>,
}

impl Ends {
    fn clear(&mut self, words: usize) {
        self.levels = ChangesBuf::new(words);
        self.is_known.clear();
    }

    /// The next column's; None where they are not known.
    fn push(&mut self, level: Option<Levels<'_>>, unknown: &LevelsBuf) {
        self.is_known.push(level.is_some());
        self.levels.push(0, level.unwrap_or(unknown.levels()));
    }

    fn get(&self, i: usize) -> Option<Levels<'_>> {
        self.is_known.get(i).copied().unwrap_or(false).then(|| self.levels.levels(i))
    }
}

/// A signal in columns, see [SignalRead::columns].
#[derive(Debug, Clone, Default)]
pub struct ColumnsBuf {
    columns: Vec<Column>,
    first: Ends,
    last: Ends,
    /// Levels of zeros, held in place of those not known
    unknown: LevelsBuf,
    /// The levels of joined parts, by column
    joining: Vec<Joining>,
}

/// The ends of a column as parts are put together.
#[derive(Debug, Clone)]
struct Joining {
    first: Option<LevelsBuf>,
    last: Option<LevelsBuf>,
}

impl ColumnsBuf {
    /// The columns.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The levels just before column `i`, or where the signal is not known there, the first known in it.
    ///
    /// None where there are none. A reader may leave them out in a column that changed or has a gap.
    pub fn first(&self, i: usize) -> Option<Levels<'_>> {
        self.first.get(i)
    }

    /// The levels at the end of column `i`; None where they are not known. A reader may leave them out in a column that
    /// changed or has a gap.
    pub fn last(&self, i: usize) -> Option<Levels<'_>> {
        self.last.get(i)
    }

    /// Hold no column, of a signal `info` from now on.
    pub fn begin(&mut self, info: &SignalInfo) {
        self.columns.clear();
        self.first.clear(info.words());
        self.last.clear(info.words());
        self.unknown = LevelsBuf::zeros(info.words());
    }

    /// Append `column` with the levels at its two ends, None where they are not told.
    pub fn push(&mut self, column: Column, first: Option<Levels<'_>>, last: Option<Levels<'_>>) {
        self.columns.push(column);
        self.first.push(first, &self.unknown);
        self.last.push(last, &self.unknown);
    }

    /// Hold `count` columns of a joined signal `info`, no part put in yet.
    pub(crate) fn begin_join(&mut self, info: &SignalInfo, count: usize) {
        self.begin(info);
        self.columns.resize(count, Column::default());
        let zeros = LevelsBuf::zeros(info.words());
        self.joining.clear();
        self.joining.resize(count, Joining { first: Some(zeros.clone()), last: Some(zeros) });
    }

    /// Put the columns of a part in at `place`.
    pub(crate) fn join(&mut self, part: &Self, place: &Place) {
        for (i, ((column, ends), own)) in self.columns.iter_mut().zip(&mut self.joining).zip(&part.columns).enumerate() {
            column.changed |= own.changed;
            column.gap |= own.gap;
            column.seen = column.seen.union(own.seen);
            for (held, own) in [(&mut ends.first, part.first(i)), (&mut ends.last, part.last(i))] {
                match (held.as_mut(), own) {
                    (Some(held), Some(own)) => place.put(own, held),
                    _ => *held = None,
                }
            }
        }
    }

    /// Every part is in: the columns over `bounds` from `known_to` on are not known yet.
    pub(crate) fn end_join(&mut self, bounds: &[Tick], known_to: Tick) {
        let joining = core::mem::take(&mut self.joining);
        for ((ends, column), start) in joining.iter().zip(&mut self.columns).zip(bounds) {
            let is_known = *start < known_to;
            if !is_known {
                *column = Column::default();
            }
            // the first levels known of each part need not be of one time
            let is_whole = is_known && !column.gap;
            let first = ends.first.as_ref().filter(|_| is_whole);
            let last = ends.last.as_ref().filter(|_| is_known);
            self.first.push(first.map(LevelsBuf::levels), &self.unknown);
            self.last.push(last.map(LevelsBuf::levels), &self.unknown);
        }
    }
}

/// Columns filled in order of time: what [SignalRead::columns] is made with by a reader that need not read every change.
///
/// Say what the signal is or that it is not known just before the first column, then what it did.
#[derive(Debug)]
pub struct ColumnsFill<'a> {
    bounds: &'a [Tick],
    out: &'a mut ColumnsBuf,
    width: u32,
    known_to: Tick,
    /// The column open
    at: usize,
    column: Column,
    first: LevelsBuf,
    is_first_known: bool,
    /// The levels just before the column are left out for good
    is_first_left_out: bool,
    level: LevelsBuf,
    is_known: bool,
    /// Changes were passed whose last level was not said
    is_passed: bool,
}

impl<'a> ColumnsFill<'a> {
    /// The columns of `signal` over `bounds`, into `out`.
    pub fn new(signal: &(impl SignalRead + ?Sized), bounds: &'a [Tick], out: &'a mut ColumnsBuf) -> Self {
        out.begin(signal.info());
        let words = signal.info().words();
        Self {
            bounds,
            out,
            width: signal.info().width.get(),
            known_to: signal.known_to(),
            at: 0,
            column: Column::default(),
            first: LevelsBuf::zeros(words),
            is_first_known: false,
            is_first_left_out: false,
            level: LevelsBuf::zeros(words),
            is_known: false,
            is_passed: false,
        }
    }

    /// The end of the column open; None behind the last.
    pub fn end(&self) -> Option<Tick> {
        self.bounds.get(self.at + 1).copied()
    }

    /// The levels are `level` from here on, by no change.
    pub fn state(&mut self, level: Levels<'_>) {
        self.level.set(level);
        self.is_known = true;
        self.is_passed = false;
        self.column.seen = self.column.seen.union(level.seen(self.width));
        if !self.is_first_known && !self.is_first_left_out {
            self.first.set(level);
            self.is_first_known = true;
        }
    }

    /// The levels change to `level` at `tick`.
    pub fn change(&mut self, tick: Tick, level: Levels<'_>) {
        self.close_to(tick);
        self.column.changed = true;
        self.state(level);
    }

    /// Changes in the column open, from levels known on and to those of `seen`. What they end with is to be said by
    /// [Self::state] before the column closes, unless [Self::is_last].
    pub fn pass(&mut self, seen: LevelSet) {
        self.column.changed = true;
        self.column.seen = self.column.seen.union(seen);
        self.is_passed = true;
    }

    /// Changes on both sides of the end of the column open, whose levels just there are not said: the column closes, the
    /// next one changed and had the levels of `after`. [Self::pass] told of those before.
    pub fn pass_end(&mut self, after: LevelSet) {
        debug_assert!(self.is_passed, "the changes before the end are passed first");
        let first = self.is_first_known.then(|| self.first.levels());
        self.out.push(self.column, first, None);
        self.at += 1;
        self.column = Column { changed: true, gap: false, seen: after };
        self.is_first_known = false;
        self.is_first_left_out = true;
    }

    /// Take the steps of `steps` to their end: a read over the next part of the bounds' range.
    ///
    /// # Errors
    ///
    /// Those of the read; the columns are then of no use.
    pub fn take(&mut self, steps: &mut dyn SignalCursor) -> Result<(), ReadError> {
        loop {
            match steps.next()? {
                Step::Start { level: Some(level), .. } => self.state(level),
                // a read of no tick tells of no gap
                Step::Start { level: None, .. } => self.begin_unknown(),
                Step::Changes(changes) => {
                    for (tick, level) in changes.iter() {
                        self.change(Tick(tick), level);
                    }
                }
                Step::Gap { span, then, .. } => {
                    self.lose(span);
                    if let Some(level) = then {
                        self.state(level);
                    }
                }
                Step::Held(_) | Step::End(_) => return Ok(()),
            }
        }
    }

    /// Whether changes were passed whose last level was not said.
    pub fn is_passed(&self) -> bool {
        self.is_passed
    }

    /// Whether no column known in part follows the one open.
    pub fn is_last(&self) -> bool {
        self.end().is_none_or(|end| end >= self.known_to) || self.at + 2 >= self.bounds.len()
    }

    /// The signal is not known just before the first column.
    pub fn begin_unknown(&mut self) {
        self.column.gap = true;
    }

    /// Whether the column open begins where the signal is known, or known not to be.
    fn is_open(&self) -> bool {
        self.end().is_some() && self.bounds.get(self.at).is_some_and(|start| *start < self.known_to)
    }

    /// Close every column that ends at `tick` or before.
    pub fn close_to(&mut self, tick: Tick) {
        while self.is_open() && self.end().is_some_and(|end| end <= tick) {
            self.close();
        }
    }

    /// Close the column open: the next one begins with what is known here.
    fn close(&mut self) {
        debug_assert!(!self.is_passed || self.is_last(), "the levels behind passed changes were not said");
        let first = self.is_first_known.then(|| self.first.levels());
        let last = (self.is_known && !self.is_passed).then(|| self.level.levels());
        self.out.push(self.column, first, last);
        self.at += 1;
        self.column = Column { gap: !self.is_known, ..Column::default() };
        self.is_first_known = self.is_known;
        self.is_first_left_out = false;
        if self.is_known {
            self.first.set(self.level.levels());
            self.column.seen = self.level.levels().seen(self.width);
        }
    }

    /// The signal is not known over `gap`.
    pub fn lose(&mut self, gap: eventfull_time::TickSpan) {
        self.close_to(gap.start());
        self.is_known = false;
        self.is_passed = false;
        self.column.gap = true;
        self.close_to(gap.end());
    }

    /// Nothing more is said: close the columns left, those behind what is known as columns of nothing.
    pub fn finish(mut self) {
        while self.is_open() {
            self.close();
        }
        while self.end().is_some() {
            self.at += 1;
            self.out.push(Column::default(), None, None);
        }
    }
}

/// [SignalRead::columns] by reading every change.
pub fn by_changes(signal: &(impl SignalRead + ?Sized), bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
    let mut fill = ColumnsFill::new(signal, bounds, out);
    let (Some(start), Some(end)) = (bounds.first(), bounds.last()) else {
        return Ok(());
    };
    fill.take(&mut *signal.changes(span(*start, *end), Repeats::Last)?)?;
    fill.finish();
    Ok(())
}
