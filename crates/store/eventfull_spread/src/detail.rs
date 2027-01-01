//! What is counted beside the spreads, by the kind of track: [Detail].

use eventfull_store::{JoinedReads, StoreError};

use crate::columns::{Columns, Fold as _, Mean, Starts, Stat};
use crate::spread::Spread;

/// Places along a grid's axis told apart at most; a longer axis has several cells to a place.
pub const PLACES_MAX: usize = 8192;
/// Rows of a grid's picture at most, of as many cells each.
pub const ROWS_MAX: usize = 128;
/// Samples read around the largest one.
pub const AROUND: usize = 401;

/// What a track of each kind is counted into beside its spreads.
#[derive(Debug, Clone)]
pub enum Detail {
    /// An events track.
    Items(Box<Items>),
    /// A series.
    Samples(Samples),
    /// A grid.
    Cells(Cells),
}

/// The items of an events track by their times.
#[derive(Debug, Clone)]
pub struct Items {
    pub(crate) lengths: Spread,
    pub(crate) quiet: Spread,
    pub(crate) starts: Columns<Starts>,
    pub(crate) fields: Columns<Stat>,
    /// The latest end so far
    pub(crate) end: Option<i64>,
    /// Items passed without their times
    unread: u64,
    /// Whether items were passed since the last one taken in
    broken: bool,
}

impl Items {
    pub(crate) fn new(fields: usize) -> Self {
        Self {
            lengths: Spread::default(),
            quiet: Spread::default(),
            starts: Columns::new(1, 1),
            fields: Columns::new(fields, 1),
            end: None,
            unread: 0,
            broken: false,
        }
    }

    /// Pass `unread` items that do not read, or with 0 items the run dropped: the quiet across them is not known.
    pub(crate) fn pass(&mut self, unread: u64) {
        self.unread += unread;
        self.broken = true;
    }

    /// Count `items` late items that do not read: the order of the others is known.
    pub(crate) fn lose(&mut self, items: u64) {
        self.unread += items;
    }

    /// Take in an item from tick `start` to `end` that comes after those before it; the column of each of its fields.
    #[expect(clippy::cast_precision_loss, reason = "a length past 2^53 ticks, rounded")]
    pub(crate) fn add(&mut self, start: i64, end: i64) -> &mut [Stat] {
        if let Some(last) = self.end
            && !self.broken
        {
            self.quiet.add((i128::from(start) - i128::from(last)).max(0) as f64);
        }
        self.broken = false;
        self.add_late(start, end)
    }

    /// Take in a late item, which lies anywhere among the others: the quiet around it is not known here.
    #[expect(clippy::cast_precision_loss, reason = "a length past 2^53 ticks, rounded")]
    pub(crate) fn add_late(&mut self, start: i64, end: i64) -> &mut [Stat] {
        self.lengths.add((i128::from(end) - i128::from(start)) as f64);
        self.end = Some(self.end.map_or(end, |last| last.max(end)));
        if let Some(column) = self.starts.at(start).first_mut() {
            column.add(end);
        }
        self.fields.at(start)
    }

    /// How long the items are, in ticks: 0 for an instant.
    pub fn lengths(&self) -> &Spread {
        &self.lengths
    }

    /// How long it is quiet before each item but the first, in ticks: from the latest end before it to its start, 0
    /// where they overlap. An item after some that were not read has none. The late items of a run still written are left
    /// out of it until the run is closed.
    pub fn quiet(&self) -> &Spread {
        &self.quiet
    }

    /// The items by the column they start in, one row.
    pub fn starts(&self) -> &Columns<Starts> {
        &self.starts
    }

    /// The fields' numbers by the column their item starts in, a row for each field, in columns of [Self::starts].
    pub fn fields(&self) -> &Columns<Stat> {
        &self.fields
    }

    /// The latest end of an item; None without one.
    pub fn end(&self) -> Option<i64> {
        self.end
    }

    /// Items that did not read, so nothing here counts them.
    pub fn unread(&self) -> u64 {
        self.unread
    }
}

/// The quiet between items counted anew over all of them in order: once late items came between those counted.
#[derive(Debug, Default)]
pub(crate) struct Quiet {
    /// The next place to look at
    at: u64,
    spread: Spread,
    /// The latest end so far; None before the first item and after some that do not read
    end: Option<i64>,
}

impl Quiet {
    /// Look at the next `places` places of `reads`; the whole once done.
    pub(crate) fn read_piece(&mut self, reads: &JoinedReads<'_>, places: u64) -> Result<Option<Spread>, StoreError> {
        let to = reads.end().min(self.at.saturating_add(places));
        while self.at < to {
            let read = reads.iter_times(self.at..to).and_then(|times| {
                for t in times {
                    let t = t?;
                    self.at = t.ordinal;
                    self.add(t.start, t.end);
                    self.at += 1;
                }
                self.at = to;
                Ok(())
            });
            match read {
                Ok(()) => {}
                Err(StoreError::Damaged(_)) => self.pass_damaged(reads, to)?,
                Err(e) => return Err(e),
            }
        }
        Ok((self.at >= reads.end()).then(|| core::mem::take(&mut self.spread)))
    }

