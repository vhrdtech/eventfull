//! An input's sealed samples read from where the last call stopped, one channel's values handed to a [Sink].

use eventfull_dsp::Complex;
use eventfull_store::{ChainReader, PieceSources, StoreError};
use eventfull_time::TickSpan;
use exact_units::Ratio64;
use ww_tape::{Element, ItemNum, Sample, SeriesStretch, SeriesTimeline};

use crate::{Part, SeriesInput};

/// What a producer does with the samples a [Follower] reads.
pub trait Sink {
    /// The error of [Self::read]: a store's error among them.
    type Error: From<StoreError>;

    /// The samples from input sample `first` on do not continue those before: a stretch starts (the first read, a gap,
    /// another scale) or samples were lost inside one.
    fn restart(&mut self, first: u64);

    /// The values of a real input's channel that follow those given before, at full scale 1.
    fn real(&mut self, values: impl Iterator<Item = f32>);

    /// The values of a complex input's channel that follow those given before, at full scale 1.
    fn complex(&mut self, values: impl Iterator<Item = Complex>);

    /// One read is over: compute and write what the samples given make. `timeline` gives their ticks.
    fn read(&mut self, timeline: &SeriesTimeline) -> Result<(), Self::Error>;
}

/// How far a [Follower::follow] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// The input's samples sealed when the call began.
    pub sealed: u64,
    /// The input's next sample to read: all before it are given to the sink or before a gap.
    pub read: u64,
}

impl Progress {
    /// Sealed samples of the input not read yet: how far the result lags.
    pub fn lag(&self) -> u64 {
        self.sealed.saturating_sub(self.read)
    }
}

/// One channel of a series track followed, its sealed samples read in order.
///
/// A read takes them without a copy, from where the last call stopped. Over a span only the samples whose ticks lie in
/// it are read; those outside count as read.
#[derive(Debug, Clone)]
pub struct Follower {
    input: SeriesInput,
    /// The ticks of the input read; None: all of them
    span: Option<TickSpan>,
    /// The input's next sample to read
    next: u64,
    /// The first sample of the input's stretch being read
    stretch: Option<u64>,
    /// The input sample the values given next continue with
    fed: u64,
}

impl Follower {
    /// A follower of `input` from its first sample.
    pub fn new(input: SeriesInput) -> Self {
        Self { input, span: None, next: 0, stretch: None, fed: 0 }
    }

    /// A follower of `input` that reads only the samples whose ticks lie in `span`, on the input's clock; none: all of
    /// them.
    pub fn over(input: SeriesInput, span: Option<TickSpan>) -> Self {
        Self { span, ..Self::new(input) }
    }

    /// The input followed.
    pub fn input(&self) -> &SeriesInput {
        &self.input
    }

    /// Read the input's samples sealed in `reader` from where the last call stopped, at least `read` samples at a time
    /// unless a stretch or the sealed samples end first, into `sink`; [Sink::read] after each. Returns at the sealed
    /// end; a caller following a live input refreshes `reader` and calls again.
    pub fn follow<S: Sink, P: PieceSources>(&mut self, reader: &ChainReader<P>, sink: &mut S, read: u64) -> Result<Progress, S::Error> {
        let sealed = reader.sealed_end(self.input.track)?.items;
        match self.input.scalar {
            Element::I8 => self.read::<i8, S, P>(reader, sink, sealed, read),
            Element::I16 => self.read::<i16, S, P>(reader, sink, sealed, read),
            Element::I32 => self.read::<i32, S, P>(reader, sink, sealed, read),
            Element::F32 => self.read::<f32, S, P>(reader, sink, sealed, read),
            _ => self.read::<f64, S, P>(reader, sink, sealed, read),
        }
    }

    fn read<T: Part + Sample, S: Sink, P: PieceSources>(
        &mut self,
        reader: &ChainReader<P>,
        sink: &mut S,
        sealed: u64,
        read: u64,
    ) -> Result<Progress, S::Error> {
        if self.next >= sealed {
            return Ok(Progress { sealed, read: self.next });
        }
        let track = self.input.track;
        let (timeline, _damage) = reader.series_timeline(track)?;
        let mut buf: Vec<T> = Vec::new();
        while self.next < sealed {
            let Some(stretch) = timeline.stretch_of(ItemNum::new(self.next)).copied() else {
                // samples the input lost: on at its next stretch
                match timeline.stretches().iter().find(|s| s.first_item.get() > self.next) {
                    Some(s) => {
                        self.next = s.first_item.get();
                        continue;
                    }
                    None => break,
                }
            };
            let (from, to) = within(&stretch, timeline.period(), self.span);
            if self.next < from || self.next >= to {
                // samples outside the span: on at its first in this stretch, else past the stretch
                self.next = if self.next < from && from < to {
                    from
                } else {
                    stretch.end_item.get()
                }
                .min(sealed);
                continue;
            }
            if self.stretch != Some(stretch.first_item.get()) {
                self.stretch = Some(stretch.first_item.get());
                sink.restart(self.next);
                self.fed = self.next;
            }
            let end = stretch.end_item.get().min(to).min(sealed).min(self.next.saturating_add(read.max(1)));
            let (lanes, lane, complex) = (self.input.lanes, self.input.lane, self.input.complex);
            let fed = &mut self.fed;
            reader.visit_samples::<T>(track, Some(self.next..end), &mut buf, |first, values, _suspect| {
                if first != *fed {
                    // samples lost inside a stretch
                    sink.restart(first);
                }
                // each piece starts at the channel's lanes of one sample
                let samples = values.get(lane..).unwrap_or_default().chunks(lanes);
                *fed = first + (values.len() / lanes) as u64;
                if complex {
                    sink.complex(samples.filter_map(|v| match v {
                        [re, im, ..] => Some(Complex { re: re.unit(), im: im.unit() }),
                        _ => None,
                    }));
                } else {
                    sink.real(samples.filter_map(|v| v.first().map(|v| v.unit())));
                }
            })?;
            self.next = end;
            sink.read(&timeline)?;
        }
        Ok(Progress { sealed, read: self.next })
    }
}

/// The samples of `stretch` whose ticks lie in `span`, on a series of `period` ticks a sample: from the first at or
/// after its start to the first at or after its end. None: all of the stretch.
pub fn within(stretch: &SeriesStretch, period: Ratio64, span: Option<TickSpan>) -> (u64, u64) {
    let (first, end) = (stretch.first_item.get(), stretch.end_item.get());
    let Some(span) = span else { return (first, end) };
    let at = |t: i64| first_at(stretch, period, t).clamp(first, end);
    (at(span.start().0), at(span.end().0))
}

/// The first sample of `stretch`'s grid whose tick is at or after `t`: with a tick `g + floor((i - i0) * n / d)`, the
/// smallest `i` with `(i - i0) * n / d >= t - g`. Before the grid's first sample: that one; past `u64`: the largest.
fn first_at(stretch: &SeriesStretch, period: Ratio64, t: i64) -> u64 {
    let (n, d) = period.parts();
    let (g, i0) = (stretch.grid.grid_tick, stretch.grid.grid_index);
    let num = (i128::from(t) - i128::from(g)) * i128::from(d);
    let n = i128::from(n);
    // a period is above 0: the ceiling of num / n
    let k = num.div_euclid(n) + i128::from(num.rem_euclid(n) != 0);
    u64::try_from((i128::from(i0) + k).max(i128::from(i0))).unwrap_or(u64::MAX)
}
