//! The columns of numbers: a series track, one sample a row. A missing number is NaN in a track of floats; in one of
//! whole numbers it is a sample with the flag [MISSING_FLAG], whose number is a stand-in that is never given out.
//!
//! A search for the least, the greatest and the first missing number of a stretch of rows ([Search]) goes down the
//! summaries of the track, a level at a time, and reads the samples of the few nodes that hold them.

use std::ops::Range;

use eventfull_core::{Element, TrackId};
use eventfull_store::sources::ProjectPieces;
use eventfull_store::{ChainReader, NumberBufs, RunReader, SummaryNode};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{ItemsOwned, TrackDefOwned, TrackKindOwned};

use super::track_of;
use crate::{DatasetError, MISSING_FLAG, SCAN_ROWS};

/// The type of the numbers of `def`, the track of the column `name`. Refused: any track that is not one number a row.
pub(super) fn element_of(def: &TrackDefOwned, name: &str) -> Result<Element, DatasetError> {
    let damaged = |how: &str| DatasetError::Damaged(format!("column {name:?}: {how}"));
    let (TrackKindOwned::Series(series), ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
        return Err(damaged("its track holds no numbers"));
    };
    if !series.axes.is_empty() || series.channels.0 != 1 || element.parts.0 != 1 {
        return Err(damaged("its track holds more than a number a row"));
    }
    if series.period != Ratio64::ONE {
        return Err(damaged("its track has not a number a row"));
    }
    element.element().ok_or_else(|| damaged("its numbers are of a type no column has"))
}

/// Where the samples of a column's track are: sample `i` is row `i`.
#[derive(Debug, Clone, Default)]
pub(super) struct Numbers {
    /// Stretches of samples of one scale each, rising
    stretches: Vec<(Range<u64>, Magnitude)>,
    /// Whether a flag says that a number is missing: they are whole numbers, which have no NaN
    flagged: bool,
}

impl Numbers {
    /// The samples of `track` in `run`, from its index: none is read. Refused: a sample that is not at its row.
    pub(super) fn of(run: &RunReader, track: TrackId, name: &str) -> Result<Self, DatasetError> {
        let (def, _) = track_of(run, track, name)?;
        let flagged = !element_of(def, name)?.is_float();
        let (timeline, _) = run.chain_of(track).series_timeline(track)?;
        let stretches = timeline.stretches().iter().map(|s| {
            let row = i64::try_from(s.first_item.get()).ok();
            if row.is_none() || s.grid.tick(Ratio64::ONE, s.first_item) != row {
                return Err(DatasetError::Damaged(format!("column {name:?}: its numbers are not one a row from the first")));
            }
            Ok((s.first_item.get()..s.end_item.get(), s.grid.scale))
        });
        Ok(Self {
            stretches: stretches.collect::<Result<_, _>>()?,
            flagged,
        })
    }

    /// The rows it has a number for, or NaN.
    pub(super) fn rows(&self) -> u64 {
        self.stretches.last().map_or(0, |(rows, _)| rows.end)
    }

    /// What a stored number of row `row` is worth in the column's unit.
    fn scale(&self, row: u64) -> Magnitude {
        let at = self.stretches.partition_point(|(rows, _)| rows.end <= row);
        self.stretches.get(at).map_or(Magnitude::ONE, |(_, scale)| *scale)
    }
}

/// A column of numbers in the run that holds it.
#[derive(Clone, Copy)]
pub(super) struct NumberColumn<'r> {
    pub chain: &'r ChainReader<ProjectPieces>,
    pub track: TrackId,
    pub name: &'r str,
    pub numbers: &'r Numbers,
}

impl NumberColumn<'_> {
    /// The numbers of the rows `rows`, in the column's unit, after those `out` has. An error where one of them does not
    /// read: nothing stands in for it.
    pub(super) fn read(&self, rows: Range<u64>, bufs: &mut NumberBufs, out: &mut Vec<f64>) -> Result<(), DatasetError> {
        let start = out.len();
        let mut next = rows.start;
        let mut whole = true;
        self.chain.visit_numbers(self.track, rows.clone(), bufs, &mut |first, part| {
            whole &= first == next;
            if whole {
                // a part is of one chunk, whose samples have one scale
                let scale = self.numbers.scale(first).to_f64();
                out.extend(part.iter().map(|v| v * scale));
                next += part.len() as u64;
            }
        })?;
        if !whole || next != rows.end {
            return Err(DatasetError::Damaged(format!(
                "column {:?}: not every number of the rows {} to {} reads",
                self.name,
                rows.start,
                rows.end.saturating_sub(1)
            )));
        }
        if self.numbers.flagged {
            let read = out.get_mut(start..).unwrap_or_default();
            self.chain.visit_flags(self.track, rows.clone(), &mut |run, flags| {
                if flags & MISSING_FLAG != 0 {
                    let from = run.start.max(rows.start) - rows.start;
                    let to = run.end.min(rows.end).saturating_sub(rows.start);
                    read.iter_mut().take(to as usize).skip(from as usize).for_each(|v| *v = f64::NAN);
                }
            })?;
        }
        Ok(())
    }
}

