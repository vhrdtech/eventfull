//! A recording: a number of frames captured exactly as delivered into a WAV file or a store run, and a report of
//! everything that happened on the way.

use std::fmt;
use std::io::{Seek, Write};
use std::time::Duration;

use eventfull_audio_in::{
    AudioInput, Block, BlockMark, CaptureStream, Captured, EventOwned, Format, Period, RefusalOwned, SourceOwned, StopCauseOwned,
    StreamInfoOwned,
};
use eventfull_audio_record::{ClockEstimate, ClockFit, Finished, Recorder, RecorderOptions, Recording};
use eventfull_store::{RunOptions, Store};
use exact_units::units::{Frame, Item};
use exact_units::{Count, Nanos};
use shrink_wrap::prelude::RefVec;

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
    /// The run could not be written or read.
    Run(eventfull_audio_record::RecordError),
    /// The endpoint was not among those listed once its stream was open.
    EndpointGone,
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
            Self::Run(_) => write!(f, "the run could not be written or read"),
            Self::EndpointGone => write!(f, "the endpoint is no longer listed"),
            Self::NothingCame { waited } => write!(f, "the stream delivered nothing for {} ms", waited.as_millis()),
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Refused(e) => Some(e),
            Self::Wav(e) => Some(e),
            Self::Run(e) => Some(e),
            Self::EndpointGone | Self::NothingCame { .. } => None,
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

impl From<eventfull_audio_record::RecordError> for RecordError {
    fn from(e: eventfull_audio_record::RecordError) -> Self {
        Self::Run(e)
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
    /// The device position of the first block, as the device reported it.
    pub first_position: Option<u64>,
    /// The stream's start offset, when the device reports each block's position at the block's end.
    pub start_offset: Option<Count<Frame, u64>>,
    /// From the start of the device to the first block read.
    pub first_read: Option<Nanos<u64>>,
    /// The shortest and the longest time from a block's host time to the block being read: at least a block's duration
    /// where the host time is the first frame's, next to nothing where it is the end's.
    pub read_after: Option<(Nanos<u64>, Nanos<u64>)>,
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
    /// Samples a recording onto a run marked for bits set below their valid ones, which it stores without them.
    pub padded: Count<Item, u64>,
    /// The longest time between two blocks by their host times.
    pub longest_gap: Nanos<u64>,
    /// The first events of note, in order.
    pub noted: Vec<EventOwned>,
    /// Why the stream stopped, once it did.
    pub stop: Option<StopCauseOwned>,
    /// The samples written.
    pub stats: Stats,
    started: Option<u64>,
    last_time: Option<u64>,
    clock: ClockFit,
}

impl Report {
    fn new(info: StreamInfoOwned, asked: u64) -> Self {
        let stats = Stats::new(&info.format);
        let clock = ClockFit::new(info.format.rate.get());
        Self {
            info,
            asked: Count::new(asked),
            frames: Count::new(0),
            blocks: Count::new(0),
            first_position: None,
            start_offset: None,
            first_read: None,
            read_after: None,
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
            padded: Count::new(0),
            longest_gap: Nanos::new(0),
            noted: Vec::new(),
            stop: None,
            stats,
            started: None,
            last_time: None,
            clock,
        }
    }

    /// The device's rate against the host's clock, by a line through every block's times; `None` for a run too short to
    /// have one.
    pub fn clock(&self) -> Option<ClockEstimate> {
        self.clock.estimate()
    }

    /// Whether every frame asked for was written with no gap, overrun, lost event or padding bit set; a start offset
    /// loses nothing.
    pub fn clean(&self) -> bool {
        self.frames == self.asked
            && self.discontinuities.get() == 0
            && self.padded.get() == 0
            && self.overruns.get() == 0
            && self.events_lost.get() == 0
            && matches!(self.stop, None | Some(StopCauseOwned::Caller))
    }

