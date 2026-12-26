//! The producer over the store: a series track followed through its sealed chunks, its edges written as an events track
//! of a run of its own.

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_dsp::Complex;
use eventfull_follow::{Follower, Progress, SeriesInput, Sink};
use eventfull_store::{ChainReader, CloseAs, EventsWriter, PieceSources, RunClosed, RunOptions, Store, StoreWriter};
use eventfull_time::Tick;
use exact_units::Fixed;
use shrink_wrap::prelude::*;
use ww_tape::{SeriesStretch, SeriesTimeline, TrackDefOwned};

use crate::detector::Detector;
use crate::settings::{Level, Settings, SettingsError};
use crate::track::events_def;
use crate::{Edge, Error, place};

/// The id of the producer in its runs' records.
pub const PRODUCER: &str = "eventfull_edges";

/// Input samples one read takes at least, unless the sealed end or the stretch's end comes first: as many edges at most
/// wait in memory.
const READ_SAMPLES: u64 = 1 << 20;

/// An item's bytes at most: a number of 4 bytes and a bit.
// spirit-level: allow(C0033) the length of the item's stack buffer, an array length
const ITEM_BYTES_MAX: usize = 16;

/// The edges of one channel of a series track, written as they are found: a run of its own holding one events track.
///
/// The producer reads only sealed chunks, through the reader its caller refreshes, at its own pace: a recording never
/// waits on it. Live, it lags by what [Progress::lag] says. Each stretch of the input starts the detector afresh.
pub struct Producer {
    follower: Follower,
    edges: Edges,
    def: TrackDefOwned,
}

/// The sink of the follower: the detector and the result's track.
struct Edges {
    detector: Detector,
    level: Option<Level>,
    /// The input, for the level at full scale
    input: SeriesInput,
    run: StoreWriter,
    events: EventsWriter,
    written: u64,
}

impl Sink for Edges {
    type Error = Error;

    fn stretch(&mut self, stretch: &SeriesStretch) {
        if let Some(Level { at, hysteresis }) = self.level {
            let full = |value| self.input.at_full_scale(value, stretch.grid.scale);
            self.detector.set_level(full(at), full(hysteresis));
        }
    }

    fn restart(&mut self, first: u64) {
        self.detector.restart(first);
    }

    fn real(&mut self, values: impl Iterator<Item = f32>) {
        self.detector.push(values);
    }

    fn complex(&mut self, _values: impl Iterator<Item = Complex>) {
        unreachable!("a complex input is refused at the begin");
    }

    fn read(&mut self, timeline: &SeriesTimeline) -> Result<(), Error> {
        for crossing in self.detector.found() {
            let place = place::of(timeline, &crossing).ok_or(Error::Tick)?;
            let (tick, rest) = narrowed(place).ok_or(Error::Tick)?;
            let edge = Edge { rest, rising: crossing.rising };
            let mut buf = [0u8; ITEM_BYTES_MAX];
            let bytes = edge.to_ww_bytes(&mut buf).map_err(Error::Encode)?;
            self.events.push(Tick(tick), Tick(tick), 0, bytes)?;
            self.written += 1;
        }
        Ok(())
    }
}

/// `place` as an item keeps it: a rest that rounds to a whole tick goes to the next one.
#[expect(clippy::cast_possible_truncation, reason = "rounded to an f32: a 16-millionth of a tick")]
fn narrowed(place: place::Place) -> Option<(i64, Fixed<exact_units::units::Ratio, exact_units::prefix::One, f32>)> {
    let rest = place.rest as f32;
    let (tick, rest) = if rest < 1.0 {
        (place.tick, rest)
    } else {
        (place.tick.checked_add(1)?, 0.0)
    };
    Some((tick, Fixed::try_new(rest).ok()?))
}

impl Producer {
    /// Begin the edges of series track `input` of run `input_run`, read through `reader`, as a run of `store` written
    /// with `options`, over the span of the input the settings name or all of it.
    ///
    /// Its record names the input and the settings: the same input with the same settings is the same run, other settings
    /// another.
    ///
    /// # Errors
    ///
    /// For settings out of range, an input that is no series of real numbers or bits, a level where the samples are bits
    /// or none where they are numbers, or the store's when it refuses the run.
    pub fn begin<P: PieceSources>(
        store: &Store,
        (input_run, reader, input): (RunId, &ChainReader<P>, TrackId),
        settings: Settings,
        mut options: RunOptions,
    ) -> Result<Self, Error> {
        settings.check().map_err(Error::Settings)?;
        let input = SeriesInput::of_numbers_or_bits(reader, input, settings.channel).map_err(Error::Input)?;
        if input.complex {
            return Err(Error::Complex);
        }
        let detector = match (settings.level, input.is_bits()) {
            (None, true) => Detector::of_bits(settings.direction),
            // each stretch sets the level at its scale
            (Some(level), false) => Detector::at_level(level.at, level.hysteresis, settings.direction),
            (None, false) => return Err(Error::Settings(SettingsError::NoLevel)),
            (Some(_), true) => return Err(Error::Settings(SettingsError::BitsLevel)),
        };
        let range = settings.span.map(|span| ClockSpan { clock: input.clock.key(), span });
        let krate = eventfull_follow::producer_crate!(crate, eventfull_follow::COMMIT);
        let record =
            eventfull_follow::record(PRODUCER, &krate, &settings, (input_run, &input.def), range, &mut options).map_err(Error::Record)?;
        let mut run = store.begin_run(&record, options)?;
        let clock = run.add_clock(&input.clock)?;
        let def = events_def(&input.def, 1, clock, settings.instance);
        let events = run.add_events_track(&def)?;
        let edges = Edges {
            detector,
            level: settings.level,
            input: input.clone(),
            run,
            events,
            written: 0,
        };
        Ok(Self { follower: Follower::over(input, settings.span), edges, def })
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
        &self.edges.run
    }

    /// Edges written so far.
    pub fn written(&self) -> u64 {
        self.edges.written
    }

    /// Read the input's samples sealed in `reader` from where the last call stopped and write every edge they show.
    ///
    /// Returns at the sealed end; a caller following a live input refreshes `reader` and calls again.
    ///
    /// # Errors
    ///
    /// The store's when the input does not read or an item is not written.
    pub fn catch_up<P: PieceSources>(&mut self, reader: &ChainReader<P>) -> Result<Progress, Error> {
        self.follower.follow(reader, &mut self.edges, READ_SAMPLES)
    }

    /// Seal the edges written: a reader of the project finds them.
    ///
    /// # Errors
    ///
    /// The store's when the seal is refused.
    pub fn seal(&mut self) -> Result<(), Error> {
        Ok(self.edges.events.seal()?)
    }

    /// Seal what is written and close the result's run: the edges written are its whole result.
    ///
    /// # Errors
    ///
    /// The store's when the run does not close.
    pub fn finish(mut self) -> Result<RunClosed, Error> {
        self.edges.events.seal()?;
        drop(self.edges.events);
        Ok(self.edges.run.close(CloseAs::Closed)?)
    }
}
