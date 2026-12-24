//! Samples at a rate to export: read in blocks, and as a table of a time column and a column per channel.

use core::fmt;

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
    /// The type every sample is recorded in, the same for all channels.
    pub stored: SampleType,
    /// Frames a second; a frame is a sample of every channel.
    pub rate: Ratio64,
    /// The nanoseconds from the Unix epoch to frame 0, where it has a date.
    pub wall_zero: Option<i64>,
    /// The frames, those missing included, where the source knows how many.
    pub frames: Option<u64>,
    /// The frames missing among them, where the source knows how many.
    pub missing: Option<u64>,
    /// Where it is from and how it was made.
    pub facts: Vec<Fact>,
}

/// The type samples are recorded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleType {
    /// Signed, 8 bits.
    I8,
    /// Unsigned, 8 bits.
    U8,
    /// Signed, 16 bits.
    I16,
    /// Unsigned, 16 bits.
    U16,
    /// Signed, 24 bits, given as [SampleValues::I32] within -2^23 to 2^23 - 1.
    I24,
    /// Signed, 32 bits.
    I32,
    /// Unsigned, 32 bits.
    U32,
    /// Signed, 64 bits.
    I64,
    /// Unsigned, 64 bits.
    U64,
    /// Single precision.
    F32,
    /// Double precision.
    F64,
}

impl SampleType {
    /// Every type, for a test of each.
    pub const ALL: [Self; 11] = [
        Self::I8,
        Self::U8,
        Self::I16,
        Self::U16,
        Self::I24,
        Self::I32,
        Self::U32,
        Self::I64,
        Self::U64,
        Self::F32,
        Self::F64,
    ];

    /// Whether `values` are of this type.
    pub fn is_of(self, values: &SampleValues) -> bool {
        match values {
            SampleValues::I8(_) => self == Self::I8,
            SampleValues::U8(_) => self == Self::U8,
            SampleValues::I16(_) => self == Self::I16,
            SampleValues::U16(_) => self == Self::U16,
            SampleValues::I32(_) => matches!(self, Self::I24 | Self::I32),
            SampleValues::U32(_) => self == Self::U32,
            SampleValues::I64(_) => self == Self::I64,
            SampleValues::U64(_) => self == Self::U64,
            SampleValues::F32(_) => self == Self::F32,
            SampleValues::F64(_) => self == Self::F64,
        }
    }
}

/// The samples of a block, the channels of each frame side by side, in the type they were recorded in.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleValues {
    /// Signed 8-bit integers.
    I8(Vec<i8>),
    /// Unsigned 8-bit integers.
    U8(Vec<u8>),
    /// Signed 16-bit integers.
    I16(Vec<i16>),
    /// Unsigned 16-bit integers.
    U16(Vec<u16>),
    /// Signed 32-bit integers, also those of 24 bits.
    I32(Vec<i32>),
    /// Unsigned 32-bit integers.
    U32(Vec<u32>),
    /// Signed 64-bit integers.
    I64(Vec<i64>),
    /// Unsigned 64-bit integers.
    U64(Vec<u64>),
    /// Single precision.
    F32(Vec<f32>),
    /// Double precision.
    F64(Vec<f64>),
}

impl SampleValues {
    /// Samples of all channels together.
    pub fn len(&self) -> usize {
        match self {
            Self::I8(v) => v.len(),
            Self::U8(v) => v.len(),
            Self::I16(v) => v.len(),
            Self::U16(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::U32(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::U64(v) => v.len(),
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
            Self::I8(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::U8(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::I16(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::U16(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::I32(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::U32(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::I64(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
            Self::U64(v) => v.get(n).map(|v| Value::Int(i128::from(*v))),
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

impl Block {
    /// The frames of the block, those missing before it not counted.
    ///
    /// # Errors
    ///
    /// [BlockError] when the samples are of another type than `head` says, or do not fill the last frame.
    pub fn frames(&self, head: &SampleHead) -> Result<u64, BlockError> {
        if !head.stored.is_of(&self.values) {
            return Err(BlockError::Type(head.stored));
        }
        let (samples, channels) = (self.values.len() as u64, head.channels.len() as u64);
        match (samples.checked_div(channels), samples.checked_rem(channels)) {
            (Some(frames), Some(0)) => Ok(frames),
            _ => Err(BlockError::PartFrame { samples, channels }),
        }
    }
}

/// A block that is not what its head says: a fault of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    /// Its samples are not of the type named.
    Type(SampleType),
    /// Its samples end inside a frame.
    PartFrame { samples: u64, channels: u64 },
}

impl fmt::Display for BlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type(stored) => write!(f, "a block of samples is not of the type {stored:?} its series has"),
            Self::PartFrame { samples, channels } => write!(f, "{samples} samples are no whole number of frames of {channels} channels"),
        }
    }
}

impl core::error::Error for BlockError {}

/// Samples read in blocks, on the thread they were opened on: a reader of the store does not move to another.
pub trait Samples {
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
