//! How samples as a device delivers them are stored on a series track: the track's element and scale for each format,
//! bytes into the element's numbers and back.
//!
//! An integer sample is stored as its valid bits: the container's value shifted down by `container - valid`, sign kept,
//! in the narrowest element that holds them (24 valid bits in 32 take an `i32` whose top 8 bits only repeat the sign,
//! which the series' delta coding packs away). The bits shifted out are padding and should be zero; a block with any set
//! is marked ([Pushed::padded]), never stored as if they were not. A reader shifts the numbers back up into the
//! container, so the bytes it rebuilds are the device's wherever the padding was zero. Floats are stored as delivered.
//!
//! Runs of eventfull 0.113 stored the container instead, 24-bit samples at the top of an `i32`; their samples' track
//! names no `valid` dimension, and they are read as written ([Form::legacy]).

use eventfull_audio_in::{Format, SampleKind};
use eventfull_core::TrackId;
use eventfull_store::read::ChainReader;
use eventfull_store::{ProjectPieces, SeriesWriter, StoreError};
use exact_units::Magnitude;
use ww_tape::{Element, ElementDesc, Sample};

use crate::error::RecordError;

/// The dimension of the samples' track that names the bits a sample takes in a frame.
pub(crate) const CONTAINER_DIMENSION: &str = "container";

/// The dimension of the samples' track that names a sample's valid bits, which the track holds.
pub(crate) const VALID_DIMENSION: &str = "valid";

/// The number type of a series track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    I8,
    I16,
    I32,
    F32,
    F64,
}

/// How the samples of a format sit on a series track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Form {
    /// The track's numbers.
    kind: Kind,
    /// Bytes a sample takes in a frame.
    container: usize,
    /// Bits a stored number is shifted down from the container's value: `container - valid`.
    shift: u8,
    /// A packed 24-bit sample stored at the top of 32, as eventfull 0.113 did.
    top: bool,
    /// Bits of a stored number that carry the sample, sign included; 0 for a float.
    bits: u8,
}

impl Form {
    /// The form a recorder stores `format`'s samples in: integers as their valid bits.
    pub(crate) fn of(format: &Format) -> Result<Self, RecordError> {
        let container = format.container.get();
        let refused = || RecordError::Format { format: *format };
        match (format.kind, container) {
            (SampleKind::Float, 32) => Ok(Self::float(Kind::F32, 4)),
            (SampleKind::Float, 64) => Ok(Self::float(Kind::F64, 8)),
            (SampleKind::Int, 8 | 16 | 24 | 32) => {
                let valid = format.valid.get();
                let shift = container.checked_sub(valid).filter(|_| valid > 0).ok_or_else(refused)?;
                let kind = match valid {
                    ..=8 => Kind::I8,
                    9..=16 => Kind::I16,
                    _ => Kind::I32,
                };
                Ok(Self {
                    kind,
                    container: usize::from(container / 8),
                    shift,
                    top: false,
                    bits: valid,
                })
            }
            _ => Err(refused()),
        }
    }

    /// The form a run of eventfull 0.113 stored `format`'s samples in: the container's value, a packed 24-bit sample
    /// at the top of 32.
    pub(crate) fn legacy(format: &Format) -> Result<Self, RecordError> {
        let form = Self::of(format)?;
        let (kind, top, bits) = match (format.kind, format.container.get()) {
            (SampleKind::Int, 8) => (Kind::I8, false, 8),
            (SampleKind::Int, 16) => (Kind::I16, false, 16),
            (SampleKind::Int, 24) => (Kind::I32, true, 32),
            (SampleKind::Int, 32) => (Kind::I32, false, 32),
            _ => return Ok(form),
        };
        Ok(Self { kind, shift: 0, top, bits, ..form })
    }

    const fn float(kind: Kind, container: usize) -> Self {
        Self { kind, container, shift: 0, top: false, bits: 0 }
    }

    /// The track's element.
    pub(crate) fn element(self) -> ElementDesc {
        ElementDesc::of(match self.kind {
            Kind::I8 => Element::I8,
            Kind::I16 => Element::I16,
            Kind::I32 => Element::I32,
            Kind::F32 => Element::F32,
            Kind::F64 => Element::F64,
        })
    }

    /// What a stored number is worth, full scale being 1.
    pub(crate) fn scale(self) -> Magnitude {
        match self.kind {
            Kind::F32 | Kind::F64 => Magnitude::ONE,
            Kind::I8 | Kind::I16 | Kind::I32 => Magnitude::new(1, 1, 0, i8::try_from(self.bits).map_or(i8::MIN, |bits| 1 - bits), 0),
        }
    }

