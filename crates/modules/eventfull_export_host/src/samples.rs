//! Samples as a table, for formats that take only tables.

use core::error::Error;
use core::fmt;

use eventfull_export_api::{
    CellsOwned, ChannelOwned, Clock, ColumnOwned, DataOwned, Kind, LossOwned, Place, Ratio, Role, Scale, ShapeOwned, Stored, TrackOwned,
};
use eventfull_export_module::{Cell, losses};

use crate::{Rows, Source, SourceError};

/// Samples as a table: the time of each frame, then a column per channel in its own unit. Where frames are missing, one row
/// at the first of them says so and the times go on behind them.
///
/// Times and scaled values stay exact where 64 bits of clock and 128 bits of number hold them. Where they do not, the losses
/// say so.
#[derive(Debug)]
pub struct SamplesTable<S> {
    samples: S,
    track: TrackOwned,
    channels: Vec<Column>,
    times: Times,
    rows: Rows,
    /// The block being written and the frame of it next.
    block: Option<(CellsOwned, usize)>,
    /// The next frame of the series.
    frame: u64,
}

/// Why samples cannot be shown as a table, or a fault in their blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SamplesError {
    /// The track is not of samples of a known type at a rate above 0.
    NotSamples,
    /// There is no channel.
    NoChannel,
    /// A block ends inside a frame.
    PartFrame {
        /// Its samples.
        samples: usize,
        /// The channels.
        channels: usize,
    },
    /// The time of a frame is beyond 64 bits of its clock.
    Time {
        /// The frame.
        frame: u64,
    },
}

impl fmt::Display for SamplesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSamples => write!(f, "the track is not of samples at a rate"),
            Self::NoChannel => write!(f, "there is no channel to write"),
            Self::PartFrame { samples, channels } => write!(f, "{samples} samples are no whole number of frames of {channels} channels"),
            Self::Time { frame } => write!(f, "the time of frame {frame} is beyond its clock"),
        }
    }
}

impl Error for SamplesError {}

impl<S: Source> SamplesTable<S> {
    /// The table of `samples`.
    ///
    /// # Errors
    ///
    /// [SamplesError] for a track that is not of samples, or has no channel.
    pub fn new(samples: S) -> Result<Self, SamplesError> {
        let of = samples.track();
        let ShapeOwned::Samples { channels, stored, rate, first, frames, missing } = &of.shape else {
            return Err(SamplesError::NotSamples);
        };
        if channels.is_empty() {
            return Err(SamplesError::NoChannel);
        }
        let stored = Kind::of(*stored).ok_or(SamplesError::NotSamples)?;
        let (clock, times) = Times::new(of.clock, *rate, *first, frames.unwrap_or(0)).ok_or(SamplesError::NotSamples)?;
        let as_columns: Vec<Column> = channels.iter().map(|channel| Column::new(channel.scale, stored)).collect();
        let time = ColumnOwned {
            name: "Time".to_owned(),
            unit: String::new(),
            description: "When the samples were taken.".to_owned(),
            role: Role::Start,
            kind: Kind::Time,
        };
        let columns: Vec<ColumnOwned> = core::iter::once(time).chain(channels.iter().zip(&as_columns).map(column)).collect();
        // Missing frames share a row, so the rows are known only without them.
        let rows = frames.filter(|_| *missing == Some(0));
        let building = Rows::new(&columns);
        let track = TrackOwned { clock, shape: ShapeOwned::Table { columns, rows }, ..of.clone() };
        Ok(Self {
            samples,
            track,
            channels: as_columns,
            times,
            rows: building,
            block: None,
            frame: 0,
        })
    }

    fn time(&self) -> Result<Cell<'static>, SamplesError> {
        self.times.at(self.frame).map(Cell::Time).ok_or(SamplesError::Time { frame: self.frame })
    }

    /// Adds the row of a gap of `missing` frames, if any, and passes it.
    fn gap(&mut self, missing: u64) -> Result<(), SourceError> {
        if missing > 0 {
            let lost = core::iter::repeat_n(Cell::NotRecorded, self.channels.len());
            let row: Vec<_> = core::iter::once(self.time()?).chain(lost).collect();
            self.rows.push(&row)?;
            self.frame = self.frame.saturating_add(missing);
        }
        Ok(())
    }

    /// Adds the frames of `cells` from `at` on while there is room; the first one not added.
    fn frames(&mut self, cells: &CellsOwned, mut at: usize) -> Result<usize, SourceError> {
        let channels = self.channels.len();
        let mut row = Vec::with_capacity(channels + 1);
        while !self.rows.is_full() && (at + 1) * channels <= cells.values.len() {
            row.clear();
            row.push(self.time()?);
            let of = |(n, column): (usize, &Column)| column.cell(Cell::of(Kind::F64, cells, at * channels + n));
            row.extend(self.channels.iter().enumerate().map(of));
            self.rows.push(&row)?;
            self.frame = self.frame.saturating_add(1);
            at += 1;
        }
        Ok(at)
    }
}

