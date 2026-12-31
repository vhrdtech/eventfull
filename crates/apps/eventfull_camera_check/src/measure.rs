//! A stream run for a while and measured; its pictures are looked at by nobody and kept nowhere.

use std::time::{Duration, Instant};

use eventfull_camera_in::{Ask, CameraInput, CameraStream, Captured, EventOwned, FrameMark, RefusalOwned, StopCauseOwned, StreamInfoOwned};
use exact_units::units::{Frame, Item};
use exact_units::{Bytes, Count, Nanos};

use crate::fit::Fit;

/// Most frames whose times are kept for the rate: an hour at 240 a second.
const TIMES_MAX: usize = 900_000;

/// How long past its length a measurement waits for a camera that gives no frames.
const PATIENCE: Duration = Duration::from_secs(10);

/// How far a measurement is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measured {
    /// Since the first frame.
    pub time: Duration,
    /// Frames so far.
    pub frames: Count<Frame, u64>,
}

/// What a stream did.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The stream.
    pub info: StreamInfoOwned,
    /// Frames that came.
    pub frames: Count<Frame, u64>,
    /// Their bytes.
    pub bytes: Bytes<u64>,
    /// From the first frame's time to the last one's.
    pub time: Duration,
    /// Frames the driver counted that never came.
    pub lost: Count<Frame, u64>,
    /// Gaps whose length the driver's numbers do not tell.
    pub unknown_gaps: Count<Item, u64>,
    /// Frames that found the program too slow.
    pub dropped: Count<Frame, u64>,
    /// Frames longer than a frame may be.
    pub refused: Count<Frame, u64>,
    /// Frames the driver marked as damaged.
    pub damaged: Count<Frame, u64>,
    /// Frames that end early.
    pub cut: Count<Frame, u64>,
    /// Frames whose driver's time could not be.
    pub times_refused: Count<Frame, u64>,
    /// Events that say more than the counts: rates, stalls, controls.
    pub told: Vec<EventOwned>,
    /// The rate by the driver's times; `None` without them.
    pub driver: Option<Fit>,
    /// The rate by the arrivals.
    pub arrival: Option<Fit>,
    /// The least, the median and the most from a frame's driver's time to its arrival.
    pub transfer: Option<[Nanos<u64>; 3]>,
    /// Why the stream stopped; `None` when no frame came for too long.
    pub end: Option<StopCauseOwned>,
}

impl Report {
    /// Whether every frame came whole and in time, until the measurement ended the stream.
    pub fn clean(&self) -> bool {
        let wrong = self.lost.get()
            + self.unknown_gaps.get()
            + self.dropped.get()
            + self.refused.get()
            + self.damaged.get()
            + self.cut.get()
            + self.times_refused.get();
        let told = self.told.iter().any(|event| !matches!(event, EventOwned::ControlChanged { .. }));
        wrong == 0 && !told && self.frames.get() > 0 && self.end == Some(StopCauseOwned::Caller)
    }
}

/// Most events kept for the report; the counts go on.
const TOLD_MAX: usize = 1_000;

#[derive(Default)]
struct Times {
    driver: Vec<(u64, u64)>,
    arrival: Vec<(u64, u64)>,
    transfer: Vec<u64>,
}

impl Times {
    fn add(&mut self, mark: &FrameMark) {
        if self.arrival.len() >= TIMES_MAX {
            return;
        }
        let number = mark.number.get();
        self.arrival.push((number, mark.arrival.get()));
        if let Some(time) = mark.driver_time {
            self.driver.push((number, time.get()));
            self.transfer.push(mark.arrival.get().saturating_sub(time.get()));
        }
    }

    fn transfer(&mut self) -> Option<[Nanos<u64>; 3]> {
        self.transfer.sort_unstable();
        let at = |place: usize| self.transfer.get(place).copied().map(Nanos::new);
        Some([at(0)?, at(self.transfer.len() / 2)?, at(self.transfer.len().checked_sub(1)?)?])
    }
}

/// Opens camera `id` at `ask` and runs it for `length` of its frames' time, telling `progress` after each `every`.
///
/// # Errors
///
/// The backend's refusal.
pub fn measure<I: CameraInput>(
    input: &I,
    id: &str,
    ask: Ask,
    length: Duration,
    every: Duration,
    mut progress: impl FnMut(Measured),
) -> Result<Report, RefusalOwned> {
    let mut stream = input.open(id, ask)?;
    let mut report = Report {
        info: stream.info().clone(),
        frames: Count::new(0),
        bytes: Bytes::new(0),
        time: Duration::ZERO,
        lost: Count::new(0),
        unknown_gaps: Count::new(0),
        dropped: Count::new(0),
        refused: Count::new(0),
        damaged: Count::new(0),
        cut: Count::new(0),
        times_refused: Count::new(0),
        told: Vec::new(),
        driver: None,
        arrival: None,
        transfer: None,
        end: None,
    };
    let mut times = Times::default();
    let (mut first, mut next, mut stopping) = (None, every, false);
    stream.start()?;
    let started = Instant::now();
    loop {
        match stream.next(Duration::from_secs(1))? {
            None if started.elapsed() > length + PATIENCE => break,
            None => {}
            Some(Captured::Event(EventOwned::Stopped { cause })) => {
                report.end = Some(cause);
                break;
            }
            Some(Captured::Event(event)) => report.event(event),
            // frames that came after the length was reached
            Some(Captured::Frame { .. }) if stopping => {}
            Some(Captured::Frame { mark, .. }) => {
                report.frame(&mark);
                times.add(&mark);
                let since = mark.arrival.get().saturating_sub(*first.get_or_insert(mark.arrival.get()));
                report.time = Duration::from_nanos(since);
                if report.time >= next {
                    progress(Measured { time: report.time, frames: report.frames });
                    next += every;
                }
                if report.time >= length {
                    stopping = true;
                    stream.stop()?;
                }
            }
        }
    }
    report.driver = Fit::of(&times.driver);
    report.arrival = Fit::of(&times.arrival);
    report.transfer = times.transfer();
    Ok(report)
}

/// `count`, one more for `when`.
fn add(count: &mut Count<Frame, u64>, when: bool) {
    *count = Count::new(count.get() + u64::from(when));
}

impl Report {
    fn frame(&mut self, mark: &FrameMark) {
        add(&mut self.frames, true);
        self.bytes = Bytes::new(self.bytes.get() + u64::from(mark.bytes.get()));
        add(&mut self.damaged, mark.flags.damaged);
        add(&mut self.cut, mark.flags.cut);
        add(&mut self.times_refused, mark.flags.time_refused);
    }

    fn event(&mut self, event: EventOwned) {
        match event {
            EventOwned::Started { .. } => {}
            EventOwned::Lost { frames: Some(frames), .. } => self.lost = Count::new(self.lost.get().saturating_add(frames.get())),
            EventOwned::Lost { frames: None, .. } => self.unknown_gaps = Count::new(self.unknown_gaps.get() + 1),
            EventOwned::Dropped { frames, .. } => self.dropped = Count::new(self.dropped.get().saturating_add(frames.get())),
            EventOwned::Refused { .. } => add(&mut self.refused, true),
            event if self.told.len() < TOLD_MAX => self.told.push(event),
            _ => {}
        }
    }
}
