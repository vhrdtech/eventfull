//! How samples as a device delivers them are stored on a series track: the track's element and scale for each format,
//! bytes into the element's numbers and back.

use eventfull_audio_in::{Format, SampleKind};
use eventfull_core::TrackId;
use eventfull_store::read::ChainReader;
use eventfull_store::{ProjectPieces, SeriesWriter, StoreError};
use exact_units::Magnitude;
use ww_tape::{Element, ElementDesc, Sample};

use crate::error::RecordError;

/// The container of a format, as the numbers of a series track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    /// 8 bits, unsigned around 128: the track holds them less 128.
    I8,
    I16,
    /// 24 bits packed in 3 bytes: the track holds them at the top of 32.
    I24,
    I32,
    F32,
    F64,
}

impl Form {
    /// The form of `format`'s samples.
    pub(crate) fn of(format: &Format) -> Result<Self, RecordError> {
        match (format.kind, format.container.get()) {
            (SampleKind::Int, 8) => Ok(Self::I8),
            (SampleKind::Int, 16) => Ok(Self::I16),
            (SampleKind::Int, 24) => Ok(Self::I24),
            (SampleKind::Int, 32) => Ok(Self::I32),
            (SampleKind::Float, 32) => Ok(Self::F32),
            (SampleKind::Float, 64) => Ok(Self::F64),
            _ => Err(RecordError::Format { format: *format }),
        }
    }

    /// The track's element.
    pub(crate) fn element(self) -> ElementDesc {
        match self {
            Self::I8 => ElementDesc::of(Element::I8),
            Self::I16 => ElementDesc::of(Element::I16),
            Self::I24 | Self::I32 => ElementDesc::of(Element::I32),
            Self::F32 => ElementDesc::of(Element::F32),
            Self::F64 => ElementDesc::of(Element::F64),
        }
    }

    /// What a stored number is worth, full scale being 1.
    pub(crate) fn scale(self) -> Magnitude {
        let bits = match self {
            Self::I8 => -7,
            Self::I16 => -15,
            Self::I24 | Self::I32 => -31,
            Self::F32 | Self::F64 => return Magnitude::ONE,
        };
        Magnitude::new(1, 1, 0, bits, 0)
    }
}

/// The numbers of one block, kept between blocks so a recording allocates none once its blocks stop growing.
#[derive(Debug)]
pub(crate) enum Numbers {
    I8(Vec<i8>),
    I16(Vec<i16>),
    I24(Vec<i32>),
    I32(Vec<i32>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Numbers {
    /// No numbers yet, of `form`.
    pub(crate) const fn new(form: Form) -> Self {
        match form {
            Form::I8 => Self::I8(Vec::new()),
            Form::I16 => Self::I16(Vec::new()),
            Form::I24 => Self::I24(Vec::new()),
            Form::I32 => Self::I32(Vec::new()),
            Form::F32 => Self::F32(Vec::new()),
            Form::F64 => Self::F64(Vec::new()),
        }
    }

    /// Appends `bytes`, whole frames as the device delivered them, to `series` with `flags`.
    pub(crate) fn push(&mut self, series: &mut SeriesWriter, bytes: &[u8], flags: u32) -> Result<(), StoreError> {
        match self {
            Self::I8(v) => push(series, v, (bytes, flags), |[a]: [u8; 1]| (a ^ 0x80).cast_signed()),
            Self::I16(v) => push(series, v, (bytes, flags), i16::from_le_bytes),
            Self::I24(v) => push(series, v, (bytes, flags), |[a, b, c]| i32::from_le_bytes([0, a, b, c])),
            Self::I32(v) => push(series, v, (bytes, flags), i32::from_le_bytes),
            Self::F32(v) => push(series, v, (bytes, flags), f32::from_le_bytes),
            Self::F64(v) => push(series, v, (bytes, flags), f64::from_le_bytes),
        }
    }

    /// The frames of `track` numbered `frames`, as the device delivered them: each chunk's bytes to `f` with its first
    /// frame's number.
    pub(crate) fn read(&mut self, from: &Stored<'_>, f: &mut dyn FnMut(u64, &[u8])) -> Result<(), StoreError> {
        match self {
            Self::I8(v) => read(from, v, |a| [a.cast_unsigned() ^ 0x80], f),
            Self::I16(v) => read(from, v, i16::to_le_bytes, f),
            Self::I24(v) => read(
                from,
                v,
                |x: i32| {
                    let [_, a, b, c] = x.to_le_bytes();
                    [a, b, c]
                },
                f,
            ),
            Self::I32(v) => read(from, v, i32::to_le_bytes, f),
            Self::F32(v) => read(from, v, f32::to_le_bytes, f),
            Self::F64(v) => read(from, v, f64::to_le_bytes, f),
        }
    }
}

/// Frames of a series track to read.
pub(crate) struct Stored<'a> {
    pub chain: &'a ChainReader<ProjectPieces>,
    pub track: TrackId,
    pub frames: Option<core::ops::Range<u64>>,
}

fn push<T: Sample + Send + Sync + 'static, const N: usize>(
    series: &mut SeriesWriter,
    numbers: &mut Vec<T>,
    (bytes, flags): (&[u8], u32),
    number: impl Fn([u8; N]) -> T,
) -> Result<(), StoreError> {
    numbers.clear();
    let (samples, _) = bytes.as_chunks::<N>();
    numbers.extend(samples.iter().map(|b| number(*b)));
    series.push_flagged(numbers, flags)
}

fn read<T: Sample, const N: usize>(
    from: &Stored<'_>,
    numbers: &mut Vec<T>,
    bytes_of: impl Fn(T) -> [u8; N],
    f: &mut dyn FnMut(u64, &[u8]),
) -> Result<(), StoreError> {
    let mut bytes = Vec::new();
    let visited = from.chain.visit_samples(from.track, from.frames.clone(), numbers, |first, values, _suspect| {
        bytes.clear();
        bytes.extend(values.iter().flat_map(|v| bytes_of(*v)));
        f(first, &bytes);
    })?;
    visited.stopped.map_or(Ok(()), |damage| Err(StoreError::Damaged(damage)))
}