    /// The container's value of the sample in `bytes`, sign-extended; an 8-bit sample is unsigned around 128.
    fn value(bytes: &[u8]) -> i32 {
        match *bytes {
            [a] => i32::from((a ^ 0x80).cast_signed()),
            [a, b] => i32::from(i16::from_le_bytes([a, b])),
            [a, b, c] => i32::from_le_bytes([0, a, b, c]) >> 8,
            [a, b, c, d] => i32::from_le_bytes([a, b, c, d]),
            _ => 0,
        }
    }

    /// The device's bytes of the container's `value`, appended to `out`.
    fn bytes(self, value: i32, out: &mut Vec<u8>) {
        let [a, b, c, d] = value.to_le_bytes();
        match self.container {
            1 => out.push(a ^ 0x80),
            2 => out.extend([a, b]),
            3 => out.extend([a, b, c]),
            _ => out.extend([a, b, c, d]),
        }
    }

    /// The number stored for the container's `value`, and whether a padding bit was set.
    fn stored(self, value: i32) -> (i32, bool) {
        if self.top {
            return (value << 8, false);
        }
        let by = u32::from(self.shift);
        (value >> by, value & ((1 << by) - 1) != 0)
    }

    /// The container's value of the stored `number`.
    fn unstored(self, number: i32) -> i32 {
        if self.top { number >> 8 } else { number << u32::from(self.shift) }
    }
}

/// An integer element of a series track.
trait Int: Sample + Copy + Send + Sync + 'static {
    /// `number`, which fits by the form's valid bits; saturated if it ever did not.
    fn narrow(number: i32) -> Self;
    fn wide(self) -> i32;
}

macro_rules! int {
    ($t:ty) => {
        impl Int for $t {
            fn narrow(number: i32) -> Self {
                <$t>::try_from(number).unwrap_or(if number < 0 { <$t>::MIN } else { <$t>::MAX })
            }
            fn wide(self) -> i32 {
                i32::from(self)
            }
        }
    };
}
int!(i8);
int!(i16);
int!(i32);

/// What one block put on the samples' track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Pushed {
    /// Its samples with a padding bit set.
    pub padded: u64,
}

/// The numbers of one block, kept between blocks so a recording allocates none once its blocks stop growing.
#[derive(Debug)]
pub(crate) struct Numbers {
    form: Form,
    held: Held,
}

#[derive(Debug)]
enum Held {
    I8(Vec<i8>),
    I16(Vec<i16>),
    I32(Vec<i32>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Numbers {
    /// No numbers yet, of `form`.
    pub(crate) const fn new(form: Form) -> Self {
        let held = match form.kind {
            Kind::I8 => Held::I8(Vec::new()),
            Kind::I16 => Held::I16(Vec::new()),
            Kind::I32 => Held::I32(Vec::new()),
            Kind::F32 => Held::F32(Vec::new()),
            Kind::F64 => Held::F64(Vec::new()),
        };
        Self { form, held }
    }

    /// Appends `bytes`, whole frames as the device delivered them, to `series` with `flags`.
    pub(crate) fn push(&mut self, series: &mut SeriesWriter, bytes: &[u8], flags: u32) -> Result<Pushed, StoreError> {
        let form = self.form;
        match &mut self.held {
            Held::I8(v) => push_int(form, series, v, (bytes, flags)),
            Held::I16(v) => push_int(form, series, v, (bytes, flags)),
            Held::I32(v) => push_int(form, series, v, (bytes, flags)),
            Held::F32(v) => push_float(series, v, (bytes, flags), f32::from_le_bytes),
            Held::F64(v) => push_float(series, v, (bytes, flags), f64::from_le_bytes),
        }
    }

    /// The frames of `track` numbered `frames`, as the device delivered them: each chunk's bytes to `f` with its first
    /// frame's number.
    pub(crate) fn read(&mut self, from: &Stored<'_>, f: &mut dyn FnMut(u64, &[u8])) -> Result<(), StoreError> {
        let form = self.form;
        match &mut self.held {
            Held::I8(v) => read(from, v, |n, out| form.bytes(form.unstored(n.wide()), out), f),
            Held::I16(v) => read(from, v, |n, out| form.bytes(form.unstored(n.wide()), out), f),
            Held::I32(v) => read(from, v, |n, out| form.bytes(form.unstored(n), out), f),
            Held::F32(v) => read(from, v, |n, out| out.extend(n.to_le_bytes()), f),
            Held::F64(v) => read(from, v, |n, out| out.extend(n.to_le_bytes()), f),
        }
    }
}

/// Frames of a series track to read.
pub(crate) struct Stored<'a> {
    pub chain: &'a ChainReader<ProjectPieces>,
    pub track: TrackId,
    pub frames: Option<core::ops::Range<u64>>,
}

fn push_int<T: Int>(
    form: Form,
    series: &mut SeriesWriter,
    numbers: &mut Vec<T>,
    (bytes, flags): (&[u8], u32),
) -> Result<Pushed, StoreError> {
    numbers.clear();
    let mut padded = 0;
    for sample in bytes.chunks_exact(form.container) {
        let (number, pad) = form.stored(Form::value(sample));
        padded += u64::from(pad);
        numbers.push(T::narrow(number));
    }
    series.push_flagged(numbers, flags)?;
    Ok(Pushed { padded })
}

fn push_float<T: Sample + Send + Sync + 'static, const N: usize>(
    series: &mut SeriesWriter,
    numbers: &mut Vec<T>,
    (bytes, flags): (&[u8], u32),
    number: impl Fn([u8; N]) -> T,
) -> Result<Pushed, StoreError> {
    numbers.clear();
    let (samples, _) = bytes.as_chunks::<N>();
    numbers.extend(samples.iter().map(|b| number(*b)));
    series.push_flagged(numbers, flags)?;
    Ok(Pushed::default())
}

