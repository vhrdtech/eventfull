//! The producer over the store: a series track followed through its sealed chunks, its bursts written as an events
//! track of a run of its own.

use eventfull_core::RunId;
use eventfull_dsp::Complex;
use eventfull_follow::{Follower, Progress, SeriesInput, Sink};
use eventfull_store::{ChainReader, CloseAs, EventsWriter, PieceSources, RunClosed, RunOptions, Store, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{ItemNum, SeriesGrid, SeriesTimeline, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::Error;
use crate::detector::{Detector, Found};
use crate::settings::{SampleRate, Settings};
use crate::track::events_def;

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_bursts";

/// Input samples one read takes at least, unless the sealed end or the stretch's end comes first.
const READ_SAMPLES: u64 = 1 << 20;

/// An item's bytes at most: six fields of at most 8 bytes each.
// spirit-level: allow(C0033) the length of the item's stack buffer, an array length
const ITEM_BYTES_MAX: usize = 64;

/// The bursts of one channel of a series track, written as they are found: a run of its own holding one events track.
///
/// The producer reads only sealed chunks, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. Live, it lags by what [Progress::lag] says, and a burst is written once the gap after it has passed;
/// [Self::finish] writes what is still open, cut. Each stretch of the input starts the detector afresh.
pub struct Producer {
    follower: Follower,
    bursts: Bursts,
    def: TrackDefOwned,
}

/// The detector of a real or a complex input.
enum Detect {
    Real(Detector<f32>),
    Complex(Detector<Complex>),
}

impl Detect {
    fn restart(&mut self, first: u64) {
        match self {
            Self::Real(d) => d.restart(first),
            Self::Complex(d) => d.restart(first),
        }
    }

    fn finish(&mut self) {
        match self {
            Self::Real(d) => d.finish(),
            Self::Complex(d) => d.finish(),
        }
    }

    fn next(&self) -> u64 {
        match self {
            Self::Real(d) => d.next(),
            Self::Complex(d) => d.next(),
        }
    }

    fn found(&mut self) -> Vec<Found> {
        match self {
            Self::Real(d) => d.found().collect(),
            Self::Complex(d) => d.found().collect(),
        }
    }
}

/// The sink of the follower: the detector and the result's track.
struct Bursts {
    detect: Detect,
    period: exact_units::Ratio64,
    /// The grid of the last sample read: the ticks of the bursts the finish closes
    grid: Option<SeriesGrid>,
    run: StoreWriter,
    events: EventsWriter,
    written: u64,
}

impl Bursts {
    /// Write the bursts found, each on the grid of its first sample or else on `grid`.
    fn write(&mut self, timeline: Option<&SeriesTimeline>) -> Result<(), Error> {
        for f in self.detect.found() {
            let grid = timeline.and_then(|t| t.grid_of(ItemNum::new(f.start)).copied()).or(self.grid).ok_or(Error::Tick)?;
            let start = grid.tick(self.period, ItemNum::new(f.start)).ok_or(Error::Tick)?;
            // the end on the start's grid: the next stretch's grid may begin right after it
            let end = grid.tick(self.period, ItemNum::new(f.end)).ok_or(Error::Tick)?;
            let mut buf = [0u8; ITEM_BYTES_MAX];
            let bytes = f.burst.to_ww_bytes(&mut buf).map_err(Error::Encode)?;
            self.events.push(Tick(start), Tick(end), 0, bytes)?;
            self.written += 1;
        }
        Ok(())
    }
}

impl Sink for Bursts {
    type Error = Error;

    fn restart(&mut self, first: u64) {
        self.detect.restart(first);
    }

    fn real(&mut self, values: impl Iterator<Item = f32>) {
        if let Detect::Real(d) = &mut self.detect {
            d.push(values);
        }
    }

    fn complex(&mut self, values: impl Iterator<Item = Complex>) {
        if let Detect::Complex(d) = &mut self.detect {
            d.push(values);
        }
    }

    fn read(&mut self, timeline: &SeriesTimeline) -> Result<(), Error> {
        self.write(Some(timeline))?;
        if let Some(last) = self.detect.next().checked_sub(1) {
            self.grid = timeline.grid_of(ItemNum::new(last)).copied().or(self.grid);
        }
        Ok(())
    }
}

impl Producer {
    /// Begin the bursts of series track `input` of run `input_run`, read through `reader`, as a run of `store` written
    /// with `options`. Its record names the input and the settings: the same input with the same settings is the same
    /// run, other settings another.
    pub fn begin<P: PieceSources>(
        store: &Store,
        input_run: RunId,
        reader: &ChainReader<P>,
        input: eventfull_core::TrackId,
        settings: Settings,
        options: RunOptions,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let input = SeriesInput::of(reader, input, settings.channel).map_err(Error::Input)?;
        let (num, den) = input.rate.parts();
        // the detector's means and times are f64 arithmetic: the rate rounded to it
        let rate = SampleRate::try_new(num as f64 / den as f64).map_err(Error::Rate)?;
        let detect = if input.complex {
            Detect::Complex(Detector::new(&settings, rate).map_err(Error::Settings)?)
        } else {
            Detect::Real(Detector::new(&settings, rate).map_err(Error::Settings)?)
        };
        let record = eventfull_follow::record(PRODUCER, krate(), &settings, input_run, &input).map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let clock = run.add_clock(&input.clock)?;
        let def = events_def(&input.def, 1, clock);
        let events = run.add_events_track(&def)?;
        let period = input.period;
        let bursts = Bursts { detect, period, grid: None, run, events, written: 0 };
        Ok(Self { follower: Follower::new(input), bursts, def })
    }

    /// The input followed.
    pub fn input(&self) -> &SeriesInput {
        self.follower.input()
    }

    /// The result's track definition.
    pub fn def(&self) -> &TrackDefOwned {
        &self.def
    }

    /// The result's run.
    pub fn run(&self) -> &StoreWriter {
        &self.bursts.run
    }

    /// Bursts written so far.
    pub fn written(&self) -> u64 {
        self.bursts.written
    }

    /// Read the input's samples sealed in `reader` from where the last call stopped and write every burst they close.
    /// Returns at the sealed end; a caller following a live input refreshes `reader` and calls again.
    pub fn catch_up<P: PieceSources>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Error> {
        self.follower.follow(reader, &mut self.bursts, READ_SAMPLES)
    }

    /// Seal the bursts written: a reader of the project finds them.
    pub fn seal(&mut self) -> Result<(), Error> {
        Ok(self.bursts.events.seal()?)
    }

    /// Write what is still open, cut, and close the result's run: the bursts written are its whole result.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.bursts.detect.finish();
        self.bursts.write(None)?;
        self.bursts.events.seal()?;
        drop(self.bursts.events);
        Ok(self.bursts.run.close(CloseAs::Closed)?)
    }
}

/// The producer's crate as the record's type crate of its settings.
fn krate() -> FullVersionOwned {
    let version = |s: &str| s.parse::<u32>().expect("cargo's version numbers");
    FullVersionOwned::new(
        PRODUCER.into(),
        VersionOwned::new(
            version(env!("CARGO_PKG_VERSION_MAJOR")),
            version(env!("CARGO_PKG_VERSION_MINOR")),
            version(env!("CARGO_PKG_VERSION_PATCH")),
        ),
    )
}
