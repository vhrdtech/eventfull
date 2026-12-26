//! A followed channel's samples at full scale 1, whatever numbers the track stores.

use std::ops::Range;

use eventfull_dsp::Complex;
use eventfull_store::{ChainReader, NumberBufs, PieceSources, StoreError, zero_of};
use exact_units::Magnitude;
use ww_tape::ElementDesc;
use ww_tape::samples::Scalar;

use crate::SeriesInput;

/// The buffers [SeriesInput::visit] reads into: the caller's, kept across reads.
#[derive(Debug, Clone, Default)]
pub struct ValueBufs {
    numbers: NumberBufs,
    values: Vec<f32>,
}

/// How a stored number becomes a value at full scale 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FullScale {
    zero: f64,
    gain: f64,
}

impl FullScale {
    /// The full scale of `element`: a signed integer over the largest magnitude of its bits, an unsigned one over its
    /// range, one with a zero of its own as the distance from it over half its range, a float as is.
    pub(crate) fn of(element: &ElementDesc) -> Self {
        let halved = element.signed || element.zero.is_some();
        let bits = match element.exponent_bits {
            // a bit is 0 or 1 as it is
            _ if element.scalar() == Scalar::Bool => 0,
            0 => i32::from(element.bits) - i32::from(halved),
            _ => 0,
        };
        Self {
            zero: zero_of(element),
            // a power of two: exact
            gain: (0..bits).fold(1.0, |gain, _| gain / 2.0),
        }
    }

    /// The stored number `v` at full scale 1, rounded to an f32.
    #[expect(clippy::cast_possible_truncation, reason = "rounded to an f32, as the doc says")]
    pub(crate) fn unit(self, v: f64) -> f32 {
        ((v - self.zero) * self.gain) as f32
    }
}

impl SeriesInput {
    /// `value` in the unit of the track, where a stored number is worth `scale` of it, at full scale 1: what
    /// [Self::visit] gives for a sample of that value.
    pub fn at_full_scale(&self, value: f64, scale: Magnitude) -> f64 {
        value / scale.to_f64() * FullScale::of(&self.element).gain
    }

    /// The samples `range` of the channel read, at full scale 1, handed to `f` part by part in sample order: the first
    /// sample's index and [Self::parts] values a sample. A part that does not follow the one before has lost samples
    /// before it.
    ///
    /// # Errors
    ///
    /// As [ChainReader::visit_samples].
    pub fn visit<P: PieceSources>(
        &self,
        reader: &ChainReader<P>,
        range: Range<u64>,
        bufs: &mut ValueBufs,
        mut f: impl FnMut(u64, &[f32]),
    ) -> Result<(), StoreError> {
        let ValueBufs { numbers, values } = bufs;
        let scale = FullScale::of(&self.element);
        let own = self.lane..self.lane + self.parts();
        reader.visit_numbers(self.track, range, numbers, &mut |first, all| {
            values.clear();
            let samples = all.chunks_exact(self.lanes);
            values.extend(samples.filter_map(|s| s.get(own.clone())).flatten().map(|v| scale.unit(*v)));
            f(first, values);
        })
    }

    /// Values a sample of the channel read holds: 2 for a complex one, I first, else 1.
    pub fn parts(&self) -> usize {
        if self.complex { 2 } else { 1 }
    }
}

/// The complex samples of `values`, I and Q in turn, as [SeriesInput::visit] hands a complex input's.
pub fn pairs(values: &[f32]) -> impl Iterator<Item = Complex> + '_ {
    values.as_chunks::<2>().0.iter().map(|[re, im]| Complex { re: *re, im: *im })
}

#[cfg(test)]
mod tests {
    use super::FullScale;
    use exact_units::Ratio64;
    use ww_tape::{Element, ElementDesc};

    #[test]
    fn full_scale_is_the_range_of_the_bits_stored() {
        let of = |element, v| FullScale::of(&ElementDesc::of(element)).unit(v);
        assert_eq!(of(Element::I8, -128.0), -1.0);
        assert_eq!(of(Element::I16, 16_384.0), 0.5);
        assert_eq!(of(Element::I32, -2_147_483_648.0), -1.0);
        assert_eq!(of(Element::I64, 2.0_f64.powi(62)), 0.5);
        assert_eq!(of(Element::U8, 128.0), 0.5);
        assert_eq!(of(Element::U64, 2.0_f64.powi(63)), 0.5);
        assert_eq!(of(Element::F32, 1.5), 1.5);
        assert_eq!(of(Element::Bool, 1.0), 1.0, "a bit has no scale");
        let twelve = ElementDesc { bits: 12, ..ElementDesc::of(Element::I16) };
        assert_eq!(FullScale::of(&twelve).unit(1024.0), 0.5);
        let offset = ElementDesc { zero: Ratio64::new(255, 2), ..ElementDesc::of(Element::U8) };
        assert_eq!(FullScale::of(&offset).unit(127.5), 0.0);
        assert_eq!(FullScale::of(&offset).unit(63.5), -0.5);
    }
}
