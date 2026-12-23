//! Samples at a rate to export: read in blocks, and as a table of a time column and a column per channel.

use eventfull_time::Tick;
use exact_units::Ratio64;

use crate::{Column, Fact, Head, HeadError, Kind, Rows, Source, SourceError, TimeBase, Value};

/// What samples are.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleHead {
    /// The series' name.
    pub title: String,
    /// A column per channel: its name, its unit and what its samples are.
    pub channels: Vec<Column>,
    /// Frames a second; a frame is a sample of every channel.
    pub rate: Ratio64,
    /// The nanoseconds from the Unix epoch to frame 0, where it has a date.
    pub wall_zero: Option<i64>,
    /// The frames, those missing included, where the source knows how many.
    pub frames: Option<u64>,
    /// Where it is from and how it was made.
    pub facts: Vec<Fact>,
}

/// The samples of a block, the channels of each frame side by side, in the type they were recorded in.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleValues {
    /// 16-bit integers.
    I16(Vec<i16>),
    /// 32-bit integers, also those of 24 bits.
    I32(Vec<i32>),
    /// 64-bit integers.
    I64(Vec<i64>),
    /// Single precision.
    F32(Vec<f32>),
    /// Double precision.
    F64(Vec<f64>),
}

impl SampleValues {
    /// Samples of all channels together.
    pub fn len(&self) -> usize {
        match self {
            Self::I16(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
        }
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Sample `n` as a cell; [Value::NotRecorded] past the end.
    fn value(&self, n: usize) -> Value {
        let value = match self {
            Self::I16(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::I32(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::I64(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::F32(v) => v.get(n).map(|v| Value::F32(*v)),
            Self::F64(v) => v.get(n).map(|v| Value::F64(*v)),
        };
        value.unwrap_or(Value::NotRecorded)
    }
}

/// A stretch of samples in a row.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// Frames not recorded between the block before and this one.
    pub missing: u64,
    /// The samples.
    pub values: SampleValues,
}

/// Samples read in blocks.
pub trait Samples: Send {
    /// What they are. It does not change while they are read.
    fn head(&self) -> &SampleHead;

    /// The next block, of the source's own bounded size; `None` at the end.
    ///
    /// # Errors
    ///
    /// Whatever stops the source from reading.
    fn next(&mut self) -> Result<Option<Block>, SourceError>;
}

/// Samples as a table: the time of each frame, then a column per channel. Where frames are missing, one row at the
/// first of them says so and the times go on behind them.
#[derive(Debug)]
pub struct SamplesTable<S> {
    samples: S,
    head: Head,
    /// The block being written and the frame of it next.
    block: Option<(Block, usize)>,
    /// The next frame of the series.
    frame: i64,
}

impl<S: Samples> SamplesTable<S> {
    /// The table of `samples`.
    ///
    /// # Errors
    ///
    /// [HeadError] for no channel, or more than a table has columns.
    pub fn new(samples: S) -> Result<Self, HeadError> {
        let of = samples.head();
        if of.channels.is_empty() {
            return Err(HeadError::NoColumn);
        }
        let time = Column {
            name: "Time".to_owned(),
            unit: String::new(),
            description: "When the samples were taken.".to_owned(),
            kind: Kind::Time,
        };
        let columns = core::iter::once(time).chain(of.channels.iter().cloned()).collect();
        let base = TimeBase { rate: of.rate, start: Tick(0), wall_zero: of.wall_zero };
        let head = Head::new(of.title.clone(), columns)?.with_facts(of.facts.clone())?.with_time(base);
        // Missing frames share a row, so the rows may be fewer.
        let head = match of.frames {
            Some(frames) => head.with_rows(frames),
            None => head,
        };
        Ok(Self { samples, head, block: None, frame: 0 })
    }

    fn channels(&self) -> usize {
        self.head.columns().len() - 1
    }

    /// Adds the row of the gap before a block of `missing` frames, if any, and passes it.
    fn gap(&mut self, missing: u64, rows: &mut Rows) -> Result<(), SourceError> {
        if missing > 0 {
            let lost = core::iter::repeat_n(Value::NotRecorded, self.channels());
            rows.push(core::iter::once(Value::Time(Tick(self.frame))).chain(lost))?;
            self.frame = self.frame.saturating_add_unsigned(missing);
        }
        Ok(())
    }
}

impl<S: Samples> Source for SamplesTable<S> {
    fn head(&self) -> &Head {
        &self.head
    }

    fn next(&mut self, rows: &mut Rows) -> Result<(), SourceError> {
        while rows.room() > 0 {
            let Some((block, at)) = self.block.take() else {
                let Some(block) = self.samples.next()? else { return Ok(()) };
                self.gap(block.missing, rows)?;
                self.block = Some((block, 0));
                continue;
            };
            let channels = self.channels();
            let end = (block.values.len() / channels).min(at + rows.room());
            for frame in at..end {
                let values = (0..channels).map(|channel| block.values.value(frame * channels + channel));
                rows.push(core::iter::once(Value::Time(Tick(self.frame))).chain(values))?;
                self.frame += 1;
            }
            if end < block.values.len() / channels {
                self.block = Some((block, end));
            }
        }
        Ok(())
    }
}
