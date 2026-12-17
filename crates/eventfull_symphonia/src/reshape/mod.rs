//! Any sound read at any shape: a source read at its own rate and channels, mixed and resampled.

mod mix;
mod stream;

use core::fmt;

use eventfull_sound::{AudioInfo, SoundRead, SoundShape};
use eventfull_time::{Tick, TickSpan};
use rubato::{
    Async, FixedAsync, ResampleError, ResamplerConstructionError, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

pub use self::stream::Reshaped;
use crate::{TICKS_PER_SECOND, div_ceil};

/// The length of the sinc filter in input samples; the output at a time is made from the input this long around it.
const SINC_LEN: u32 = 256;

/// Input samples the resampler takes a call.
const CHUNK: usize = 1024;

/// A [SoundRead] that reads its source at the source's own shape and gives the sound at any shape.
///
/// Channels mix as follows: to one, the mean of all; to fewer, the mean of the source channels `c`, `c + n`, ...
/// for output channel `c` of `n`; to more, output channel `c` repeats source channel `c` modulo the source's count.
/// A rate other than the source's goes through a band-limited sinc resampler (rubato's, 256 taps, Blackman-Harris).
/// It reads 128 input samples before and after the span so its edges are as exact as its middle. Sample
/// `k` lies within half an input sample of `start + k / rate`.
#[derive(Debug)]
pub struct Reshape<R> {
    inner: R,
}

impl<R> Reshape<R> {
    /// Read `inner` at any shape.
    pub fn new(inner: R) -> Self {
        Self { inner }
    }

    /// The source.
    pub fn inner(&self) -> &R {
        &self.inner
    }

    /// The source, to change.
    pub fn inner_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// The source back.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

/// Why a reshaped read failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReshapeError<E> {
    /// The source could not be read.
    Source(E),
    /// The resampler could not be made for the two rates.
    Build(ResamplerConstructionError),
    /// The resampler failed.
    Resample(ResampleError),
    /// The source's span around the asked one lies past the clock's ticks.
    Span,
}

impl<E> fmt::Display for ReshapeError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(_) => write!(f, "could not read the sound to reshape"),
            Self::Build(_) => write!(f, "could not make the resampler"),
            Self::Resample(_) => write!(f, "could not resample the sound"),
            Self::Span => write!(f, "the span lies too near the clock's end to resample"),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for ReshapeError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            Self::Build(e) => Some(e),
            Self::Resample(e) => Some(e),
            Self::Span => None,
        }
    }
}

impl<R: SoundRead> SoundRead for Reshape<R> {
    type Error = ReshapeError<R::Error>;
    type Stream<'r>
        = Reshaped<R::Stream<'r>>
    where
        Self: 'r;

    fn info(&self) -> &AudioInfo {
        self.inner.info()
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<Self::Stream<'_>, Self::Error> {
        let own = self.inner.info().shape();
        if own.rate == shape.rate {
            let stream = self.inner.sound(span, own).map_err(ReshapeError::Source)?;
            return Ok(Reshaped::direct(stream, span, shape));
        }
        let plan = Plan::new(span, own, shape).ok_or(ReshapeError::Span)?;
        let resampler = resampler(own, shape)?;
        let stream = self.inner.sound(plan.inner, own).map_err(ReshapeError::Source)?;
        Ok(Reshaped::resampled(stream, span, shape, resampler, plan.skip))
    }
}

/// The source's span for a resampled read, and the resampler's first samples to drop.
struct Plan {
    inner: TickSpan,
    skip: u64,
}

impl Plan {
    /// Read the source from `2 * delay` before the span to `delay` past it, where `delay` is [SINC_LEN] / 2 input
    /// samples: output sample `j` of the resampler is the sound at `inner.start + (j + 1) / rate_out - delay`, so
    /// dropping the first `skip` puts sample 0 at the span's start.
    fn new(span: TickSpan, own: SoundShape, shape: SoundShape) -> Option<Self> {
        let (rate_in, rate_out) = (i128::from(own.rate.get()), i128::from(shape.rate.get()));
        let delay = i128::from(SINC_LEN / 2) * TICKS_PER_SECOND / rate_in;
        let lead = div_ceil(i128::from(SINC_LEN) * rate_out, rate_in);
        let start = i128::from(span.start().0) + delay - (lead * TICKS_PER_SECOND + rate_out / 2) / rate_out;
        let end = i128::from(span.end().0) + delay + div_ceil(TICKS_PER_SECOND, rate_in);
        let inner = TickSpan::new(Tick(i64::try_from(start).ok()?), Tick(i64::try_from(end).ok()?))?;
        Some(Self { inner, skip: u64::try_from(lead - 1).ok()? })
    }
}

/// A resampler from the source's rate to the shape's, at the fewer of their channels.
fn resampler<E>(own: SoundShape, shape: SoundShape) -> Result<Async<f32>, ReshapeError<E>> {
    let params = SincInterpolationParameters {
        sinc_len: SINC_LEN as usize,
        f_cutoff: None,
        oversampling_factor: 128,
        interpolation: SincInterpolationType::Cubic,
        window: WindowFunction::BlackmanHarris2,
    };
    let ratio = f64::from(shape.rate.get()) / f64::from(own.rate.get());
    let channels = usize::from(own.channels.get().min(shape.channels.get()));
    Async::new_sinc(ratio, 1.0, &params, CHUNK, channels, FixedAsync::Input).map_err(ReshapeError::Build)
}
