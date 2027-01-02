//! Many signals as one strip: [ScopeStrip].

use std::ops::Range;
use std::sync::Arc;

use eventfull_signal::{ColumnsBuf, SignalRead};
use eventfull_time::Tick;
use eventfull_view::Piece;

use crate::lane::{Scale, column_shift, shift_of, ticks_of};
use crate::look::has_unknown;
use crate::route::{Ground, Hole};
use crate::tile::{COLUMN_SHIFT_MAX, begins};
use crate::{LogicView, SignalRoute};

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

/// A signal of a strip.
#[derive(Clone)]
pub struct StripSignal {
    /// The signal.
    pub signal: Arc<dyn SignalRead>,
    /// Its clock where it is not the view's.
    pub route: Option<Arc<SignalRoute>>,
}

impl From<Arc<dyn SignalRead>> for StripSignal {
    fn from(signal: Arc<dyn SignalRead>) -> Self {
        Self { signal, route: None }
    }
}

/// What the signals of a strip did, by columns of each clock they count.
#[derive(Debug, Default)]
struct Picture {
    /// The signals in it so far
    signals: usize,
    /// The columns of each clock, in the order the signals came in
    grids: Vec<Cells>,
    /// It was begun for a window, also where no signal is there yet
    is_begun: bool,
    /// The room of columns let go of
    room: Vec<Cell>,
}

/// The columns of the signals on one clock: `2^shift` ticks each, from column `first`.
#[derive(Debug, Default)]
struct Cells {
    /// The clock where it is not the view's
    route: Option<Arc<SignalRoute>>,
    shift: u8,
    first: i64,
    cells: Vec<Cell>,
    /// From where the first of its signals begins up to where the last is told
    told: Option<Range<i64>>,
}

impl Cells {
    fn range(&self) -> Range<i64> {
        let end = self.first.saturating_add(i64::try_from(self.cells.len()).unwrap_or(i64::MAX));
        self.tick(self.first)..self.tick(end)
    }

    /// The first tick of column `cell`.
    fn tick(&self, cell: i64) -> i64 {
        cell.saturating_mul(1 << self.shift)
    }

    /// Whether it has the columns that `view` shows; also where the view shows none of its clock.
    fn covers(&self, view: &LogicView<'_>) -> bool {
        let held = self.range();
        span_of(view, self.route.as_deref())
            .is_none_or(|(shift, ticks)| self.shift == shift && held.start <= ticks.start && ticks.end <= held.end)
    }
}

/// Many signals as one strip that says where something changes or is unknown: what a folded scope shows.
///
/// It reads some signals a layout and shows what it has so far; [Self::is_whole] says when it has all.
#[derive(Debug, Default)]
pub struct ScopeStrip {
    shown: Picture,
    /// Read anew while the one shown stays, as signals still written go on
    making: Option<Picture>,
    /// What the signals were told up to when they were last read
    version: u64,
    runs: Vec<StripRun>,
    /// The stretches of one clock, before they are joined with those of the others
    of_clock: Vec<StripRun>,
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

    /// The clocks of its signals that are not the view's.
    pub fn routes(&self) -> impl Iterator<Item = &Arc<SignalRoute>> {
        self.shown.grids.iter().filter_map(|g| g.route.as_ref())
    }

    /// How many signals do not read.
    pub fn failed(&self) -> usize {
        self.failed
    }

    /// Lays the strip out; `signal` gives signal `i`, None for one that is not there. `version` counts what the signals
    /// were told: with another one they are read again.
    ///
    /// Each signal is read in columns of its own clock, and signals of several clocks are joined where they lie on screen.
    pub fn lay_out<S: Into<StripSignal>>(&mut self, view: &StripView<'_>, version: u64, signal: impl Fn(usize) -> Option<S>) {
        self.runs.clear();
        if span_of(&view.view, None).is_none() {
            return;
        }
        let is_covered = self.shown.is_begun && self.shown.grids.iter().all(|g| g.covers(&view.view));
        if !is_covered {
            self.shown.restart();
            self.making = None;
            self.failed = 0;
        } else if self.version != version && self.making.is_none() && self.shown.signals > 0 {
            self.making = Some(Picture { is_begun: true, ..Picture::default() });
            self.failed = 0;
        }
        if !is_covered || self.making.as_ref().is_some_and(|m| m.signals == 0) {
            self.version = version;
        }
        self.read(view, signal);
        let Self { shown, runs, of_clock, .. } = self;
        for grid in &shown.grids {
            of_clock.clear();
            grid.lay_out(&view.view, of_clock);
            if runs.is_empty() {
                std::mem::swap(runs, of_clock);
            } else {
                *runs = joined(runs, of_clock);
            }
        }
    }

