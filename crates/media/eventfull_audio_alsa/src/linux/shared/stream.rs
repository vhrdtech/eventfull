//! A shared stream: samples of the sound server's source on a thread of its own.
//!
//! Positions count the frames received. The server names no time of a frame, so a block's host time is when it was
//! read, less its own length and the source's latency as last asked: good to some milliseconds. Samples a server drops
//! for a reader that does not keep up are not told by the protocol, so no gap can be seen there.

use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use eventfull_audio_in::ring::{BlockMeta, RingSize, RingWriter, ring};
use eventfull_audio_in::{
    BlockFlags, Continuity, EngineLevels, EventOwned, Format, Mode, Period, RefusalOwned, StopCauseOwned, StreamInfoOwned, VolumeOwned,
};
use eventfull_pulse::message::{Event, Record, Source, VOLUME_NORM, gain_db};
use eventfull_pulse::{Client, DATA_BYTES_MAX, Error, Incoming, REPLY_WAIT, RequestId};
use exact_units::units::Frame;
use exact_units::{Count, Fixed, Index, Nanos};

use super::{Served, Target, code, format, gain, levels, refusal};
use crate::linux::capture::{
    AlsaStream, Command, Handles, Opened, RING_EVENTS, STALL_PERIODS, STALL_WAIT_MIN, period_frames, period_span, ring_slots,
};
use crate::linux::clock;
use crate::linux::input::Settings;
use crate::procfs::Proc;

/// The period unless asked: a level meter's step, light for the server.
pub(super) const PERIOD_DEFAULT: Nanos<u64> = Nanos::new(20_000_000);

/// The shortest period: the server mixes in steps of some milliseconds.
pub(super) const PERIOD_MIN: Nanos<u64> = Nanos::new(5_000_000);

/// The longest period.
const PERIOD_MAX: Nanos<u64> = Nanos::new(500_000_000);

/// How often the source's latency is asked.
const DELAY_EVERY: Duration = Duration::from_millis(500);

/// Longest wait on the server before a command is looked for.
const COMMAND_EVERY: Duration = Duration::from_millis(20);

/// Opens endpoint `id` through the sound server, stopped.
pub(crate) fn open(settings: &Settings, id: &str, period: Period) -> Result<AlsaStream, RefusalOwned> {
    let target = Target::find(&settings.proc, id)?;
    let id = id.to_owned();
    let settings = settings.clone();
    AlsaStream::over("shared capture", move |handles| run(&settings, &id, target, period, handles))
}

/// The capture thread: makes the stream, waits for start, captures until stop or a fault, then names the cause.
fn run(settings: &Settings, id: &str, target: Target, period: Period, handles: &Handles) -> StopCauseOwned {
    let (mut session, opened) = match Session::open(settings, id, target, period) {
        Ok(open) => open,
        Err(refusal) => {
            handles.ready.send(Err(refusal)).ok();
            return StopCauseOwned::Caller;
        }
    };
    if handles.ready.send(Ok(opened)).is_err() {
        return StopCauseOwned::Caller;
    }
    let cause = session.run(handles);
    session.blocks.writer.event(EventOwned::Stopped { cause: cause.clone() });
    cause
}

/// The period asked of the server.
fn asked(period: Period) -> Result<Nanos<u64>, RefusalOwned> {
    match period {
        Period::Default => Ok(PERIOD_DEFAULT),
        Period::Minimum => Ok(PERIOD_MIN),
        Period::Asked { period } if period < PERIOD_MIN => Err(RefusalOwned::PeriodRefused { asked: period, min: PERIOD_MIN }),
        Period::Asked { period } => Ok(period.min(PERIOD_MAX)),
        Period::Unknown(_) => Err(RefusalOwned::Unsupported { what: "a period of a newer wire revision".to_owned() }),
    }
}

/// Frames of one block and the bytes they take: at most what the server sends at a time.
fn block(period: Period, format: &Format) -> Result<(Count<Frame, u32>, u32), RefusalOwned> {
    let frame = format.frame_bytes();
    let most = (DATA_BYTES_MAX / frame) as u64;
    let frames = period_frames(asked(period)?, format.rate).get().min(most);
    let bytes = frames * frame as u64;
    let small = |n: u64| u32::try_from(n).expect("a block is at most 256 KiB");
    Ok((Count::new(small(frames)), small(bytes)))
}

/// The stream on the capture thread.
struct Session {
    client: Client,
    proc: Proc,
    target: Target,
    /// The source's number on the server.
    source: u32,
    /// The stream's channel on the server.
    channel: u32,
    blocks: Blocks,
    wait: Duration,
    levels: EngineLevels,
    /// The requests under way.
    starting: Option<RequestId>,
    asked_delay: Option<RequestId>,
    asked_source: Option<RequestId>,
}

