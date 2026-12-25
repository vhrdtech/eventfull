//! Samples of any element.

use std::ops::Range;

use ww_tape::samples::Scalar;
use ww_tape::{Sample, SampleError, Samples};

/// A type samples come in: every scalar of a series.
pub trait FeedSample: Sample + Send + Sync + 'static {
    /// `values` as [SampleValues].
    fn wrap(values: Vec<Self>) -> SampleValues;
    /// The values, when they are of this type.
    fn of(values: &SampleValues) -> Option<&[Self]>;
    /// The values to add more to, when they are of this type.
    fn of_mut(values: &mut SampleValues) -> Option<&mut Vec<Self>>;
}

macro_rules! sample_values {
    ($($name:ident $t:ty),*) => {
        /// Samples in their own type: whole frames, the channels interleaved, a complex value as its two parts.
        #[derive(Debug, Clone, PartialEq)]
        pub enum SampleValues {
            $(#[doc = concat!("As `", stringify!($t), "`.")] $name(Vec<$t>),)*
        }

        impl SampleValues {
            /// The numbers held.
            pub fn len(&self) -> usize {
                match self { $(Self::$name(v) => v.len(),)* }
            }

            /// The type of a number.
            pub fn scalar(&self) -> Scalar {
                match self { $(Self::$name(_) => Scalar::$name,)* }
            }

            /// `count` samples of `samples`, decoded.
            pub(crate) fn decode(scalar: Scalar, samples: &Samples<'_>, numbers: usize) -> Result<Self, SampleError> {
                Ok(match scalar {
                    $(Scalar::$name => {
                        let mut out = vec![<$t>::default(); numbers];
                        samples.decode(0, &mut out)?;
                        Self::$name(out)
                    })*
                })
            }
        }

        $(impl FeedSample for $t {
            fn wrap(values: Vec<Self>) -> SampleValues {
                SampleValues::$name(values)
            }

            fn of(values: &SampleValues) -> Option<&[Self]> {
                match values {
                    SampleValues::$name(v) => Some(v),
                    _ => None,
                }
            }

            fn of_mut(values: &mut SampleValues) -> Option<&mut Vec<Self>> {
                match values {
                    SampleValues::$name(v) => Some(v),
                    _ => None,
                }
            }
        })*

        /// Runs `$body` with the slice of `$values`, whatever its type.
        macro_rules! with_values {
            ($values:expr, $v:ident => $body:expr) => {
                match $values { $($crate::SampleValues::$name($v) => $body,)* }
            };
        }
        pub(crate) use with_values;
    };
}

sample_values!(I8 i8, I16 i16, I32 i32, I64 i64, U8 u8, U16 u16, U32 u32, U64 u64, F32 f32, F64 f64, Bool bool);

impl SampleValues {
    /// Whether none are held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The numbers, when they are of type `T`.
    pub fn get<T: FeedSample>(&self) -> Option<&[T]> {
        T::of(self)
    }

    /// Numbers `range`; None when there are not as many.
    pub(crate) fn part(&self, range: Range<usize>) -> Option<Self> {
        with_values!(self, v => v.get(range).map(|part| Self::from(part.to_vec())))
    }

    /// The bytes that the numbers take.
    pub(crate) fn size(&self) -> usize {
        with_values!(self, v => size_of_val(v.as_slice()))
    }
}

impl<T: FeedSample> From<Vec<T>> for SampleValues {
    fn from(values: Vec<T>) -> Self {
        T::wrap(values)
    }
}
