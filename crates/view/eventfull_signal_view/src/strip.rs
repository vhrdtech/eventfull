//! Many signals as one strip: [ScopeStrip].

use std::ops::Range;
use std::sync::Arc;

use eventfull_signal::{ColumnsBuf, SignalRead};
use eventfull_time::Tick;
use eventfull_view::Piece;

use crate::LogicView;
use crate::lane::{column_shift, ticks_of};
use crate::look::has_unknown;
use crate::tile::{COLUMN_SHIFT_MAX, begins};

/// Most columns a strip keeps: where the view needs more, as over folded time, they are wider.
pub const STRIP_CELLS_MAX: usize = 1 << 14;

/// What some signal did in a cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Cell {
    is_known: bool,
    is_changed: bool,
    is_unknown: bool,
    has_gap: bool,
}

/// A stretch of a strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StripRun {
    /// Where it starts along the axis, in points.
    pub along0: f64,
    /// Where it ends.
    pub along1: f64,
    /// A signal changed in every column of it.
    pub is_changed: bool,
    /// A wire was at X, U, W or `-` in it.
    pub is_unknown: bool,
    /// A signal is not known in it.
    pub has_gap: bool,
}

/// What a strip is laid out over, and how much it may read at once.
#[derive(Debug, Clone, Copy)]
pub struct StripView<'a> {
    /// The view, as for a lane.
    pub view: LogicView<'a>,
    /// How many signals the strip is of.
    pub signals: usize,
    /// Most signals read by one layout: the next ones go on.
    pub reads_max: usize,
}

/// The columns of a strip: `2^shift` ticks each, from column `first`.
#[derive(Debug, Default, Clone)]
struct Cells {
    shift: u8,
    first: i64,
    cells: Vec<Cell>,
    /// The signals in them so far
    signals: usize,
}

impl Cells {
    fn range(&self) -> Range<i64> {
        let end = self.first.saturating_add(i64::try_from(self.cells.len()).unwrap_or(i64::MAX));
        self.first << self.shift..end.saturating_mul(1 << self.shift)
    }
}

/// Many signals as one strip that says where something changes or is unknown: what a folded scope shows.
///
/// It reads some signals a layout and shows what it has so far; [Self::is_whole] says when it has all.
#[derive(Debug, Default)]
pub struct ScopeStrip {
    shown: Cells,
    /// Read anew while the one shown stays, as signals still written go on
    making: Option<Cells>,
    /// What the signals were told up to when they were last read
    version: u64,
    runs: Vec<StripRun>,
    bounds: Vec<Tick>,
    columns: ColumnsBuf,
    is_away: bool,
    failed: usize,
}

impl ScopeStrip {
    /// Its stretches, in order.
    pub fn runs(&self) -> &[StripRun] {
        &self.runs
    }

    /// How many signals the picture shown has.
    pub fn signals_read(&self) -> usize {
        self.shown.signals
    }

    /// Whether the picture has every signal as it was told: another layout would read nothing.
    pub fn is_whole(&self, signals: usize) -> bool {
        self.making.is_none() && self.shown.signals >= signals && !self.is_away
    }

    /// Whether a signal is still on its way from another place: laid out again later it may be there.
    pub fn is_away(&self) -> bool {
        self.is_away
    }

    /// How many signals do not read.
    pub fn failed(&self) -> usize {
        self.failed
    }

    /// Lays the strip out; `signal` gives signal `i`, None for one that is not there. `version` counts what the signals
    /// were told: with another one they are read again.
    pub fn lay_out(&mut self, view: &StripView<'_>, version: u64, signal: impl Fn(usize) -> Option<Arc<dyn SignalRead>>) {
        self.runs.clear();
        let Some((shift, ticks)) = span_of(&view.view) else { return };
        let held = self.shown.range();
        let is_covered = self.shown.shift == shift && held.start <= ticks.start && ticks.end <= held.end;
        if !is_covered {
            self.shown = cells_around(shift, &ticks, std::mem::take(&mut self.shown.cells));
            self.making = None;
            self.failed = 0;
        } else if self.version != version && self.making.is_none() && self.shown.signals > 0 {
            self.making = Some(cells_around(shift, &ticks, Vec::new()));
            self.failed = 0;
        }
        if !is_covered || self.making.as_ref().is_some_and(|m| m.signals == 0) {
            self.version = version;
        }
        self.read(view, signal);
        for piece in view.view.axis.pieces() {
            if let Some(ticks) = ticks_of(&view.view, piece) {
                self.lay_out_piece(&view.view, piece, &ticks);
            }
        }
    }