impl Session {
    fn open(settings: &Settings, id: &str, target: Target, period: Period) -> Result<(Self, Opened), RefusalOwned> {
        let unsupported = |what: &str| RefusalOwned::Unsupported { what: what.to_owned() };
        let client = settings.desktop.connect(&settings.asker.application).map_err(|error| refusal(&error))?;
        let mut client = client.ok_or_else(|| unsupported("shared use: no sound server runs for this user"))?;
        let refused = |error: Error| refusal(&error);
        // Subscribed before the source is read, so no change falls between.
        client.subscribe().map_err(refused)?;
        let served = Served::read(&mut client).map_err(refused)?;
        let source = served.of(&target);
        let source = source.ok_or_else(|| unsupported("shared use: the sound server does not have the device now"))?;
        let format = format(source);
        let (frames, bytes) = block(period, &format)?;
        let record = Record {
            source: source.index,
            rate: source.spec.rate,
            map: source.map.clone(),
            fragment: bytes,
            name: "Sound input".to_owned(),
        };
        let recording = client.record(&record).map_err(refused)?;
        if recording.spec != record.spec() {
            return Err(unsupported("shared use: the sound server gives another format than its source has"));
        }
        let period = period_span(frames, format.rate);
        let slot = bytes as usize;
        let size = RingSize {
            slots: Count::new(ring_slots(period)),
            slot_bytes: slot,
            events: Count::new(RING_EVENTS),
        };
        let (writer, reader) = ring(size);
        let frame = u32::try_from(format.frame_bytes()).expect("a frame is at most 32 channels of 4 bytes");
        let info = StreamInfoOwned {
            endpoint: id.to_owned(),
            format,
            period,
            buffer: Count::new(recording.buffer / frame),
            backend: crate::BACKEND_SHARED.to_owned(),
            realtime: false,
            mode: Mode::Shared,
        };
        let session = Self {
            client,
            proc: settings.proc.clone(),
            target,
            source: source.index,
            channel: recording.channel,
            blocks: Blocks { writer, format, slot, position: 0, delay: None },
            wait: Duration::from_nanos(period.get()).saturating_mul(STALL_PERIODS).max(STALL_WAIT_MIN),
            levels: levels(source),
            starting: None,
            asked_delay: None,
            asked_source: None,
        };
        Ok((session, Opened { info, reader }))
    }

    /// Waits for start, then captures until a stop command or a fault; the cause.
    fn run(&mut self, handles: &Handles) -> StopCauseOwned {
        match handles.commands.recv() {
            Ok(Command::Start) => {}
            Ok(Command::Stop) | Err(_) => {
                handles.replies.try_send(Ok(())).ok();
                return StopCauseOwned::Caller;
            }
        }
        let started = clock::now();
        // Told before the server is asked: its first samples may come before its answer.
        self.blocks.writer.event(EventOwned::Started { at: started });
        let cause = self.capture(Continuity::new(self.blocks.format.rate, started), handles);
        if self.starting.is_some() {
            let what = format!("the sound server did not start the stream: {cause:?}");
            handles.replies.try_send(Err(RefusalOwned::WrongState { what })).ok();
        }
        cause
    }

    fn capture(&mut self, mut continuity: Continuity, handles: &Handles) -> StopCauseOwned {
        match self.client.run(self.channel) {
            Ok(number) => self.starting = Some(number),
            Err(error) => return cause(&error),
        }
        let begun = Instant::now();
        let (mut last, mut asked) = (begun, None::<Instant>);
        loop {
            if stopped(handles) {
                return StopCauseOwned::Caller;
            }
            if self.starting.is_some() && begun.elapsed() >= REPLY_WAIT {
                return cause(&Error::Silent { call: "to start the stream" });
            }
            if asked.is_none_or(|asked| asked.elapsed() >= DELAY_EVERY) {
                asked = Some(Instant::now());
                match self.client.ask_delay(self.channel) {
                    Ok(number) => self.asked_delay = Some(number),
                    Err(error) => return cause(&error),
                }
            }
            match self.take(&mut continuity, handles) {
                Ok(true) => last = Instant::now(),
                Ok(false) if last.elapsed() >= self.wait => {
                    let waited = Nanos::new(u64::try_from(self.wait.as_nanos()).unwrap_or(u64::MAX));
                    self.blocks.writer.event(EventOwned::Stalled { waited });
                    last = Instant::now();
                }
                Ok(false) => {}
                Err(cause) => return cause,
            }
        }
    }

    /// Takes the next thing the server sent; whether samples came.
    fn take(&mut self, continuity: &mut Continuity, handles: &Handles) -> Result<bool, StopCauseOwned> {
        let failed = |error: Error| cause(&error);
        let version = self.client.version();
        match self.client.next(COMMAND_EVERY).map_err(failed)? {
            Some(Incoming::Samples { channel, bytes }) if channel == self.channel => self.blocks.take(bytes, continuity).map_err(failed),
            Some(Incoming::Reply(number, _)) if self.starting == Some(number) => {
                self.starting = None;
                handles.replies.try_send(Ok(())).ok();
                Ok(false)
            }
            Some(Incoming::Reply(number, answer)) if self.asked_delay == Some(number) => {
                self.blocks.delay = Some(Client::delay(answer).map_err(failed)?);
                Ok(false)
            }
            Some(Incoming::Reply(number, answer)) if self.asked_source == Some(number) => {
                let source = Client::source(answer, version).map_err(failed)?;
                self.source_changed(&source);
                Ok(false)
            }
            Some(Incoming::Refused(number, code)) if self.starting == Some(number) => {
                Err(cause(&Error::Refused { call: "to start the stream", code }))
            }
            Some(Incoming::Event(event)) => self.told(event).map(|()| false),
            // Other answers: a refused question about the source or its latency leaves what is known of them.
            None | Some(Incoming::Samples { .. } | Incoming::Reply(..) | Incoming::Refused(..)) => Ok(false),
        }
    }