/// The rows of the least and the greatest finite number of a stretch, the first of equal ones, and of the first
/// missing number.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Extremes {
    pub least: Option<(f64, u64)>,
    pub most: Option<(f64, u64)>,
    pub missing: Option<u64>,
}

impl Extremes {
    /// Takes in the number of row `row`, after every row before it.
    pub(super) fn see(&mut self, row: u64, v: f64) {
        if v.is_nan() {
            self.missing.get_or_insert(row);
        } else if v.is_finite() {
            if self.least.is_none_or(|(least, _)| v < least) {
                self.least = Some((v, row));
            }
            if self.most.is_none_or(|(most, _)| v > most) {
                self.most = Some((v, row));
            }
        }
    }

    /// The rows it names, in no order.
    pub(super) fn rows(self) -> impl Iterator<Item = u64> {
        [self.least.map(|(_, row)| row), self.most.map(|(_, row)| row), self.missing].into_iter().flatten()
    }
}

/// Finds the [Extremes] of stretches of a column through the summaries of its track.
pub(super) struct Search<'r> {
    column: NumberColumn<'r>,
    /// The levels of its summaries, the finest first, each with the rows of a node; none where they do not say enough
    levels: Vec<(u8, u64)>,
    bufs: NumberBufs,
    values: Vec<f64>,
}

/// Where a number found so far is: in this row, or in one of these rows, which a finer level or the samples tell.
#[derive(Debug, Clone)]
enum Found {
    Row(u64),
    Within(Range<u64>),
}

/// What the nodes of one level say of a stretch.
#[derive(Default)]
struct Seen {
    least: Option<(f64, Found)>,
    most: Option<(f64, Found)>,
    /// Where the first missing number may be, in order: up to the first place that is sure
    missing: Vec<Found>,
}

impl Seen {
    fn number(&mut self, (least, most): (f64, f64), (at_least, at_most): (Found, Found)) {
        if self.least.as_ref().is_none_or(|(v, _)| least < *v) {
            self.least = Some((least, at_least));
        }
        if self.most.as_ref().is_none_or(|(v, _)| most > *v) {
            self.most = Some((most, at_most));
        }
    }

    fn missing(&mut self, at: Found) {
        if !matches!(self.missing.last(), Some(Found::Row(_))) {
            self.missing.push(at);
        }
    }

    /// Takes in a stretch after those before it, its rows known.
    fn add(&mut self, e: Extremes) {
        if let (Some((least, a)), Some((most, b))) = (e.least, e.most) {
            self.number((least, most), (Found::Row(a), Found::Row(b)));
        }
        if let Some(row) = e.missing {
            self.missing(Found::Row(row));
        }
    }
}

/// What a summary node says of its rows.
struct NodeSays {
    /// The least and the greatest number; none where every one is missing
    range: Option<(f64, f64)>,
    /// Whether a number may be missing
    missing: bool,
}

impl<'r> Search<'r> {
    /// A search in `column`, whose track is `def`.
    pub(super) fn new(column: NumberColumn<'r>, def: &TrackDefOwned) -> Result<Self, DatasetError> {
        let says_enough = match &def.kind {
            TrackKindOwned::Series(s) => s.summaries.as_ref().is_some_and(|spec| {
                let missing = if column.numbers.flagged { spec.stats.flags } else { spec.stats.sum };
                spec.stats.min && spec.stats.max && missing
            }),
            _ => false,
        };
        let levels = if says_enough { column.chain.series_levels(column.track)? } else { Vec::new() };
        Ok(Self { column, levels, bufs: NumberBufs::default(), values: Vec::new() })
    }

    /// The extremes of the rows `rows`: those a look at each of them finds.
    pub(super) fn extremes(&mut self, rows: Range<u64>) -> Result<Extremes, DatasetError> {
        self.down(rows, self.levels.len())
    }

