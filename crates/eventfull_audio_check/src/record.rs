//! A recording: a number of frames captured into a WAV file exactly as delivered, and a report of everything that
//! happened on the way.

use std::fmt;
use std::io::{Seek, Write};
use std::time::Duration;

use eventfull_audio_in::{
    AudioInput, BlockFlags, CaptureStream, Captured, EventOwned, Format, Period, RefusalOwned, StopCauseOwned, StreamInfoOwned,
};
use exact_units::units::{Frame, Item};
use exact_units::{Count, Nanos};

use crate::stats::Stats;
use crate::wav::{WavError, WavWriter};

/// How long one wait for the stream lasts.
const WAIT: Duration = Duration::from_millis(50);

/// How long a running stream may deliver nothing before the recording gives up.
const IDLE_MAX: Duration = Duration::from_secs(5);

/// How long the stream may take to end after it is stopped.
const DRAIN_MAX: Duration = Duration::from_secs(5);

/// Events kept in the report one by one; past it they are only counted.
const NOTED_MAX: usize = 256;

/// Why a recording did not finish.
#[derive(Debug)]
pub enum RecordError {
    /// The backend refused.
    Refused(RefusalOwned),
    /// The file could not be written.
    Wav(WavError),
    /// The stream ran and delivered nothing for this long.
    NothingCame {
        /// How long.
        waited: Duration,
    },
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(_) => write!(f, "the backend refused"),
            Self::Wav(_) => write!(f, "the recording could not be written"),
            Self::NothingCame { waited } => write!(f, "the stream delivered nothing for {} ms", waited.as_millis()),
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Refused(e) => Some(e),
            Self::Wav(e) => Some(e),
            Self::NothingCame { .. } => None,
        }
    }
}

impl From<RefusalOwned> for RecordError {
    fn from(e: RefusalOwned) -> Self {
        Self::Refused(e)
    }
}

impl From<WavError> for RecordError {
    fn from(e: WavError) -> Self {
        Self::Wav(e)
    }
}

/// Everything a recording saw.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The stream as opened.
    pub info: StreamInfoOwned,
    /// Frames asked for.
    pub asked: Count<Frame, u64>,
    /// Frames written; fewer than asked when the stream stopped first.
    pub frames: Count<Frame, u64>,
    /// Blocks taken.
    pub blocks: Count<Item, u64>,
    /// The device position of the first block.
    pub first_position: Option<u64>,
    /// Gaps in the device positions or flagged by the device.
    pub discontinuities: Count<Item, u64>,
    /// Frames lost in those gaps, as far as the positions tell.
    pub lost: Count<Frame, u64>,
    /// Times the host dropped frames for want of room.
    pub overruns: Count<Item, u64>,
    /// Frames the host dropped.
    pub overrun_frames: Count<Frame, u64>,
    /// Times the device delivered nothing for a while.
    pub stalls: Count<Item, u64>,
    /// Volume or mute changes.
    pub state_changes: Count<Item, u64>,
    /// Events the host had no room for.
    pub events_lost: Count<Item, u64>,
    /// Blocks with the device's discontinuity flag.
    pub flagged: Count<Item, u64>,
    /// Blocks the device marked silent.
    pub silent: Count<Item, u64>,
    /// Blocks the device could not timestamp.
    pub timestamp_errors: Count<Item, u64>,
    /// The longest time between two blocks by their host times.
    pub longest_gap: Nanos<u64>,
    /// The device's rate measured against the host's clock, from the first block to the last.
    pub measured_rate: Option<f64>,
    /// The first events of note, in order.
    pub noted: Vec<EventOwned>,
    /// Why the stream stopped, once it did.
    pub stop: Option<StopCauseOwned>,
    /// The samples written.
    pub stats: Stats,
    first_time: Option<(u64, u64)>,
    last_time: Option<(u64, u64)>,
}

impl Report {
    fn new(info: StreamInfoOwned, asked: u64) -> Self {
        let stats = Stats::new(&info.format);
        Self {
            info,
            asked: Count::new(asked),
            frames: Count::new(0),
            blocks: Count::new(0),
            first_position: None,
            discontinuities: Count::new(0),
            lost: Count::new(0),
            overruns: Count::new(0),
            overrun_frames: Count::new(0),
            stalls: Count::new(0),
            state_changes: Count::new(0),
            events_lost: Count::new(0),
            flagged: Count::new(0),
            silent: Count::new(0),
            timestamp_errors: Count::new(0),
            longest_gap: Nanos::new(0),
            measured_rate: None,
            noted: Vec::new(),
            stop: None,
            stats,
            first_time: None,
            last_time: None,
        }
    }

    /// Whether every frame asked for was written with no gap, overrun or lost event.
    pub fn clean(&self) -> bool {
        self.frames == self.asked
            && self.discontinuities.get() == 0
            && self.overruns.get() == 0
            && self.events_lost.get() == 0
            && matches!(self.stop, None | Some(StopCauseOwned::Caller))
    }