    /// Look at the places up to `to` one by one, until one past the damage reads.
    fn pass_damaged(&mut self, reads: &JoinedReads<'_>, to: u64) -> Result<(), StoreError> {
        let mut is_past = false;
        while self.at < to {
            match reads.times(self.at) {
                Ok(Some(_)) if is_past => return Ok(()),
                Ok(Some(t)) => self.add(t.start, t.end),
                Ok(None) => {}
                Err(StoreError::Damaged(_)) => (self.end, is_past) = (None, true),
                Err(e) => return Err(e),
            }
            self.at += 1;
        }
        Ok(())
    }

    #[expect(clippy::cast_precision_loss, reason = "a length past 2^53 ticks, rounded")]
    fn add(&mut self, start: i64, end: i64) {
        if let Some(last) = self.end {
            self.spread.add((i128::from(start) - i128::from(last)).max(0) as f64);
        }
        self.end = Some(self.end.map_or(end, |last| last.max(end)));
    }
}

/// The samples of a series along time.
#[derive(Debug, Clone)]
pub struct Samples {
    pub(crate) columns: Columns<Stat>,
    pub(crate) largest: Vec<Option<Largest>>,
    /// Whether the element is of whole numbers, which have a least and a most
    pub(crate) limits: Option<(f64, f64)>,
    pub(crate) at_limit: Vec<u64>,
}

impl Samples {
    pub(crate) fn new(lanes: usize, ticks_min: u64, limits: Option<(f64, f64)>) -> Self {
        Self {
            columns: Columns::new(lanes, ticks_min),
            largest: vec![None; lanes],
            limits,
            at_limit: vec![0; lanes],
        }
    }

    /// The samples' numbers, a row for each value counted.
    pub fn columns(&self) -> &Columns<Stat> {
        &self.columns
    }

    /// The numbers of value `lane` over all columns.
    pub fn all(&self, lane: usize) -> Stat {
        let mut all = Stat::default();
        self.columns.iter().filter_map(|rows| rows.get(lane)).for_each(|s| all.fold(s));
        all
    }

    /// The sample of the largest magnitude in value `lane`, the first of several; None without a finite one.
    pub fn largest(&self, lane: usize) -> Option<&Largest> {
        self.largest.get(lane)?.as_ref()
    }

    /// The least and the most number the element can store; None for floats, which have none.
    pub fn limits(&self) -> Option<(f64, f64)> {
        self.limits
    }

    /// Samples of value `lane` that hold one of [Self::limits]: a signal may have gone past it.
    pub fn at_limit(&self, lane: usize) -> u64 {
        self.at_limit.get(lane).copied().unwrap_or(0)
    }
}

/// The sample of the largest magnitude, and those around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Largest {
    pub(crate) item: u64,
    pub(crate) value: f64,
    pub(crate) tick: i64,
    pub(crate) around: Vec<(i64, f64)>,
    /// The samples last read around it
    pub(crate) read: core::ops::Range<u64>,
}

impl Largest {
    /// Its number in the track.
    pub fn item(&self) -> u64 {
        self.item
    }

    /// What it is.
    pub fn value(&self) -> f64 {
        self.value
    }

    /// When it is.
    pub fn tick(&self) -> i64 {
        self.tick
    }

    /// It and the samples before and after it, [AROUND] in all where the track holds them, each with its tick.
    pub fn around(&self) -> &[(i64, f64)] {
        &self.around
    }
}

/// The cells of a grid along each of its fixed axes: of the first value counted of each cell.
#[derive(Debug, Clone)]
pub struct Cells {
    pub(crate) axes: Vec<Along>,
}

impl Cells {
    /// Each fixed axis, in the order of the definition.
    pub fn axes(&self) -> &[Along] {
        &self.axes
    }
}

/// A grid along one fixed axis, over all its other axes.
#[derive(Debug, Clone)]
pub struct Along {
    /// Cells of the axis
    cells: u32,
    pub(crate) places: Vec<Stat>,
    pub(crate) picture: Columns<Mean>,
}

impl Along {
    pub(crate) fn new(cells: u32, ticks_min: u64) -> Self {
        let places = cells.div_ceil(per(cells, PLACES_MAX));
        let rows = cells.div_ceil(per(cells, ROWS_MAX));
        Self {
            cells,
            places: vec![Stat::default(); places as usize],
            picture: Columns::new(rows as usize, ticks_min),
        }
    }

    /// Cells of the axis.
    pub fn cells(&self) -> u32 {
        self.cells
    }

    /// The numbers at each place along the axis, over all time.
    pub fn places(&self) -> &[Stat] {
        &self.places
    }

    /// Cells of the axis that share a place: 1 up to [PLACES_MAX] cells. The last place may have fewer.
    pub fn cells_per_place(&self) -> u32 {
        per(self.cells, PLACES_MAX)
    }

    /// The axis against time: a row for each [Self::cells_per_row] cells, from the axis' first.
    pub fn picture(&self) -> &Columns<Mean> {
        &self.picture
    }

    /// Cells of the axis that share a row of the picture. The last row may have fewer.
    pub fn cells_per_row(&self) -> u32 {
        per(self.cells, ROWS_MAX)
    }
}

/// Cells to a group, for `cells` in at most `groups_max` groups.
fn per(cells: u32, groups_max: usize) -> u32 {
    cells.div_ceil(u32::try_from(groups_max).unwrap_or(u32::MAX)).max(1)
}