impl<S: Source> Source for SamplesTable<S> {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        while !self.rows.is_full() {
            let Some((cells, at)) = self.block.take() else {
                let Some(data) = self.samples.next()? else { break };
                let DataOwned::Samples { missing, values } = data else {
                    return Err(SamplesError::NotSamples.into());
                };
                let (samples, channels) = (values.len(), self.channels.len());
                if !samples.is_multiple_of(channels) {
                    return Err(SamplesError::PartFrame { samples, channels }.into());
                }
                self.gap(missing)?;
                self.block = Some((CellsOwned { states: vec![], values }, 0));
                continue;
            };
            let next = self.frames(&cells, at)?;
            if next * self.channels.len() < cells.values.len() {
                self.block = Some((cells, next));
            }
        }
        Ok(self.rows.take())
    }

    fn losses(&self) -> Vec<LossOwned> {
        let moved = |loss: LossOwned| match loss.place {
            Place::Part { track, part } => LossOwned {
                place: Place::Part { track, part: part.saturating_add(1) },
                ..loss
            },
            _ => loss,
        };
        let steps = self
            .times
            .rounded
            .then(|| losses::time_steps(Place::Part { track: 0, part: 0 }, "one tick of the clock"));
        let scaled = (1_u16..).zip(&self.channels).filter(|(_, column)| matches!(column, Column::Rounded { .. }));
        let scaled = scaled.map(|(part, _)| losses::scaled_to_double(Place::Part { track: 0, part }));
        self.samples.losses().into_iter().map(moved).chain(steps).chain(scaled).collect()
    }
}

/// The column of a channel.
pub(crate) fn column((channel, column): (&ChannelOwned, &Column)) -> ColumnOwned {
    ColumnOwned {
        name: channel.name.clone(),
        unit: channel.unit.clone(),
        description: channel.description.clone(),
        role: Role::Value,
        kind: column.kind(),
    }
}

/// The kind of samples as they are stored.
pub(crate) trait Of: Sized {
    fn of(stored: Stored) -> Option<Self>;
}

impl Of for Kind {
    fn of(stored: Stored) -> Option<Self> {
        let int = |min: i128, max: i128| Self::Int { min, max };
        Some(match stored {
            Stored::I8 => int(i8::MIN.into(), i8::MAX.into()),
            Stored::U8 => int(0, u8::MAX.into()),
            Stored::I16 => int(i16::MIN.into(), i16::MAX.into()),
            Stored::U16 => int(0, u16::MAX.into()),
            Stored::I24 => int(-(1 << 23), (1 << 23) - 1),
            Stored::I32 => int(i32::MIN.into(), i32::MAX.into()),
            Stored::U32 => int(0, u32::MAX.into()),
            Stored::I64 => int(i64::MIN.into(), i64::MAX.into()),
            Stored::U64 => int(0, u64::MAX.into()),
            Stored::F32 => Self::F32,
            Stored::F64 => Self::F64,
            Stored::Unknown(_) => return None,
        })
    }
}

/// How the samples of a channel become the cells of its column.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Column {
    /// They are the values.
    Stored(Kind),
    /// `(sample * factor + offset) / den`, exact. Every value is within `kind`.
    Exact { factor: i128, offset: i128, den: u64, kind: Kind },
    /// The scale as doubles.
    Rounded { factor: f64, offset: f64 },
}

impl Column {
    pub(crate) fn new(scale: Option<Scale>, stored: Kind) -> Self {
        match scale {
            None | Some(Scale { factor_num: 1, factor_den: 1, offset_num: 0, .. }) => Self::Stored(stored),
            Some(scale) => Self::exact(scale, stored).unwrap_or_else(|| Self::rounded(scale)),
        }
    }

    /// The scale over one denominator; none where a value of `stored` numbers would not fit.
    fn exact(scale: Scale, stored: Kind) -> Option<Self> {
        let Kind::Int { min, max } = stored else { return None };
        let (factor, factor_den) = reduced(scale.factor_num, scale.factor_den)?;
        let (offset, offset_den) = reduced(scale.offset_num, scale.offset_den)?;
        let den = factor_den.checked_mul(offset_den / gcd(factor_den, offset_den))?;
        let factor = factor.checked_mul((den / factor_den).into())?;
        let offset = offset.checked_mul((den / offset_den).into())?;
        let ends = [min, max].map(|end| end.checked_mul(factor)?.checked_add(offset));
        let [Some(a), Some(b)] = ends else { return None };
        let kind = if den == 1 {
            Kind::Int { min: a.min(b), max: a.max(b) }
        } else {
            Kind::Ratio { den }
        };
        Some(Self::Exact { factor, offset, den, kind })
    }

