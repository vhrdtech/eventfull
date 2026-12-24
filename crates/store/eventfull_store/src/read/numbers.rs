//! A series' samples read as numbers, whatever type they are stored in: the one place that tells the element types
//! apart for everything that computes on or draws values ([ChainReader::visit_numbers]).

use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, Sample};

use super::ChainReader;
use crate::error::StoreError;
use crate::sources::PieceSources;

/// The buffers [ChainReader::visit_numbers] decodes into, one per scalar, and the samples as `f64`: the caller's, kept
/// across reads, so a read of chunks kept parsed allocates nothing.
#[derive(Debug, Clone, Default)]
pub struct NumberBufs {
    i8: Vec<i8>,
    i16: Vec<i16>,
    i32: Vec<i32>,
    i64: Vec<i64>,
    u8: Vec<u8>,
    u16: Vec<u16>,
    u32: Vec<u32>,
    u64: Vec<u64>,
    f32: Vec<f32>,
    f64: Vec<f64>,
    bool: Vec<bool>,
    values: Vec<f64>,
}

impl<P: PieceSources> ChainReader<P> {
    /// The samples `range` of series track `track` as the numbers stored, handed to `f` part by part in sample order:
    /// the first sample's index, and per sample each channel's parts in turn (I, Q).
    ///
    /// Takes every element: integers of 1 to 64 bits, floats, and a bit as 0 or 1. An integer past 2^53 is rounded to
    /// the nearest `f64`. The numbers are neither scaled nor moved by the element's zero.
    ///
    /// # Errors
    ///
    /// As [Self::visit_samples].
    pub fn visit_numbers(
        &self,
        track: TrackId,
        range: Range<u64>,
        bufs: &mut NumberBufs,
        f: &mut dyn FnMut(u64, &[f64]),
    ) -> Result<(), StoreError> {
        let (shape, _) = self.sample_shape(track)?;
        let at = (track, range);
        let v = &mut bufs.values;
        #[expect(clippy::cast_precision_loss, reason = "a 64-bit sample rounded, as the doc says")]
        match shape.element.scalar() {
            Scalar::I8 => self.converted(at, (&mut bufs.i8, v), f64::from, f),
            Scalar::I16 => self.converted(at, (&mut bufs.i16, v), f64::from, f),
            Scalar::I32 => self.converted(at, (&mut bufs.i32, v), f64::from, f),
            Scalar::I64 => self.converted(at, (&mut bufs.i64, v), |x: i64| x as f64, f),
            Scalar::U8 => self.converted(at, (&mut bufs.u8, v), f64::from, f),
            Scalar::U16 => self.converted(at, (&mut bufs.u16, v), f64::from, f),
            Scalar::U32 => self.converted(at, (&mut bufs.u32, v), f64::from, f),
            Scalar::U64 => self.converted(at, (&mut bufs.u64, v), |x: u64| x as f64, f),
            Scalar::F32 => self.converted(at, (&mut bufs.f32, v), f64::from, f),
            Scalar::F64 => self.converted(at, (&mut bufs.f64, v), |x: f64| x, f),
            Scalar::Bool => self.converted(at, (&mut bufs.bool, v), |x: bool| f64::from(u8::from(x)), f),
        }
    }

    /// The samples of a track and range decoded as `T` and converted by `conv`.
    fn converted<T: Sample>(
        &self,
        (track, range): (TrackId, Range<u64>),
        (buf, values): (&mut Vec<T>, &mut Vec<f64>),
        conv: impl Fn(T) -> f64,
        f: &mut dyn FnMut(u64, &[f64]),
    ) -> Result<(), StoreError> {
        self.visit_samples(track, Some(range), buf, |first, part, _| {
            values.clear();
            values.extend(part.iter().map(|v| conv(*v)));
            f(first, values);
        })?;
        Ok(())
    }
}

/// The stored number that means 0 in `element`: its zero where it has one of its own, as an offset binary code does,
/// else 0.
#[expect(
    clippy::cast_precision_loss,
    reason = "a zero lies within the element's range, rounded as its numbers are"
)]
pub fn zero_of(element: &ElementDesc) -> f64 {
    element.zero.map_or(0.0, |zero| {
        let (num, den) = zero.parts();
        num as f64 / den as f64
    })
}