    fn read(&mut self, view: &StripView<'_>, signal: impl Fn(usize) -> Option<Arc<dyn SignalRead>>) {
        self.is_away = false;
        let into = self.making.as_mut().unwrap_or(&mut self.shown);
        let step = 1_i64 << into.shift;
        self.bounds.clear();
        self.bounds
            .extend((0..).take(into.cells.len() + 1).map(|i| Tick(into.first.saturating_add(i).saturating_mul(step))));
        for _ in 0..view.reads_max {
            if into.signals >= view.signals {
                break;
            }
            if let Some(signal) = signal(into.signals) {
                let read = begins(&*signal).and_then(|begins| signal.columns(&self.bounds, &mut self.columns).map(|()| begins));
                match read {
                    Ok(begins) => fold(into, &self.columns, (&self.bounds, begins..signal.known_to().0)),
                    Err(e) if e.is_away() => {
                        self.is_away = true;
                        break;
                    }
                    Err(_) => self.failed += 1,
                }
            }
            into.signals += 1;
        }
        if self.making.as_ref().is_some_and(|m| m.signals >= view.signals)
            && let Some(made) = self.making.take()
        {
            self.shown = made;
        }
    }

    fn lay_out_piece(&mut self, view: &LogicView<'_>, piece: &Piece, ticks: &Range<i64>) {
        let Cells { shift, first, ref cells, .. } = self.shown;
        let from = usize::try_from((ticks.start >> shift) - first).unwrap_or(0);
        let to = usize::try_from(((ticks.end - 1) >> shift) - first + 1).unwrap_or(0).min(cells.len());
        let begun = self.runs.len();
        let along = |cell: i64| {
            let tick = Tick(cell << shift);
            let offset = view.axis.offset_of(view.clock, tick)?;
            Some(piece.along(offset).clamp(piece.along0, piece.along1))
        };
        for (cell, at) in cells.iter().zip(first..).take(to).skip(from) {
            if !cell.is_known && !cell.has_gap {
                continue;
            }
            let (Some(along0), Some(along1)) = (along(at), along(at + 1)) else {
                continue;
            };
            let Cell { is_changed, is_unknown, has_gap, .. } = *cell;
            let run = StripRun { along0, along1, is_changed, is_unknown, has_gap };
            let before = self.runs.iter_mut().skip(begun).next_back();
            match before.filter(|b| StripRun { along0: b.along0, along1: b.along1, ..run } == **b && b.along1 >= along0) {
                Some(before) => before.along1 = along1,
                None => self.runs.push(run),
            }
        }
    }
}

/// Puts a signal's columns in.
fn fold(into: &mut Cells, columns: &ColumnsBuf, (bounds, told): (&[Tick], Range<i64>)) {
    for ((cell, column), from) in into.cells.iter_mut().zip(columns.columns()).zip(bounds) {
        if from.0 >= told.end {
            break;
        }
        cell.is_known |= !column.seen.is_empty();
        cell.is_changed |= column.changed;
        cell.is_unknown |= has_unknown(column.seen);
        // what lies before a signal begins is no gap of the scope
        cell.has_gap |= column.gap && from.0 > told.start;
    }
}

/// The ticks the axis shows, folded time included, and how wide columns are so that not too many are kept.
fn span_of(view: &LogicView<'_>) -> Option<(u8, Range<i64>)> {
    let pieces = view.axis.pieces();
    let (start, end) = (ticks_of(view, pieces.first()?)?.start, ticks_of(view, pieces.last()?)?.end);
    let mut shift = column_shift(view)?;
    // half the window on either side is kept as well
    let fits = |shift: u8| (end.abs_diff(start) >> shift).saturating_mul(2) + 2 <= STRIP_CELLS_MAX as u64;
    while !fits(shift) && shift < COLUMN_SHIFT_MAX {
        shift += 1;
    }
    Some((shift, start..end))
}

/// Cells over `ticks` and half as many on either side, none read yet.
fn cells_around(shift: u8, ticks: &Range<i64>, mut cells: Vec<Cell>) -> Cells {
    let (from, to) = (ticks.start >> shift, ((ticks.end - 1) >> shift) + 1);
    let past = (to - from) / 2 + 1;
    let first = (from - past).max(i64::MIN >> shift);
    let end = (to + past).min((i64::MAX >> shift).saturating_add(1));
    cells.clear();
    cells.resize(usize::try_from(end - first).unwrap_or(0).min(2 * STRIP_CELLS_MAX), Cell::default());
    Cells { shift, first, cells, signals: 0 }
}
