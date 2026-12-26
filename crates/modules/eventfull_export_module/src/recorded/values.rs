//! Recorded numbers cut, picked and scaled.

use std::ops::Range;

use eventfull_export_api::Stored;
use eventfull_feed::{FeedSample, SampleValues};
use ww_tape::samples::Scalar;

/// What is written of each recorded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Picks {
    /// The numbers of a frame.
    pub(super) lanes: usize,
    /// Those written, in order.
    picked: Vec<usize>,
}

impl Picks {
    /// The channels `picked` of `held`, each of `parts` numbers.
    pub(super) fn new(held: u16, picked: &[u16], parts: usize) -> Self {
        let lanes = usize::from(held) * parts;
        let picked = picked.iter().flat_map(|n| (0..parts).map(move |part| usize::from(*n) * parts + part));
        Self { lanes, picked: picked.collect() }
    }

    fn is_all(&self) -> bool {
        self.picked.len() == self.lanes
    }

    fn of<'a, T: Copy>(&'a self, values: &'a [T]) -> impl Iterator<Item = T> + 'a {
        // the picks are below the lanes, and the values whole frames
        values
            .chunks_exact(self.lanes)
            .flat_map(|frame| self.picked.iter().filter_map(|n| frame.get(*n).copied()))
    }
}

/// How a recorded number becomes the value written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Scaling {
    /// The stored number that stands for zero.
    pub(super) zero: f64,
    pub(super) factor: f64,
}

/// Whether numbers of `scalar` go out as `stored` unchanged.
pub(super) const fn is_stored_as(scalar: Scalar, stored: Stored) -> bool {
    matches!(
        (scalar, stored),
        (Scalar::I8, Stored::I8)
            | (Scalar::U8, Stored::U8)
            | (Scalar::I16, Stored::I16)
            | (Scalar::U16, Stored::U16)
            | (Scalar::I32, Stored::I24 | Stored::I32)
            | (Scalar::U32, Stored::U32)
            | (Scalar::I64, Stored::I64)
            | (Scalar::U64, Stored::U64)
            | (Scalar::F32, Stored::F32)
            | (Scalar::F64, Stored::F64)
    )
}

/// No numbers, of the type that `stored` ones come in.
pub(super) const fn none_of(stored: Stored) -> SampleValues {
    match stored {
        Stored::I8 => SampleValues::I8(Vec::new()),
        Stored::U8 => SampleValues::U8(Vec::new()),
        Stored::I16 => SampleValues::I16(Vec::new()),
        Stored::U16 => SampleValues::U16(Vec::new()),
        Stored::I24 | Stored::I32 => SampleValues::I32(Vec::new()),
        Stored::U32 => SampleValues::U32(Vec::new()),
        Stored::I64 => SampleValues::I64(Vec::new()),
        Stored::U64 => SampleValues::U64(Vec::new()),
        Stored::F32 => SampleValues::F32(Vec::new()),
        // a type this version does not know was refused before
        Stored::F64 | Stored::Unknown(_) => SampleValues::F64(Vec::new()),
    }
}

/// The frames `frames` of `values`, those there are, as `picks` says, scaled where it is asked.
pub(super) fn picked(values: SampleValues, frames: &Range<usize>, picks: &Picks, scaling: Option<Scaling>) -> SampleValues {
    let numbers = frames.start.saturating_mul(picks.lanes)..frames.end.saturating_mul(picks.lanes);
    if scaling.is_none() && picks.is_all() && numbers == (0..values.len()) {
        return values;
    }
    macro_rules! each {
        ($($name:ident: $to_f64:expr),* $(,)?) => {
            match &values {
                $(SampleValues::$name(v) => {
                    let part = v.get(numbers).unwrap_or(&[]);
                    match scaling {
                        Some(scaling) => scaled(part, picks, scaling, $to_f64),
                        None => plain(part, picks),
                    }
                })*
            }
        };
    }
    each! {
        I8: f64::from, I16: f64::from, I32: f64::from, U8: f64::from, U16: f64::from, U32: f64::from, F32: f64::from, F64: |v| v,
        // the app names the rounding before the export
        I64: |v| v as f64, U64: |v| v as f64,
        Bool: |v| if v { 1.0 } else { 0.0 },
    }
}

fn plain<T: FeedSample + Copy>(values: &[T], picks: &Picks) -> SampleValues {
    let values: Vec<T> = if picks.is_all() {
        values.to_vec()
    } else {
        picks.of(values).collect()
    };
    values.into()
}

fn scaled<T: Copy>(values: &[T], picks: &Picks, scaling: Scaling, to_f64: impl Fn(T) -> f64) -> SampleValues {
    let of = |value: T| (to_f64(value) - scaling.zero) * scaling.factor;
    let values: Vec<f64> = picks.of(values).map(of).collect();
    values.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_picked_with_both_their_parts() {
        let picks = Picks::new(3, &[0, 2], 2);
        let values = SampleValues::I16((0..18).collect());
        let got = picked(values, &(1..3), &picks, None);
        assert_eq!(got, SampleValues::I16(vec![6, 7, 10, 11, 12, 13, 16, 17]));
    }

    #[test]
    fn numbers_are_scaled_from_their_zero() {
        let picks = Picks::new(1, &[0], 1);
        let scaling = Scaling { zero: 127.5, factor: 2.0 };
        let got = picked(SampleValues::U8(vec![0, 127, 255]), &(0..3), &picks, Some(scaling));
        assert_eq!(got, SampleValues::F64(vec![-255.0, -1.0, 255.0]));
    }

    #[test]
    fn whole_blocks_are_not_copied() {
        let values: Vec<i16> = (0..8).collect();
        let at = values.as_ptr();
        let SampleValues::I16(got) = picked(values.into(), &(0..4), &Picks::new(1, &[0], 2), None) else {
            panic!("the type stays");
        };
        assert_eq!(got.as_ptr(), at);
    }
}
