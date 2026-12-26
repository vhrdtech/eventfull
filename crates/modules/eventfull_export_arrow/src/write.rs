//! The file being written, batch by batch.

use std::sync::Arc;

use arrow_array::{ArrayRef, RecordBatch, UInt16Array, UInt64Array};
use arrow_ipc::writer::FileWriter;
use eventfull_export_module::api::{BlockOwned, CellsOwned, DataOwned, LossKind, LossOwned, Place, Stored, ValuesOwned};
use eventfull_export_module::{End, OutFile, Result, Writer, bad_block, failed};
use serde_json::json;

use crate::plan::{Holds, Plan, Run};
use crate::table::{self, Rows};
use crate::{BATCH_BYTES_MAX, BATCH_ROWS_MAX, GAPS_MAX, samples};

/// Bytes of the columns `run` and `frame` in a row of samples.
const PLACE_BYTES: usize = 10;
/// The most bytes of a sample.
const SAMPLE_BYTES_MAX: usize = 8;

/// A file being written.
pub(crate) struct Open {
    file: FileWriter<OutFile>,
    plan: Plan,
    /// The run the rows held are of.
    run: u16,
    held: Held,
    /// The rows of each run written or held.
    rows: Vec<u64>,
    gaps: Gaps,
    /// Times that no column holds.
    lost: u64,
}

/// The rows of the next batch.
struct Held {
    columns: Columns,
    rows: usize,
    /// Bytes of their texts.
    bytes: usize,
    /// The most rows of a batch.
    rows_max: usize,
}

enum Columns {
    Samples {
        frames: Vec<u64>,
        channels: Vec<ValuesOwned>,
        stored: Stored,
        /// The frame that comes next.
        next: u64,
    },
    Rows(Rows),
}

/// The gaps found, each as its run, its first frame and its length.
#[derive(Default)]
struct Gaps {
    listed: Vec<(u16, u64, u64)>,
    count: u64,
    /// The frame the last gap of this run ends before.
    end: Option<u64>,
}

impl Held {
    fn of(run: &Run) -> Self {
        let (columns, row_bytes) = match &run.holds {
            Holds::Samples { channels, stored } => {
                let columns = Columns::Samples {
                    frames: Vec::new(),
                    channels: (0..*channels).map(|_| samples::empty(*stored)).collect(),
                    stored: *stored,
                    next: 0,
                };
                (columns, PLACE_BYTES + channels * SAMPLE_BYTES_MAX)
            }
            Holds::Rows(columns) => (Columns::Rows(Rows::new(columns)), (columns.len() + 1) * table::CELL_BYTES),
        };
        Self {
            columns,
            rows: 0,
            bytes: 0,
            rows_max: (BATCH_BYTES_MAX / row_bytes).clamp(1, BATCH_ROWS_MAX),
        }
    }

    /// Whether the batch is to be written. It depends on the rows alone, not on the blocks they came in.
    const fn is_full(&self) -> bool {
        self.rows >= self.rows_max || self.bytes >= BATCH_BYTES_MAX
    }

    /// The columns of the batch of run `run`; the next one is empty then.
    fn take(&mut self, run: u16) -> Result<Vec<ArrayRef>> {
        let mut arrays: Vec<ArrayRef> = vec![Arc::new(UInt16Array::from_value(run, self.rows))];
        match &mut self.columns {
            Columns::Samples { frames, channels, stored, .. } => {
                arrays.push(Arc::new(UInt64Array::from(core::mem::take(frames))));
                for channel in channels {
                    arrays.push(samples::array(core::mem::replace(channel, samples::empty(*stored)))?);
                }
            }
            Columns::Rows(rows) => arrays.extend(rows.take()),
        }
        (self.rows, self.bytes) = (0, 0);
        Ok(arrays)
    }
}

impl Gaps {
    /// Notes `length` frames of `run` not recorded from frame `first` on. A host may give a gap in pieces.
    fn add(&mut self, run: u16, first: u64, length: u64) {
        if self.end == Some(first) {
            // the last gap is in the list only where all of them are
            if self.listed.len() as u64 == self.count
                && let Some((_, _, held)) = self.listed.last_mut()
            {
                *held = held.saturating_add(length);
            }
        } else {
            self.count += 1;
            if self.listed.len() < GAPS_MAX {
                self.listed.push((run, first, length));
            }
        }
        self.end = Some(first.saturating_add(length));
    }
}