    /// Takes the mark of a block written; its samples go to [Self::stats].
    fn block(&mut self, block: &BlockMark) {
        self.blocks = Count::new(self.blocks.get() + 1);
        self.frames = Count::new(self.frames.get() + u64::from(block.frames.get()));
        let (position, host_time, read_time) = (block.position.get(), block.host_time.get(), block.read_time.get());
        self.first_position.get_or_insert(position);
        if let (None, Some(started)) = (self.first_read, self.started) {
            self.first_read = Some(Nanos::new(read_time.saturating_sub(started)));
        }
        let count = |c: &mut Count<Item, u64>, on: bool| *c = Count::new(c.get() + u64::from(on));
        count(&mut self.flagged, block.flags.discontinuity);
        count(&mut self.silent, block.flags.silent);
        count(&mut self.timestamp_errors, block.flags.timestamp_error);
        if !block.flags.timestamp_error {
            if let Some(last) = self.last_time {
                self.longest_gap = Nanos::new(self.longest_gap.get().max(host_time.saturating_sub(last)));
            }
            self.last_time = Some(host_time);
            let after = Nanos::new(read_time.saturating_sub(host_time));
            let (least, most) = self.read_after.unwrap_or((after, after));
            self.read_after = Some((least.min(after), most.max(after)));
            self.clock.add(position, host_time);
        }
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
            EventOwned::Padding { samples, .. } => add(&mut self.padded, samples.get()),
            EventOwned::Started { at } => {
                self.started = Some(at.get());
                return;
            }
            EventOwned::StartOffset { frames } => {
                self.start_offset = Some(*frames);
                return;
            }
            EventOwned::Stopped { cause } => {
                self.stop = Some(cause.clone());
                return;
            }
            EventOwned::Unknown(_) => return,
        }
        if self.noted.len() < NOTED_MAX {
            self.noted.push(event);
        }
    }
}

/// Where a recording goes.
trait Sink {
    /// What the finished recording is.
    type Done;

    /// Takes the next block, its samples whole frames.
    fn block(&mut self, block: Block<'_>) -> Result<(), RecordError>;

    /// Takes what happened before the next block.
    fn event(&mut self, event: &EventOwned) -> Result<(), RecordError>;

    /// Lets time pass while nothing comes.
    fn idle(&mut self) -> Result<(), RecordError>;

    /// Ends the recording with what came.
    fn finish(self) -> Result<Self::Done, RecordError>;
}

/// A WAV file holds the samples only.
impl<W: Write + Seek> Sink for WavWriter<W> {
    type Done = W;

    fn block(&mut self, block: Block<'_>) -> Result<(), RecordError> {
        Ok(self.write(block.samples.as_slice())?)
    }

    fn event(&mut self, _event: &EventOwned) -> Result<(), RecordError> {
        Ok(())
    }

    fn idle(&mut self) -> Result<(), RecordError> {
        Ok(())
    }

    fn finish(self) -> Result<W, RecordError> {
        Ok(Self::finish(self)?)
    }
}

impl Sink for Recorder {
    type Done = Finished;

    fn block(&mut self, block: Block<'_>) -> Result<(), RecordError> {
        Ok(self.take(&Captured::Block(block))?)
    }

    fn event(&mut self, event: &EventOwned) -> Result<(), RecordError> {
        Ok(self.take(&Captured::Event(event.clone()))?)
    }

    fn idle(&mut self) -> Result<(), RecordError> {
        Ok(Self::idle(self)?)
    }