    /// The extremes of `rows` by the finest `levels` levels.
    fn down(&mut self, rows: Range<u64>, levels: usize) -> Result<Extremes, DatasetError> {
        let Some(finer) = levels.checked_sub(1) else {
            return self.scan(rows);
        };
        let Some((level, _)) = self.levels.get(finer).copied().filter(|(_, node)| *node <= rows.end - rows.start) else {
            return self.down(rows, finer);
        };
        let read = self.column.chain.series_summaries(self.column.track, level, rows.clone())?;
        let mut seen = Seen::default();
        let mut next = rows.start;
        for node in &read.nodes {
            let within = node.first_item..node.first_item.saturating_add(node.items);
            // a node that reaches out of the rows also says what is there
            if within.start < next || within.end > rows.end || within.is_empty() {
                continue;
            }
            let Some(says) = self.says(node) else { continue };
            if next < within.start {
                seen.add(self.down(next..within.start, finer)?);
            }
            next = within.end;
            if let Some(range) = says.range {
                seen.number(range, (Found::Within(within.clone()), Found::Within(within.clone())));
            }
            if says.missing {
                seen.missing(Found::Within(within));
            }
        }
        if next < rows.end {
            seen.add(self.down(next..rows.end, finer)?);
        }
        self.settle(seen, rows, finer)
    }

    /// The row of each number of `seen`, which the finest `levels` levels tell where it is only known to be in a node.
    fn settle(&mut self, seen: Seen, rows: Range<u64>, levels: usize) -> Result<Extremes, DatasetError> {
        let mut found = Extremes::default();
        // a node often holds more than one of them
        let mut last: Option<(u64, Extremes)> = None;
        let mut look = |search: &mut Self, within: Range<u64>| -> Result<Extremes, DatasetError> {
            if let Some((_, e)) = last.filter(|(start, _)| *start == within.start) {
                return Ok(e);
            }
            let start = within.start;
            let e = search.down(within, levels)?;
            last = Some((start, e));
            Ok(e)
        };
        for at in seen.missing {
            found.missing = match at {
                Found::Row(row) => Some(row),
                Found::Within(within) => look(self, within)?.missing,
            };
            if found.missing.is_some() {
                break;
            }
        }
        if let Some((v, at)) = seen.least {
            found.least = match at {
                Found::Row(row) => Some((v, row)),
                Found::Within(within) => look(self, within)?.least,
            };
            if found.least.is_none_or(|(is, _)| is != v) {
                return self.scan(rows);
            }
        }
        if let Some((v, at)) = seen.most {
            found.most = match at {
                Found::Row(row) => Some((v, row)),
                Found::Within(within) => look(self, within)?.most,
            };
            if found.most.is_none_or(|(is, _)| is != v) {
                return self.scan(rows);
            }
        }
        Ok(found)
    }

    /// What `node` says; None where its rows have to be looked at: one holds an infinity, which hides the finite ones,
    /// or the stand-in of a missing number, or it counts on another scale than they do.
    fn says(&self, node: &SummaryNode) -> Option<NodeSays> {
        let stats = node.node.channels.first()?;
        let numbers = self.column.numbers;
        if node.node.scale != numbers.scale(node.first_item) || (numbers.flagged && stats.flags & MISSING_FLAG != 0) {
            return None;
        }
        let scale = node.node.scale.to_f64();
        let [least, _] = stats.min;
        let [most, _] = stats.max;
        let [sum, _] = stats.sum;
        let (least, most) = (least.as_f64() * scale, most.as_f64() * scale);
        // a missing number makes the sum NaN; so may finite ones past the range of a sum, which a look tells apart
        let missing = !numbers.flagged && sum.is_nan();
        let range = if least.is_nan() && most.is_nan() && missing {
            None
        } else if least.is_finite() && most.is_finite() && least <= most {
            Some((least, most))
        } else {
            return None;
        };
        Some(NodeSays { range, missing })
    }

    /// The extremes of `rows`, each looked at.
    fn scan(&mut self, rows: Range<u64>) -> Result<Extremes, DatasetError> {
        let mut found = Extremes::default();
        let mut from = rows.start;
        while from < rows.end {
            let to = from.saturating_add(SCAN_ROWS.get()).min(rows.end);
            self.values.clear();
            self.column.read(from..to, &mut self.bufs, &mut self.values)?;
            (from..to).zip(&self.values).for_each(|(row, v)| found.see(row, *v));
            from = to;
        }
        Ok(found)
    }
}