    fn read<S: Into<StripSignal>>(&mut self, view: &StripView<'_>, signal: impl Fn(usize) -> Option<S>) {
        self.is_away = false;
        let into = self.making.as_mut().unwrap_or(&mut self.shown);
        // which grid the bounds are of
        let mut bounds_of = None;
        for _ in 0..view.reads_max {
            if into.signals >= view.signals {
                break;
            }
            if let Some(StripSignal { signal, route }) = signal(into.signals).map(Into::into) {
                let at = into.grid(&view.view, route);
                let Some(grid) = into.grids.get_mut(at).filter(|g| !g.cells.is_empty()) else {
                    // nothing of its clock is in view
                    into.signals += 1;
                    continue;
                };
                if bounds_of.replace(at) != Some(at) {
                    self.bounds.clear();
                    let cells = (0..).take(grid.cells.len() + 1);
                    self.bounds.extend(cells.map(|i| Tick(grid.tick(grid.first.saturating_add(i)))));
                }
                let read = begins(&*signal).and_then(|begins| signal.columns(&self.bounds, &mut self.columns).map(|()| begins));
                match read {
                    Ok(begins) => fold(grid, &self.columns, (&self.bounds, begins..signal.known_to().0)),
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
}

impl Picture {
    /// Lets go of what was read, for another window.
    fn restart(&mut self) {
        self.signals = 0;
        self.is_begun = true;
        if let Some(grid) = self.grids.drain(..).next() {
            self.room = grid.cells;
        }
    }

    /// The place of the columns for the signals on `route`'s clock, made for what `view` shows where there are none yet;
    /// without a column where it shows nothing of that clock.
    fn grid(&mut self, view: &LogicView<'_>, route: Option<Arc<SignalRoute>>) -> usize {
        let is_of = |g: &Cells| match (&g.route, &route) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if let Some(at) = self.grids.iter().position(is_of) {
            return at;
        }
        let cells = std::mem::take(&mut self.room);
        let made = match span_of(view, route.as_deref()) {
            Some((shift, ticks)) => cells_around((route, shift), &ticks, cells),
            None => Cells { route, ..Cells::default() },
        };
        self.grids.push(made);
        self.grids.len() - 1
    }
}

impl Cells {
    /// Its stretches over `view`, in order, into `runs`.
    fn lay_out(&self, view: &LogicView<'_>, runs: &mut Vec<StripRun>) {
        if self.cells.is_empty() {
            return;
        }
        for piece in view.axis.pieces() {
            let begun = runs.len();
            match &self.route {
                None => {
                    if let Some(ticks) = ticks_of(view, piece) {
                        self.lay_out_ticks(&Scale { view, piece, ticks, part: None }, begun, runs);
                    }
                }
                Some(route) => {
                    route.grounds((view.axis, view.clock), piece, |ground| match ground {
                        Ground::Part(part) => {
                            let scale = Scale { view, piece, ticks: part.ticks.clone(), part: Some(&part) };
                            self.lay_out_ticks(&scale, begun, runs);
                        }
                        Ground::Hole(hole) => self.lay_out_hole(piece, &hole, begun, runs),
                    });
                }
            }
        }
    }

    fn lay_out_ticks(&self, scale: &Scale<'_>, begun: usize, runs: &mut Vec<StripRun>) {
        let Self { shift, first, ref cells, .. } = *self;
        let from = usize::try_from((scale.ticks.start >> shift) - first).unwrap_or(0);
        let to = usize::try_from(((scale.ticks.end - 1) >> shift) - first + 1).unwrap_or(0).min(cells.len());
        for (cell, at) in cells.iter().zip(first..).take(to).skip(from) {
            if !cell.is_known && !cell.has_gap {
                continue;
            }
            let Some((along0, along1)) = scale.along(self.tick(at), self.tick(at + 1)) else {
                continue;
            };
            let Cell { is_changed, is_unknown, has_gap, .. } = *cell;
            push(runs, begun, StripRun { along0, along1, is_changed, is_unknown, has_gap });
        }
    }

    /// A stretch the map has no tick for: a gap where a signal is told around it.
    fn lay_out_hole(&self, piece: &Piece, hole: &Hole, begun: usize, runs: &mut Vec<StripRun>) {
        if self.told.as_ref().is_some_and(|told| hole.is_within(told)) {
            let along = |s| piece.along(s).clamp(piece.along0, piece.along1);
            let (along0, along1) = (along(hole.span.0), along(hole.span.1));
            push(
                runs,
                begun,
                StripRun {
                    along0,
                    along1,
                    is_changed: false,
                    is_unknown: false,
                    has_gap: true,
                },
            );
        }
    }
}

/// Puts `run` behind `runs`: one with the last of those from `begun` on where it touches it and says the same.
fn push(runs: &mut Vec<StripRun>, begun: usize, run: StripRun) {
    let before = runs.iter_mut().skip(begun).next_back();
    match before.filter(|b| StripRun { along0: b.along0, along1: b.along1, ..run } == **b && b.along1 >= run.along0) {
        Some(before) => before.along1 = run.along1,
        None => runs.push(run),
    }
}

/// The stretches of `a` and `b` as one list, in order: each says what either of the two does there.
fn joined(a: &[StripRun], b: &[StripRun]) -> Vec<StripRun> {
    let mut ends: Vec<f64> = a.iter().chain(b).flat_map(|r| [r.along0, r.along1]).collect();
    ends.sort_unstable_by(f64::total_cmp);
    ends.dedup();
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut a, mut b) = (a.iter().peekable(), b.iter().peekable());
    for (&along0, &along1) in ends.iter().zip(ends.iter().skip(1)) {
        let over = [&mut a, &mut b].map(|runs| {
            while runs.next_if(|r| r.along1 <= along0).is_some() {}
            runs.peek().filter(|r| r.along0 <= along0).copied()
        });
        let run = StripRun {
            along0,
            along1,
            is_changed: false,
            is_unknown: false,
            has_gap: false,
        };
        let says = |run: StripRun, r: &StripRun| StripRun {
            is_changed: run.is_changed || r.is_changed,
            is_unknown: run.is_unknown || r.is_unknown,
            has_gap: run.has_gap || r.has_gap,
            ..run
        };
        if over.iter().any(Option::is_some) {
            push(&mut out, 0, over.into_iter().flatten().fold(run, says));
        }
    }
    out
}

/// Puts a signal's columns in.
fn fold(into: &mut Cells, columns: &ColumnsBuf, (bounds, told): (&[Tick], Range<i64>)) {
    let all = into.told.take();
    into.told = Some(all.map_or(told.clone(), |all| all.start.min(told.start)..all.end.max(told.end)));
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

/// The ticks of a clock the axis shows, folded time included, and how wide columns are so that not too many are kept; the
/// view's clock without a `route`. None where it shows none.
fn span_of(view: &LogicView<'_>, route: Option<&SignalRoute>) -> Option<(u8, Range<i64>)> {
    let pieces = view.axis.pieces();
    let (mut shift, ticks) = match route {
        None => {
            let (start, end) = (ticks_of(view, pieces.first()?)?.start, ticks_of(view, pieces.last()?)?.end);
            (column_shift(view)?, start..end)
        }
        Some(route) => {
            // the longest tick: no column is wider than a point
            let (mut per_tick, mut ticks) = (0.0_f64, None::<Range<i64>>);
            for piece in pieces {
                route.grounds((view.axis, view.clock), piece, |ground| {
                    if let Ground::Part(part) = ground {
                        per_tick = per_tick.max(part.per_tick.get());
                        let start = ticks.as_ref().map_or(part.ticks.start, |t| t.start);
                        ticks = Some(start..part.ticks.end);
                    }
                });
            }
            (shift_of(view.axis.s_per_px() / per_tick), ticks?)
        }
    };
    // half the window on either side is kept as well
    let fits = |shift: u8| (ticks.end.abs_diff(ticks.start) >> shift).saturating_mul(2) + 2 <= STRIP_CELLS_MAX as u64;
    while !fits(shift) && shift < COLUMN_SHIFT_MAX {
        shift += 1;
    }
    Some((shift, ticks))
}

/// Cells over `ticks` and half as many on either side, none read yet.
fn cells_around((route, shift): (Option<Arc<SignalRoute>>, u8), ticks: &Range<i64>, mut cells: Vec<Cell>) -> Cells {
    let (from, to) = (ticks.start >> shift, ((ticks.end - 1) >> shift) + 1);
    let past = (to - from) / 2 + 1;
    let first = from.saturating_sub(past).max(i64::MIN >> shift);
    let end = to.saturating_add(past).min((i64::MAX >> shift).saturating_add(1));
    cells.clear();
    cells.resize(usize::try_from(end - first).unwrap_or(0).min(2 * STRIP_CELLS_MAX), Cell::default());
    Cells { route, shift, first, cells, told: None }
}
