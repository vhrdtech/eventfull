//! A signal in columns, for drawing it zoomed out: [Column], [ColumnsBuf].

use alloc::vec::Vec;

use eventfull_time::Tick;

use crate::bits::Place;
use crate::planes::ChangesBuf;
use crate::search::span;
use crate::{LevelSet, Levels, LevelsBuf, ReadError, Repeats, SignalInfo, SignalRead, Step};

/// What a signal did in one column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Column {
    /// It changed at a tick of the column.
    ///
    /// It is certain: a pulse in the column is never left out. In a column with a gap it may be a change that the gap
    /// hides on another wire.
    pub changed: bool,
    /// It is not known at some tick of the column, or just before it.
    pub gap: bool,
    /// The levels its wires had, from those just before the column on.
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

/// Columns filled from a signal's steps, in order.
struct Filling<'a> {
    bounds: &'a [Tick],
    out: &'a mut ColumnsBuf,
    width: u32,
    known_to: Tick,
    /// The column open
    at: usize,
    column: Column,
    first: LevelsBuf,
    is_first_known: bool,
    level: LevelsBuf,
    is_known: bool,
}

impl Filling<'_> {
    fn end(&self) -> Option<Tick> {
        self.bounds.get(self.at + 1).copied()
    }

    /// The levels are `level` from here on.
    fn set(&mut self, level: Levels<'_>) {
        self.level.set(level);
        self.is_known = true;
        self.column.seen = self.column.seen.union(level.seen(self.width));
        if !self.is_first_known {
            self.first.set(level);
            self.is_first_known = true;
        }
    }

    /// Whether the column open begins where the signal is known, or known not to be.
    fn is_open(&self) -> bool {
        self.end().is_some() && self.bounds.get(self.at).is_some_and(|start| *start < self.known_to)
    }

    /// Close every column that ends at `tick` or before.
    fn close_to(&mut self, tick: Tick) {
        while self.is_open() && self.end().is_some_and(|end| end <= tick) {
            self.close();
        }
    }

    /// Close the column open: the next one begins with what is known here.
    fn close(&mut self) {
        let first = self.is_first_known.then(|| self.first.levels());
        let last = self.is_known.then(|| self.level.levels());
        self.out.push(self.column, first, last);
        self.at += 1;
        self.column = Column { gap: !self.is_known, ..Column::default() };
        self.is_first_known = self.is_known;
        if self.is_known {
            self.first.set(self.level.levels());
            self.column.seen = self.level.levels().seen(self.width);
        }
    }

    /// The signal is not known over `gap`.
    fn lose(&mut self, gap: eventfull_time::TickSpan) {
        self.close_to(gap.start());
        self.is_known = false;
        self.column.gap = true;
        self.close_to(gap.end());
    }
}

/// [SignalRead::columns] by reading every change.
pub(crate) fn by_changes(signal: &(impl SignalRead + ?Sized), bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
    out.begin(signal.info());
    let (Some(start), Some(end)) = (bounds.first(), bounds.last()) else {
        return Ok(());
    };
    let range = span(*start, *end);
    let words = signal.info().words();
    let mut filling = Filling {
        bounds,
        out,
        width: signal.info().width.get(),
        known_to: signal.known_to(),
        at: 0,
        column: Column::default(),
        first: LevelsBuf::zeros(words),
        is_first_known: false,
        level: LevelsBuf::zeros(words),
        is_known: false,
    };
    let mut steps = signal.changes(range, Repeats::Last)?;
    loop {
        match steps.next()? {
            Step::Start { level: Some(level), .. } => filling.set(level),
            // a read of no tick tells of no gap
            Step::Start { level: None, .. } => filling.column.gap = true,
            Step::Changes(changes) => {
                for (tick, level) in changes.iter() {
                    filling.close_to(Tick(tick));
                    filling.column.changed = true;
                    filling.set(level);
                }
            }
            Step::Gap { span, then, .. } => {
                filling.lose(span);
                if let Some(level) = then {
                    filling.set(level);
                }
            }
            Step::Held(_) | Step::End(_) => break,
        }
    }
    drop(steps);
    while filling.is_open() {
        filling.close();
    }
    // those behind what is known
    while filling.end().is_some() {
        filling.at += 1;
        filling.out.push(Column::default(), None, None);
    }
    Ok(())
}