    #[expect(clippy::cast_precision_loss, reason = "the rounding is named as a loss")]
    fn rounded(scale: Scale) -> Self {
        Self::Rounded {
            factor: scale.factor_num as f64 / scale.factor_den as f64,
            offset: scale.offset_num as f64 / scale.offset_den as f64,
        }
    }

    pub(crate) const fn kind(&self) -> Kind {
        match self {
            Self::Stored(kind) | Self::Exact { kind, .. } => *kind,
            Self::Rounded { .. } => Kind::F64,
        }
    }

    /// The cell of a `sample`.
    #[expect(clippy::cast_precision_loss, reason = "the rounding is named as a loss")]
    pub(crate) fn cell<'c>(&self, sample: Cell<'c>) -> Cell<'c> {
        match (self, sample) {
            (Self::Exact { factor, offset, den: 1, .. }, Cell::Int(n)) => Cell::Int(n * factor + offset),
            (Self::Exact { factor, offset, den, .. }, Cell::Int(n)) => Cell::Ratio { num: n * factor + offset, den: *den },
            (Self::Rounded { factor, offset }, Cell::Int(n)) => Cell::F64((n as f64).mul_add(*factor, *offset)),
            (Self::Rounded { factor, offset }, Cell::F32(v)) => Cell::F64(f64::from(v).mul_add(*factor, *offset)),
            (Self::Rounded { factor, offset }, Cell::F64(v)) => Cell::F64(v.mul_add(*factor, *offset)),
            // a sample of another type than the track says does not fit its column, which the row then tells
            _ => sample,
        }
    }
}

/// The time of each frame in ticks: `first + frame * step / per`.
#[derive(Debug, Clone, Copy)]
struct Times {
    first: i64,
    step: u128,
    per: u128,
    /// Whether frames lie between two ticks.
    rounded: bool,
}

impl Times {
    /// A clock on which `frames` at `rate` from tick `first` of `clock` lie on whole ticks, and their times. Where none fits
    /// 64 bits it is `clock` itself, and the times are rounded. None for a rate or a clock of 0.
    fn new(clock: Clock, rate: Ratio, first: i64, frames: u64) -> Option<(Clock, Self)> {
        let (tick, rate) = (whole(clock.ticks_per_second)?, whole(rate)?);
        if let Some(times) = Self::exact(clock, tick, rate, first, frames) {
            return Some(times);
        }
        // ticks a frame: (tick.num / tick.den) / (rate.num / rate.den)
        let step = u128::from(tick.num) * u128::from(rate.den);
        let per = u128::from(tick.den) * u128::from(rate.num);
        let rounded = !step.is_multiple_of(per);
        Some((clock, Self { first, step, per, rounded }))
    }

    /// The slowest clock that has both the ticks of `clock` and the frames on whole ticks.
    fn exact(clock: Clock, tick: Ratio, rate: Ratio, first: i64, frames: u64) -> Option<(Clock, Self)> {
        let num = tick.num.checked_mul(rate.num / gcd(tick.num, rate.num))?;
        let den = gcd(tick.den, rate.den);
        // new ticks for one of `per`, a whole number because num and den are common multiple and divisor
        let ticks = |per: Ratio| (num / per.num).checked_mul(per.den / den);
        let scale = i64::try_from(ticks(tick)?).ok()?;
        let clock = Clock {
            ticks_per_second: Ratio { num, den },
            start: clock.start.checked_mul(scale)?,
            wall_zero: clock.wall_zero,
        };
        let times = Self {
            first: first.checked_mul(scale)?,
            step: ticks(rate)?.into(),
            per: 1,
            rounded: false,
        };
        times.at(frames)?;
        Some((clock, times))
    }

    /// The tick of `frame`, to the nearest; none beyond 64 bits.
    fn at(&self, frame: u64) -> Option<i64> {
        let ticks = (self.step.checked_mul(frame.into())?.checked_mul(2)?.checked_add(self.per)?) / self.per.checked_mul(2)?;
        self.first.checked_add_unsigned(ticks.try_into().ok()?)
    }
}

/// `ratio` in its lowest terms; none for one that is not above 0.
fn whole(ratio: Ratio) -> Option<Ratio> {
    let by = gcd(ratio.num, ratio.den);
    (ratio.num != 0 && ratio.den != 0).then(|| Ratio { num: ratio.num / by, den: ratio.den / by })
}

/// `num / den` in its lowest terms; none for a denominator of 0.
fn reduced(num: i64, den: u64) -> Option<(i128, u64)> {
    let by = gcd(num.unsigned_abs(), den);
    (den != 0).then(|| (i128::from(num) / i128::from(by), den / by))
}

pub(crate) const fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