    fn finish(self) -> Result<Finished, RecordError> {
        Ok(Self::finish(self)?)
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
    let stream = input.open(id, format, period)?;
    capture(stream, frames, WavWriter::create(sink, &format)?)
}

/// What is recorded into a run, and what is kept beside it.
#[derive(Debug, Clone, Copy)]
pub struct Take<'a> {
    /// The endpoint's id.
    pub id: &'a str,
    /// The exact format.
    pub format: Format,
    /// The device period.
    pub period: Period,
    /// Frames to record.
    pub frames: Count<Frame, u64>,
    /// The person's note of the physical settings: cable, gain, switches.
    pub note: &'a str,
    /// What tells this stream's clock from the endpoint's others ([RecorderOptions::epoch]).
    pub epoch: u64,
}

/// Records `take` into a run of its own in `store`, with the source, the blocks' times and the events, as
/// [record] does into a file.
///
/// The run gets its map to the host clock where its blocks give one. What the stream still delivered past the last
/// frame asked for is left out.
///
/// # Errors
///
/// [RecordError::Refused] when the stream does not open or start, [RecordError::Run], or [RecordError::NothingCame].
pub fn record_run<I: AudioInput>(input: &I, take: &Take<'_>, store: &Store) -> Result<(Report, Finished), RecordError> {
    let stream = input.open(take.id, take.format, take.period)?;
    let listed = input.endpoints()?.into_iter().find(|e| e.id == take.id);
    let endpoint = listed.ok_or(RecordError::EndpointGone)?;
    let source = SourceOwned::new(stream.info().clone(), endpoint, input.state(take.id)?, take.note);
    let recorder = Recorder::begin(store, &source, RecorderOptions::new(RunOptions::live(), take.epoch))?;
    let (mut report, finished) = capture(stream, take.frames.get(), recorder)?;
    // the recorder marks the padding; the stream does not see it
    report.padded = finished.padded;
    Ok((report, finished))
}

/// The report of a recorded run, from what the run holds alone: the one its recording gave, when every frame reads
/// back. [Report::asked] is the frames it holds.
///
/// # Errors
///
/// [RecordError::Run] when a part of the run does not read.
pub fn replay(recording: &Recording) -> Result<Report, RecordError> {
    let mut info = recording.source().stream.clone();
    // a run may hold some of the stream's channels alone
    info.format = recording.format();
    let mut report = Report::new(info, recording.frames().get());
    let mut events = recording.events(None)?.into_iter().peekable();
    for block in recording.blocks(None)? {
        while let Some(event) = events.next_if(|e| e.to <= block.from) {
            report.event(event.item);
        }
        report.block(&block.item);
    }
    events.for_each(|e| report.event(e.item));
    recording.samples(None, |_, samples| report.stats.add(samples))?;
    Ok(report)
}

/// Starts `stream` and records `frames` frames of it into `sink`, which is ended with what came in any case.
fn capture<S: CaptureStream, K: Sink>(mut stream: S, frames: u64, mut sink: K) -> Result<(Report, K::Done), RecordError> {
    let mut report = Report::new(stream.info().clone(), frames);
    let captured = fill(&mut stream, &mut report, &mut sink);
    if captured.is_err() {
        stream.stop().ok();
    }
    let done = sink.finish();
    captured?;
    Ok((report, done?))
}

/// Takes blocks and events until the frames asked for came or the stream stopped.
fn fill<S: CaptureStream, K: Sink>(stream: &mut S, report: &mut Report, sink: &mut K) -> Result<(), RecordError> {
    stream.start()?;
    let frame_bytes = report.info.format.frame_bytes();
    let mut idle = Duration::ZERO;
    while report.frames.get() < report.asked.get() && report.stop.is_none() {
        match stream.next(WAIT)? {
            None => {
                idle += WAIT;
                if idle >= IDLE_MAX {
                    return Err(RecordError::NothingCame { waited: idle });
                }
                sink.idle()?;
            }
            Some(Captured::Block(block)) => {
                idle = Duration::ZERO;
                let block = cut(&block, report.asked.get() - report.frames.get(), frame_bytes);
                report.block(&BlockMark::from(&block));
                report.stats.add(block.samples.as_slice());
                sink.block(block)?;
            }
            Some(Captured::Event(event)) => {
                sink.event(&event)?;
                report.event(event);
            }
        }
    }
    if report.stop.is_none() { end(stream, report, sink) } else { Ok(()) }
}

/// Stops a stream that gave all the frames asked for, and takes the event that says so.
fn end<S: CaptureStream, K: Sink>(stream: &mut S, report: &mut Report, sink: &mut K) -> Result<(), RecordError> {
    stream.stop()?;
    if let Some(stopped) = drain(stream)? {
        sink.event(&stopped)?;
        report.event(stopped);
    }
    Ok(())
}

/// The first `left` frames of `block` at the most, of `frame_bytes` each.
fn cut<'a>(block: &'a Block<'_>, left: u64, frame_bytes: usize) -> Block<'a> {
    let frames = u32::try_from(left).map_or(block.frames.get(), |left| left.min(block.frames.get()));
    let samples = block.samples.as_slice();
    Block {
        position: block.position,
        frames: Count::new(frames),
        host_time: block.host_time,
        read_time: block.read_time,
        flags: block.flags,
        samples: RefVec::new_bytes(samples.get(..frames as usize * frame_bytes).unwrap_or(samples)),
        queued: block.queued,
    }
}

/// Reads a stopped stream to its end; the event that says why it stopped.
fn drain<S: CaptureStream>(stream: &mut S) -> Result<Option<EventOwned>, RecordError> {
    let mut waited = Duration::ZERO;
    while waited < DRAIN_MAX {
        match stream.next(WAIT)? {
            Some(Captured::Event(stopped @ EventOwned::Stopped { .. })) => return Ok(Some(stopped)),
            Some(_) => {}
            None => waited += WAIT,
        }
    }
    Ok(None)
}