impl Open {
    pub(crate) fn new(plan: Plan, file: OutFile) -> Result<Self> {
        let first = plan.runs.first().ok_or_else(|| failed("The export has no run."))?;
        Ok(Self {
            file: FileWriter::try_new(file, &plan.schema).map_err(failed)?,
            run: 0,
            held: Held::of(first),
            rows: vec![0; plan.runs.len()],
            gaps: Gaps::default(),
            lost: 0,
            plan,
        })
    }

    /// Writes the rows held as a batch, if there are any.
    fn flush(&mut self) -> Result<()> {
        if self.held.rows == 0 {
            return Ok(());
        }
        let arrays = self.held.take(self.run)?;
        let batch = RecordBatch::try_new(Arc::clone(&self.plan.schema), arrays).map_err(failed)?;
        self.file.write(&batch).map_err(failed)
    }

    /// Ends the run before, and begins `run`.
    fn turn_to(&mut self, run: u16) -> Result<()> {
        self.flush()?;
        let next = self
            .plan
            .runs
            .get(usize::from(run))
            .ok_or_else(|| bad_block("A block of a run that is not there."))?;
        self.held = Held::of(next);
        self.run = run;
        self.gaps.end = None;
        Ok(())
    }

    /// Counts `rows` more rows held.
    fn count(&mut self, rows: usize) {
        self.held.rows += rows;
        if let Some(count) = self.rows.get_mut(usize::from(self.run)) {
            *count += rows as u64;
        }
    }

    /// Adds `values` after `missing` frames not recorded.
    fn samples(&mut self, missing: u64, values: &ValuesOwned) -> Result<()> {
        let too_many = || bad_block("More frames than can be counted.");
        let Columns::Samples { channels, next, .. } = &mut self.held.columns else {
            return Err(bad_block("The block holds samples, and its track none."));
        };
        let frames = values.len() / channels.len().max(1);
        if missing > 0 {
            self.gaps.add(self.run, *next, missing);
            *next = next.checked_add(missing).ok_or_else(too_many)?;
        }
        let mut from = 0;
        while from < frames {
            let Columns::Samples { frames: numbers, channels, next, .. } = &mut self.held.columns else {
                return Err(bad_block("The block holds samples, and its track none."));
            };
            let count = (frames - from).min(self.held.rows_max.saturating_sub(self.held.rows));
            let end = next.checked_add(count as u64).ok_or_else(too_many)?;
            samples::split(values, (from, count), channels)?;
            numbers.extend(*next..end);
            *next = end;
            from += count;
            self.count(count);
            if self.held.is_full() {
                self.flush()?;
            }
        }
        Ok(())
    }

    /// Adds the rows of `cells`.
    fn table(&mut self, cells: &[CellsOwned]) -> Result<()> {
        for row in 0..cells.first().map_or(0, |cells| cells.values.len()) {
            let (Columns::Rows(rows), Some(run)) = (&mut self.held.columns, self.plan.runs.get(usize::from(self.run))) else {
                return Err(bad_block("The block holds rows, and its track none."));
            };
            let Holds::Rows(columns) = &run.holds else {
                return Err(bad_block("The block holds rows, and its track none."));
            };
            let (bytes, lost) = rows.push(columns, (cells, row), &run.times)?;
            self.held.bytes += bytes;
            self.lost += lost;
            self.count(1);
            if self.held.is_full() {
                self.flush()?;
            }
        }
        Ok(())
    }
}

impl Writer for Open {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        if block.track != self.run {
            self.turn_to(block.track)?;
        }
        match &block.data {
            DataOwned::Samples { missing, values } => self.samples(*missing, values),
            DataOwned::Table(cells) => self.table(cells),
            _ => Err(bad_block("The block holds neither samples nor rows.")),
        }
    }

    fn end(&mut self) -> Result<End> {
        self.flush()?;
        self.file.write_metadata("eventfull.rows", json!(self.rows).to_string());
        self.file.write_metadata("eventfull.gap_count", self.gaps.count.to_string());
        self.file.write_metadata("eventfull.gaps", json!(self.gaps.listed).to_string());
        self.file.finish().map_err(failed)?;
        let lost = (self.lost > 0).then(|| LossOwned {
            place: Place::Export,
            kind: LossKind::NotHeld,
            text: format!("{} times are too far away for 64 bits of nanoseconds; they are null.", self.lost),
        });
        Ok(End::Done { losses: lost.into_iter().collect() })
    }
}