    fn block(&mut self, position: u64, host_time: u64, flags: BlockFlags, frames: u32, samples: &[u8]) {
        self.blocks = Count::new(self.blocks.get() + 1);
        self.frames = Count::new(self.frames.get() + u64::from(frames));
        self.first_position.get_or_insert(position);
        let count = |c: &mut Count<Item, u64>, on: bool| *c = Count::new(c.get() + u64::from(on));
        count(&mut self.flagged, flags.discontinuity);
        count(&mut self.silent, flags.silent);
        count(&mut self.timestamp_errors, flags.timestamp_error);
        if !flags.timestamp_error {
            if let Some((_, last)) = self.last_time {
                self.longest_gap = Nanos::new(self.longest_gap.get().max(host_time.saturating_sub(last)));
            }
            self.first_time.get_or_insert((position, host_time));
            self.last_time = Some((position, host_time));
            if let (Some((p0, t0)), Some((p1, t1))) = (self.first_time, self.last_time)
                && t1 > t0
            {
                #[expect(clippy::cast_precision_loss, reason = "a measurement printed to a few digits")]
                let rate = (p1.saturating_sub(p0)) as f64 / ((t1 - t0) as f64 / 1e9);
                self.measured_rate = Some(rate);
            }
        }
        self.stats.add(samples);
    }

    fn event(&mut self, event: EventOwned) {
        let add = |c: &mut Count<Item, u64>, n: u64| *c = Count::new(c.get() + n);
        match &event {
            EventOwned::Discontinuity { lost, .. } => {
                add(&mut self.discontinuities, 1);
                self.lost = Count::new(self.lost.get() + lost.map_or(0, Count::get));
            }
            EventOwned::Overrun { frames, .. } => {
                add(&mut self.overruns, 1);
                self.overrun_frames = Count::new(self.overrun_frames.get() + frames.get());
            }
            EventOwned::Stalled { .. } => add(&mut self.stalls, 1),
            EventOwned::StateChanged { .. } => add(&mut self.state_changes, 1),
            EventOwned::EventsLost { count } => add(&mut self.events_lost, count.get()),
            EventOwned::Started | EventOwned::Stopped { .. } | EventOwned::Unknown(_) => return,
        }
        if self.noted.len() < NOTED_MAX {
            self.noted.push(event);
        }
    }
}

/// Records `frames` frames of endpoint `id` at exactly `format` into a WAV file written to `sink`.
///
/// Blocks are written as delivered, gaps included as they are: nothing is filled or converted. The last block is cut
/// at the frame asked for. A stream that stops early ends the recording with what came, its cause in
/// [Report::stop].
///
/// # Errors
///
/// [RecordError::Refused] when the stream does not open or start, [RecordError::Wav], or
/// [RecordError::NothingCame].
pub fn record<I: AudioInput, W: Write + Seek>(
    input: &I,
    id: &str,
    format: Format,
    period: Period,
    frames: u64,
    sink: W,
) -> Result<(Report, W), RecordError> {
    let mut stream = input.open(id, format, period)?;
    let mut report = Report::new(stream.info().clone(), frames);
    let mut wav = WavWriter::create(sink, &format)?;
    let frame_bytes = format.frame_bytes();
    stream.start()?;
    let mut idle = Duration::ZERO;
    while report.frames.get() < frames {
        match stream.next(WAIT)? {
            None => {
                idle += WAIT;
                if idle >= IDLE_MAX {
                    stream.stop().ok();
                    return Err(RecordError::NothingCame { waited: idle });
                }
            }
            Some(Captured::Block(block)) => {
                idle = Duration::ZERO;
                let left = frames - report.frames.get();
                let take = u32::try_from(left).map_or(block.frames.get(), |left| left.min(block.frames.get()));
                let samples = block.samples.as_slice();
                let samples = samples.get(..take as usize * frame_bytes).unwrap_or(samples);
                wav.write(samples)?;
                report.block(block.position.get(), block.host_time.get(), block.flags, take, samples);
            }
            Some(Captured::Event(EventOwned::Stopped { cause })) => {
                report.stop = Some(cause);
                break;
            }
            Some(Captured::Event(event)) => report.event(event),
        }
    }
    if report.stop.is_none() {
        stream.stop()?;
        report.stop = drain(&mut stream)?;
    }
    Ok((report, wav.finish()?))
}

/// Reads a stopped stream to its end; the cause it gives.
fn drain<S: CaptureStream>(stream: &mut S) -> Result<Option<StopCauseOwned>, RecordError> {
    let mut waited = Duration::ZERO;
    while waited < DRAIN_MAX {
        match stream.next(WAIT)? {
            Some(Captured::Event(EventOwned::Stopped { cause })) => return Ok(Some(cause)),
            Some(_) => {}
            None => waited += WAIT,
        }
    }
    Ok(None)
}
