//! An input's sealed samples read from where the last call stopped, one channel's values handed to a [Sink].

use eventfull_dsp::Complex;
use eventfull_store::{ChainReader, PieceSources, StoreError};
use ww_tape::{Element, ItemNum, Sample, SeriesTimeline};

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

/// One channel of a series track followed: its sealed samples read in order, without a copy, from where the last
/// call stopped.
#[derive(Debug, Clone)]
pub struct Follower {
    input: SeriesInput,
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
        Self { input, next: 0, stretch: None, fed: 0 }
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
            if self.stretch != Some(stretch.first_item.get()) {
                self.stretch = Some(stretch.first_item.get());
                sink.restart(self.next);
                self.fed = self.next;
            }
            let end = stretch.end_item.get().min(sealed).min(self.next.saturating_add(read.max(1)));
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