fn read<T: Sample>(
    from: &Stored<'_>,
    numbers: &mut Vec<T>,
    bytes_of: impl Fn(T, &mut Vec<u8>),
    f: &mut dyn FnMut(u64, &[u8]),
) -> Result<(), StoreError> {
    let mut bytes = Vec::new();
    let visited = from.chain.visit_samples(from.track, from.frames.clone(), numbers, |first, values, _suspect| {
        bytes.clear();
        for v in values {
            bytes_of(*v, &mut bytes);
        }
        f(first, &bytes);
    })?;
    visited.stopped.map_or(Ok(()), |damage| Err(StoreError::Damaged(damage)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_audio_in::Container;

    fn int(container: u8, valid: u8) -> Format {
        Format::int(192_000, 2, Container::bounded(container), valid)
    }

    /// Samples of `form` whose container values are `values`: what is stored, how many were padded, the bytes rebuilt
    /// against the device's.
    fn round(form: Form, values: &[i32]) -> (Vec<i32>, u64, Vec<u8>, Vec<u8>) {
        let mut device = Vec::new();
        for v in values {
            form.bytes(*v, &mut device);
        }
        let (mut stored, mut padded, mut rebuilt) = (Vec::new(), 0, Vec::new());
        for sample in device.chunks_exact(form.container) {
            let (n, pad) = form.stored(Form::value(sample));
            padded += u64::from(pad);
            stored.push(n);
            form.bytes(form.unstored(n), &mut rebuilt);
        }
        (stored, padded, rebuilt, device)
    }

    #[test]
    fn valid_bits_are_stored_and_the_device_bytes_rebuilt() {
        let form = Form::of(&int(32, 24)).expect("24 in 32 is a format");
        assert_eq!((form.kind, form.shift, form.bits), (Kind::I32, 8, 24));
        assert_eq!(form.scale(), Magnitude::new(1, 1, 0, -23, 0));
        let cases = [
            (8, 8, Kind::I8),
            (16, 16, Kind::I16),
            (24, 24, Kind::I32),
            (32, 32, Kind::I32),
            (32, 24, Kind::I32),
            (32, 16, Kind::I16),
            (24, 20, Kind::I32),
        ];
        for (container, valid, kind) in cases {
            let form = Form::of(&int(container, valid)).expect("an int format");
            assert_eq!(form.kind, kind, "{container}/{valid}");
            let shift = u32::from(container - valid);
            let top = i32::MAX >> (32 - u32::from(valid));
            let values = [top << shift, (-top - 1) << shift, 1 << shift, 0, -1 << shift];
            let (stored, padded, rebuilt, device) = round(form, &values);
            assert_eq!((stored, padded), (vec![top, -top - 1, 1, 0, -1], 0), "{container}/{valid}");
            assert_eq!(rebuilt, device, "{container}/{valid}");
        }
    }

    #[test]
    fn a_set_padding_bit_is_counted() {
        let form = Form::of(&int(32, 24)).expect("24 in 32 is a format");
        let (stored, padded, rebuilt, device) = round(form, &[0x0000_0101, 0x100, 0x7f]);
        assert_eq!((stored, padded), (vec![1, 1, 0], 2));
        assert_ne!(rebuilt, device);
        assert_eq!(rebuilt.get(..4), Some(&[0, 1, 0, 0][..]), "rebuilt without the padding");
    }

    #[test]
    fn a_run_of_0_113_is_read_as_written() {
        let form = Form::legacy(&int(24, 24)).expect("packed 24 is a format");
        assert_eq!((form.kind, form.shift, form.top), (Kind::I32, 0, true));
        assert_eq!(form.scale(), Magnitude::new(1, 1, 0, -31, 0));
        assert_eq!(form.unstored(0x1234_5600), 0x12_3456);
        let form = Form::legacy(&int(32, 24)).expect("24 in 32 is a format");
        assert_eq!((form.kind, form.shift, form.unstored(0x1234_5600)), (Kind::I32, 0, 0x1234_5600));
    }
}
