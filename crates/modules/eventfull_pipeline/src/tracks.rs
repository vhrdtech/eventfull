//! The tracks that go into a job.

use eventfull_pipeline_api::{OfferedOwned, RequestOwned};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rounding, Ticks};
use exact_units::units::Second;
use exact_units::{Bounds, Exact, Fixed, FixedScale, Storage};
use ww_tape::bank::LevelsDefOwned;
use ww_tape::{ItemsOwned, Ratio64, SampleShape, TrackKindOwned, TrackNum};

use crate::{Error, Port, Result};

/// The tracks that go into a job.
#[derive(Debug, Clone, PartialEq)]
pub struct Tracks {
    offered: Vec<OfferedOwned>,
}

/// One track that goes in.
#[derive(Debug, Clone, Copy)]
pub struct Track<'a> {
    offered: &'a OfferedOwned,
}

impl Tracks {
    pub(crate) fn of(request: &RequestOwned) -> Self {
        Self { offered: request.tracks.clone() }
    }

    /// Every track, those of the first input first.
    pub fn all(&self) -> impl Iterator<Item = Track<'_>> {
        self.offered.iter().map(|offered| Track { offered })
    }

    /// The tracks of an input.
    pub fn of_input(&self, input: Port) -> impl Iterator<Item = Track<'_>> {
        self.all().filter(move |track| track.input() == input)
    }

    /// The first track of an input.
    ///
    /// # Errors
    ///
    /// The input has none, which only one that takes 0 tracks may have.
    pub fn first(&self, input: Port) -> Result<Track<'_>> {
        self.of_input(input).next().ok_or_else(|| Error::failed(format!("Input {} has no track.", input.0)))
    }

    /// The error that refuses the first track of an input for `reason`, a sentence that names a way out where there is one.
    pub fn refuse(&self, input: Port, reason: impl Into<String>) -> Error {
        let reason = reason.into();
        match self.of_input(input).next() {
            Some(track) => track.refuse(reason),
            None => Error::failed(reason),
        }
    }
}

impl<'a> Track<'a> {
    /// The input it is for.
    pub fn input(&self) -> Port {
        Port(self.offered.input)
    }

    /// Its number, as items and gaps name it.
    pub fn number(&self) -> TrackNum {
        self.offered.def.number
    }

    /// Its definition, its clock and whether it is live.
    pub fn offered(&self) -> &'a OfferedOwned {
        self.offered
    }

    /// The ticks of its clock in a second, exact.
    ///
    /// # Errors
    ///
    /// The clock does not count time.
    pub fn ticks_per_second(&self) -> Result<Ratio64> {
        let ticks = self.clock()?.ticks_per_second();
        ticks.ok_or_else(|| self.refuse("Its clock counts places and no time."))
    }

    fn clock(&self) -> Result<Clock> {
        let def = &self.offered.clock;
        // only lengths are worked out by it, so where its tick 0 lies does not matter
        let clock = Clock::new(ClockKey(def.key.get()), ClockOrigin::Free, def.rate, def.resolution, def.label.clone());
        clock.map_err(|e| self.refuse(format!("Its clock cannot be used: {e}.")))
    }

    /// `time` in ticks of its clock, to the nearest one.
    ///
    /// # Errors
    ///
    /// The time is longer than the clock can count.
    pub fn ticks<P: FixedScale, T: Storage, B: Bounds<T>>(&self, time: Fixed<Second, P, T, B>) -> Result<Ticks> {
        let clock = self.clock()?;
        let ticks = Exact::from_fixed(time).and_then(|time| clock.ticks_in(time, Rounding::NearestEven));
        ticks.ok_or_else(|| self.refuse("Its clock cannot count this time."))
    }

    /// The ticks between two samples, exact.
    ///
    /// # Errors
    ///
    /// It is a track of items.
    pub fn period(&self) -> Result<Ratio64> {
        match &self.offered.def.kind {
            TrackKindOwned::Series(grid) => Ok(grid.period),
            _ => Err(self.refuse("It has no samples.")),
        }
    }

    /// The element and the channels of its samples.
    ///
    /// # Errors
    ///
    /// It is a track of items.
    pub fn shape(&self) -> Result<SampleShape> {
        match (&self.offered.def.kind, &self.offered.def.items) {
            (TrackKindOwned::Series(grid), ItemsOwned::Numbers { element, .. }) => Ok(SampleShape::new(*element, grid.channels.0)),
            _ => Err(self.refuse("It has no samples.")),
        }
    }

    /// The signals of a bank: how wide each is, its levels and its names. A signal is named by its place in the list.
    ///
    /// # Errors
    ///
    /// It is no bank of digital signals.
    pub fn bank(&self) -> Result<&'a LevelsDefOwned> {
        match &self.offered.def.kind {
            TrackKindOwned::Levels(bank) => Ok(bank),
            _ => Err(self.refuse("It is no bank of digital signals.")),
        }
    }

    /// The error that refuses it for `reason`, a sentence.
    pub fn refuse(&self, reason: impl Into<String>) -> Error {
        Error::Track { number: self.number(), reason: reason.into() }
    }
}