    /// Takes an event of the server; the cause when it ends the stream.
    fn told(&mut self, event: Event) -> Result<(), StopCauseOwned> {
        match event {
            Event::SourceChanged { index } if index == self.source => {
                self.asked_source = Some(self.client.ask_source(index).map_err(|error| cause(&error))?);
                Ok(())
            }
            Event::SourceGone { index } if index == self.source => Err(self.gone()),
            // A stream moved gives the samples of another device from then on.
            Event::StreamKilled { channel } | Event::StreamMoved { channel } if channel == self.channel => Err(self.gone()),
            _ => Ok(()),
        }
    }

    /// Why the source went away: with its card, or taken from the server by a program that uses the card alone.
    fn gone(&self) -> StopCauseOwned {
        match &self.target {
            Target::Card(found) if self.proc.card(&found.card.id).is_some() => StopCauseOwned::Invalidated { code: 0 },
            Target::Card(_) | Target::Source(_) => StopCauseOwned::DeviceGone,
        }
    }

    /// Tells the server's gain and mute when they changed.
    fn source_changed(&mut self, source: &Source) {
        let now = levels(source);
        if now == self.levels {
            return;
        }
        self.levels = now;
        let part = |volume: u32| (f64::from(volume) / f64::from(VOLUME_NORM)) as f32;
        let loudest = source.volumes.iter().copied().max().unwrap_or(VOLUME_NORM);
        let volume = VolumeOwned {
            master: now.gain,
            scalar: Fixed::try_new(part(loudest)).expect("a volume's part of the full one is a finite number"),
            channels: source.volumes.iter().map(|volume| gain(gain_db(*volume))).collect(),
        };
        self.blocks.writer.event(EventOwned::StateChanged { volume, mute: now.mute });
    }
}

/// Whether the stream's owner stopped it or went away.
fn stopped(handles: &Handles) -> bool {
    match handles.commands.try_recv() {
        Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
            handles.replies.try_send(Ok(())).ok();
            true
        }
        Ok(Command::Start) => {
            let what = "the stream already started".to_owned();
            handles.replies.try_send(Err(RefusalOwned::WrongState { what })).ok();
            false
        }
        Err(TryRecvError::Empty) => false,
    }
}

/// The samples on their way into the ring.
struct Blocks {
    writer: RingWriter,
    format: Format,
    /// Bytes of one slot of the ring: a whole number of frames.
    slot: usize,
    position: u64,
    /// The source's latency as last told.
    delay: Option<Duration>,
}

impl Blocks {
    /// Puts samples just read into the ring, a slot at a time; whether there were any.
    fn take(&mut self, bytes: &[u8], continuity: &mut Continuity) -> Result<bool, Error> {
        let frame = self.format.frame_bytes();
        if !bytes.len().is_multiple_of(frame) {
            return Err(Error::Malformed { what: "samples that end within a frame" });
        }
        let read_time = clock::now();
        let mut left = bytes.len() / frame;
        for part in bytes.chunks(self.slot) {
            let frames = u32::try_from(part.len() / frame).expect("a block is at most 256 KiB");
            let behind = period_span(Count::new(u32::try_from(left).expect("a block is at most 256 KiB")), self.format.rate);
            let delay = self.delay.map_or(0, |delay| u64::try_from(delay.as_nanos()).unwrap_or(u64::MAX));
            left -= part.len() / frame;
            let meta = BlockMeta {
                position: Index::new(self.position),
                frames: Count::new(frames),
                host_time: Nanos::new(read_time.get().saturating_sub(behind.get()).saturating_sub(delay)),
                read_time,
                flags: BlockFlags {
                    discontinuity: false,
                    silent: false,
                    timestamp_error: self.delay.is_none(),
                },
                queued: u32::try_from(left).ok().map(Count::new),
            };
            for event in continuity.block(&meta) {
                self.writer.event(event);
            }
            self.writer.buffer(part.len()).expect("a slot holds a part").copy_from_slice(part);
            self.writer.commit(meta, part.len());
            self.position = self.position.saturating_add(u64::from(frames));
        }
        Ok(!bytes.is_empty())
    }
}

/// The cause a server's `error` stops a stream with. A server that closed the connection restarted or was stopped:
/// a new stream may find it again.
fn cause(error: &Error) -> StopCauseOwned {
    match error {
        Error::Closed => StopCauseOwned::Invalidated { code: 0 },
        _ => StopCauseOwned::Failed { call: error.to_string(), code: code(error) },
    }
}
