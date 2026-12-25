//! [AlsaStream]: capture from a card's `hw:` device on a thread of its own, frames read in place from the mapped
//! buffer.
//!
//! The stop threshold is ALSA's boundary, so an xrun never stops the card: its pointer keeps counting. When more than
//! a buffer waits, the oldest frames were overwritten; the thread skips them and one period more, and the block after
//! the gap stands at its true position, flagged. Positions count frames since the start, so the frames lost are exact.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alsa::pcm::{PCM, State, TstampType};
use alsa::poll::{Descriptors, pollfd};
use alsa::{Ctl, ValueOr};
use eventfull_audio_in::ring::{BlockMeta, Next, RingReader, RingSize, RingWriter, ring};
use eventfull_audio_in::{
    BlockFlags, CaptureStream, Captured, Continuity, EventOwned, Format, Mode, Period, Periods, Rate, RefusalOwned, StopCauseOwned,
    StreamInfoOwned, VolumeOwned,
};
use exact_units::units::Frame;
use exact_units::{Bytes, Count, Index, Nanos};

use super::card::{self, EAGAIN, EPIPE, ESTRPIPE, Found, refused};
use super::formats::{Carried, carrying};
use super::input::Settings;
use super::probe::{self, Reading};
use super::reserve::{self, Refused, Reservation};
use super::{clock, mixer, state};
use crate::procfs::Stream;

/// Time the ring holds: how long the reader may fall behind before blocks drop.
const RING_SPAN: Duration = Duration::from_secs(2);

/// Fewest blocks the ring holds.
const RING_SLOTS_MIN: u16 = 8;

/// Most blocks the ring holds.
const RING_SLOTS_MAX: u16 = 4096;

/// Events the ring holds besides its blocks.
pub(super) const RING_EVENTS: u16 = 64;

/// Longest wait for the capture thread to open the device or answer a command; a holder of the reservation may take
/// two seconds to let go.
const COMMAND_WAIT_MAX: Duration = Duration::from_secs(8);

/// Periods without frames before the thread reports a stall.
pub(super) const STALL_PERIODS: u32 = 4;

/// Shortest wait before a stall is reported.
pub(super) const STALL_WAIT_MIN: Duration = Duration::from_millis(100);

/// Periods the card's buffer holds.
const BUFFER_PERIODS: u32 = 4;

/// Opens tried while a sound server that let go of the card closes it.
const OPEN_TRIES_MAX: u32 = 20;

/// Wait between those opens.
const OPEN_RETRY: Duration = Duration::from_millis(50);

/// Most descriptors polled: the device's and its card's controls, a few each.
const POLL_FDS_MAX: usize = 16;

/// Control events read in one go before the levels are read again.
const CTL_EVENTS_MAX: u32 = 64;

/// One second, the span a rate counts frames over.
const SECOND: Duration = Duration::from_secs(1);

/// What a stream's owner asks of its capture thread.
pub(super) enum Command {
    /// Captures from now on.
    Start,
    /// Ends the stream.
    Stop,
}

/// What the capture thread hands back once the device is open.
pub(super) struct Opened {
    /// The stream as opened.
    pub(super) info: StreamInfoOwned,
    /// Where its blocks and events are read.
    pub(super) reader: RingReader,
}

/// The capture thread's ends of a stream: it tells once that the device is open, then answers commands.
pub(super) struct Handles {
    /// Told once, before any command comes.
    pub(super) ready: SyncSender<Result<Opened, RefusalOwned>>,
    /// What the stream's owner asks.
    pub(super) commands: Receiver<Command>,
    /// The answer to each command.
    pub(super) replies: SyncSender<Result<(), RefusalOwned>>,
}

/// A capture stream on a thread of its own: of a card's `hw:` device, or shared through the desktop's sound server.
///
/// Blocks of a `hw:` device come in the card's own format, with their positions, `CLOCK_MONOTONIC` times and flags; xruns as
/// discontinuities with the frames lost, stalls and gain or mute changes arrive as events in order, and
/// [EventOwned::Stopped] ends the stream. The card's device reservation is held while the stream is open.
pub struct AlsaStream {
    info: StreamInfoOwned,
    commands: SyncSender<Command>,
    replies: Receiver<Result<(), RefusalOwned>>,
    reader: RingReader,
    thread: Option<JoinHandle<StopCauseOwned>>,
    ended: bool,
}

impl AlsaStream {
    /// Opens `id` at exactly `format`, stopped.
    pub(crate) fn open(settings: &Settings, id: &str, format: Format, period: Period) -> Result<Self, RefusalOwned> {
        format.check().map_err(|why| RefusalOwned::InvalidFormat { why: why.to_string() })?;
        let owned = id.to_owned();
        let settings = settings.clone();
        Self::over("alsa capture", move |handles| run(&settings, &owned, format, period, handles))
    }

    /// The stream that `capture` runs on a thread named `name`, once that says it is open.
    pub(super) fn over(name: &str, capture: impl FnOnce(&Handles) -> StopCauseOwned + Send + 'static) -> Result<Self, RefusalOwned> {
        let (ready_tx, ready_rx) = sync_channel(1);
        let (command_tx, command_rx) = sync_channel(2);
        let (reply_tx, reply_rx) = sync_channel(2);
        let handles = Handles { ready: ready_tx, commands: command_rx, replies: reply_tx };
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || capture(&handles))
            .map_err(|error| backend("spawn", &error))?;
        let opened = match ready_rx.recv_timeout(COMMAND_WAIT_MAX) {
            Ok(Ok(opened)) => opened,
            Ok(Err(refusal)) => {
                thread.join().ok();
                return Err(refusal);
            }
            Err(error) => return Err(thread_lost("open", &error)),
        };
        Ok(Self {
            info: opened.info,
            commands: command_tx,
            replies: reply_rx,
            reader: opened.reader,
            thread: Some(thread),
            ended: false,
        })
    }

    fn command(&self, command: Command) -> Result<(), RefusalOwned> {
        if self.commands.try_send(command).is_err() {
            return Ok(());
        }
        match self.replies.recv_timeout(COMMAND_WAIT_MAX) {
            Ok(reply) => reply,
            Err(RecvTimeoutError::Disconnected) => Ok(()),
            Err(error) => Err(thread_lost("a command", &error)),
        }
    }
}

fn backend(call: &str, error: &std::io::Error) -> RefusalOwned {
    RefusalOwned::Backend {
        call: call.to_owned(),
        code: error.raw_os_error().unwrap_or(0),
        text: error.to_string(),
    }
}

fn thread_lost(what: &str, error: &dyn std::error::Error) -> RefusalOwned {
    RefusalOwned::Backend {
        call: format!("the capture thread's answer to {what}"),
        code: 0,
        text: error.to_string(),
    }
}

impl CaptureStream for AlsaStream {
    fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        if self.ended {
            return Err(RefusalOwned::WrongState { what: "the stream ended".to_owned() });
        }
        self.command(Command::Start)
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        self.command(Command::Stop)
    }

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        if self.ended {
            return Err(RefusalOwned::WrongState {
                what: "the stream stopped and its last event was delivered".to_owned(),
            });
        }
        match self.reader.next(wait) {
            Next::Captured(Captured::Event(event)) => {
                self.ended = matches!(event, EventOwned::Stopped { .. });
                Ok(Some(Captured::Event(event)))
            }
            Next::Captured(block) => Ok(Some(block)),
            Next::Waiting => Ok(None),
            Next::Ended => {
                // The thread found no room for its last event: its cause comes from the thread itself.
                self.ended = true;
                let cause = match self.thread.take().map(JoinHandle::join) {
                    Some(Ok(cause)) => cause,
                    Some(Err(_)) | None => StopCauseOwned::Failed { call: "the capture thread".to_owned(), code: 0 },
                };
                Ok(Some(Captured::Event(EventOwned::Stopped { cause })))
            }
        }
    }
}

impl Drop for AlsaStream {
    fn drop(&mut self) {
        // The thread sees the command within one stall wait; a full channel already holds a stop or a start it answers.
        self.commands.try_send(Command::Stop).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// The capture thread: opens the device, waits for start, captures until stop or a fault, then names the cause.
fn run(settings: &Settings, id: &str, format: Format, period: Period, handles: &Handles) -> StopCauseOwned {
    let (mut session, opened) = match Session::open(settings, id, format, period) {
        Ok(open) => open,
        Err(refusal) => {
            handles.ready.send(Err(refusal)).ok();
            return StopCauseOwned::Caller;
        }
    };
    if handles.ready.send(Ok(opened)).is_err() {
        return StopCauseOwned::Caller;
    }
    let cause = session.run(&handles.commands, &handles.replies);
    session.writer.event(EventOwned::Stopped { cause: cause.clone() });
    cause
}

/// The device as set up for a stream.
struct Setup {
    reading: Reading,
    period: Count<Frame, u32>,
    buffer: Count<Frame, u32>,
    stamped: bool,
}

/// Why a setup failed: the format or period not taken, or another refusal.
enum Failed {
    Format,
    Refused(RefusalOwned),
}

impl From<RefusalOwned> for Failed {
    fn from(refusal: RefusalOwned) -> Self {
        Self::Refused(refusal)
    }
}

fn alsa_failed(error: &alsa::Error) -> Failed {
    Failed::Refused(refused(error))
}

/// Frames of `period` at `rate`, rounded to nearest; at least one.
pub(super) fn period_frames(period: Nanos<u64>, rate: Rate) -> Count<Frame, u64> {
    let second = SECOND.as_nanos();
    let frames = (u128::from(period.get()) * u128::from(rate.get()) + second / 2) / second;
    Count::new(u64::try_from(frames).unwrap_or(u64::MAX).max(1))
}

/// The time `frames` take at `rate`, rounded down.
pub(super) fn period_span(frames: Count<Frame, u32>, rate: Rate) -> Nanos<u64> {
    let nanos = u128::from(frames.get()) * SECOND.as_nanos() / u128::from(rate.get().max(1));
    Nanos::new(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// The period a stream asks for when it asks `period` of a card whose periods are `periods`.
fn asked_period(period: Period, periods: &Periods) -> Result<Nanos<u64>, RefusalOwned> {
    match period {
        Period::Default => Ok(periods.default),
        Period::Minimum => Ok(periods.min),
        Period::Asked { period } if period < periods.min => Err(RefusalOwned::PeriodRefused { asked: period, min: periods.min }),
        Period::Asked { period } => Ok(period),
        Period::Unknown(_) => Err(RefusalOwned::Unsupported { what: "a period of a newer wire revision".to_owned() }),
    }
}

/// Sets `pcm` up for `format` and `period`: hardware parameters exactly as asked, the stop threshold at the boundary,
/// `CLOCK_MONOTONIC` timestamps.
fn setup(pcm: &PCM, carried: &Carried, format: &Format, period: Period) -> Result<Setup, Failed> {
    let reading = hardware(pcm, carried, format, period)?;
    if probe::committed_valid_bits(pcm, carried).map_err(|e| alsa_failed(&e))? != format.valid.get() {
        return Err(Failed::Format);
    }
    let current = pcm.hw_params_current().map_err(|e| alsa_failed(&e))?;
    let period = current.get_period_size().map_err(|e| alsa_failed(&e))?;
    let buffer = current.get_buffer_size().map_err(|e| alsa_failed(&e))?;
    let stamped = software(pcm, period).map_err(|e| alsa_failed(&e))?;
    let frames = |n: alsa::pcm::Frames| u32::try_from(n).ok().filter(|&n| n > 0).map(Count::new);
    match (frames(period), frames(buffer)) {
        (Some(period), Some(buffer)) => Ok(Setup { reading, period, buffer, stamped }),
        _ => Err(Failed::Refused(RefusalOwned::Backend {
            call: "snd_pcm_hw_params_current".to_owned(),
            code: 0,
            text: format!("a period of {period} and a buffer of {buffer} frames"),
        })),
    }
}

/// Commits `pcm`'s hardware parameters for exactly `format`, with the period nearest `period`; how it is read.
fn hardware(pcm: &PCM, carried: &Carried, format: &Format, period: Period) -> Result<Reading, Failed> {
    let (space, reading) = probe::space(pcm)?;
    let reading = reading
        .ok_or_else(|| Failed::Refused(RefusalOwned::Unsupported { what: "the card offers non-interleaved access only".to_owned() }))?;
    let rate = format.rate.get();
    space.set_format(carried.alsa).map_err(|_refused| Failed::Format)?;
    space.set_channels(u32::from(format.channels.get())).map_err(|_refused| Failed::Format)?;
    space.set_rate(rate, ValueOr::Nearest).map_err(|_refused| Failed::Format)?;
    if space.get_rate().ok() != Some(rate) {
        return Err(Failed::Format);
    }
    let asked = asked_period(period, &probe::periods(&space))?;
    let frames = alsa::pcm::Frames::try_from(period_frames(asked, format.rate).get()).unwrap_or(alsa::pcm::Frames::MAX);
    space.set_period_size_near(frames, ValueOr::Nearest).map_err(|e| alsa_failed(&e))?;
    space.set_periods_near(BUFFER_PERIODS, ValueOr::Nearest).map_err(|e| alsa_failed(&e))?;
    pcm.hw_params(&space).map_err(|e| alsa_failed(&e))?;
    Ok(reading)
}

/// Commits `pcm`'s software parameters: woken each `period` frames, never started or stopped by a threshold, stamped;
/// whether the stamps are on `CLOCK_MONOTONIC`.
fn software(pcm: &PCM, period: alsa::pcm::Frames) -> alsa::Result<bool> {
    let sw = pcm.sw_params_current()?;
    let boundary = sw.get_boundary()?;
    sw.set_start_threshold(boundary)?;
    sw.set_stop_threshold(boundary)?;
    sw.set_avail_min(period)?;
    sw.set_tstamp_mode(true)?;
    // A kernel that cannot stamp on CLOCK_MONOTONIC stamps on the wall clock: its times are flagged, not mixed in.
    let stamped = sw.set_tstamp_type(TstampType::Monotonic).is_ok();
    pcm.sw_params(&sw)?;
    Ok(stamped)
}

/// Takes the card's reservation, asking its holder to let go; whether a holder let go. Without a session bus nobody can
/// hold it, and nothing is taken.
pub(super) fn reserve_card(settings: &Settings, found: &Found) -> Result<(Option<Reservation>, bool), RefusalOwned> {
    match reserve::reserve(found.card.index, &found.id.to_string(), &settings.asker, &settings.proc) {
        Ok(Some((reservation, took))) => Ok((Some(reservation), took)),
        Ok(None) => Ok((None, false)),
        Err(Refused::Held(holder)) => Err(RefusalOwned::Held {
            reserved: Some(holder),
            sessions: state::sessions(&settings.proc, found.card.index, found.device, Stream::Capture),
        }),
        Err(Refused::Bus { call, error }) => Err(RefusalOwned::Backend {
            call: format!("the device reservation's {call}"),
            code: 0,
            text: error,
        }),
    }
}

/// Opens the device; after a sound server let go of the card, tries again while it closes the device.
pub(super) fn open_pcm(settings: &Settings, found: &Found, took: bool) -> Result<PCM, RefusalOwned> {
    let mut tries = 1;
    loop {
        match card::open(&settings.proc, found) {
            Err(RefusalOwned::Held { .. }) if took && tries < OPEN_TRIES_MAX => {
                tries += 1;
                thread::sleep(OPEN_RETRY);
            }
            opened => return opened,
        }
    }
}

/// The ring's slots for blocks of `period`.
pub(super) fn ring_slots(period: Nanos<u64>) -> u16 {
    let span = u64::try_from(RING_SPAN.as_nanos()).unwrap_or(u64::MAX);
    let slots = span.div_ceil(period.get().max(1));
    u16::try_from(slots).unwrap_or(RING_SLOTS_MAX).clamp(RING_SLOTS_MIN, RING_SLOTS_MAX)
}

/// The open device on the capture thread. The device closes before the reservation is given back: fields drop in
/// order.
struct Session {
    pcm: PCM,
    ctl: Option<Ctl>,
    #[expect(dead_code, reason = "held for its drop, which gives the card back")]
    reservation: Option<Reservation>,
    fds: Vec<pollfd>,
    pcm_fds: usize,
    reading: Reading,
    writer: RingWriter,
    frame: Bytes<u32>,
    period: Count<Frame, u32>,
    buffer: Count<Frame, u32>,
    stamped: bool,
    rate: Rate,
    wait: Duration,
    card: u32,
    device: u32,
    position: u64,
    gap: bool,
    levels: Option<(VolumeOwned, Option<bool>)>,
}

impl Session {
    fn open(settings: &Settings, id: &str, format: Format, period: Period) -> Result<(Self, Opened), RefusalOwned> {
        let found = card::find(&settings.proc, id)?;
        let refused_format = || probe::format_refused(settings, &found, format);
        let carried = carrying(&format).ok_or_else(refused_format)?;
        let (reservation, took) = reserve_card(settings, &found)?;
        let pcm = open_pcm(settings, &found, took)?;
        let setup = match setup(&pcm, carried, &format, period) {
            Ok(setup) => setup,
            Err(failed) => {
                // The probe naming every format opens the device itself.
                drop(pcm);
                return Err(match failed {
                    Failed::Format => refused_format(),
                    Failed::Refused(refusal) => refusal,
                });
            }
        };
        let ctl = card::events(found.card.index);
        let mut fds = vec![pollfd { fd: -1, events: 0, revents: 0 }; POLL_FDS_MAX];
        let pcm_fds = pcm.fill(&mut fds).map_err(|e| refused(&e))?;
        let ctl_fds = ctl
            .as_ref()
            .and_then(|ctl| fds.get_mut(pcm_fds..).and_then(|rest| ctl.fill(rest).ok()))
            .unwrap_or(0);
        fds.truncate(pcm_fds.saturating_add(ctl_fds));
        let period_nanos = period_span(setup.period, format.rate);
        let frame_bytes =
            Bytes::new(u32::try_from(format.frame_bytes()).expect("a checked format's frame is at most 65535 channels of 4 bytes"));
        let (writer, reader) = ring(RingSize {
            slots: Count::new(ring_slots(period_nanos)),
            slot_bytes: (frame_bytes.get() as usize).saturating_mul(setup.period.get() as usize),
            events: Count::new(RING_EVENTS),
        });
        let wait = Duration::from_nanos(period_nanos.get()).saturating_mul(STALL_PERIODS).max(STALL_WAIT_MIN);
        let opened = Opened {
            info: StreamInfoOwned {
                endpoint: id.to_owned(),
                format,
                period: period_nanos,
                buffer: setup.buffer,
                backend: setup.reading.backend().to_owned(),
                realtime: false,
                mode: Mode::Exclusive,
            },
            reader,
        };
        let levels = mixer::levels(found.card.index, found.device);
        Ok((
            Self {
                pcm,
                ctl,
                reservation,
                fds,
                pcm_fds,
                reading: setup.reading,
                writer,
                frame: frame_bytes,
                period: setup.period,
                buffer: setup.buffer,
                stamped: setup.stamped,
                rate: format.rate,
                wait,
                card: found.card.index,
                device: found.device,
                position: 0,
                gap: false,
                levels: levels.0.map(|volume| (volume, levels.1)),
            },
            opened,
        ))
    }

    /// Waits for start, then captures until a stop command or a fault; the cause.
    fn run(&mut self, commands: &Receiver<Command>, replies: &SyncSender<Result<(), RefusalOwned>>) -> StopCauseOwned {
        match commands.recv() {
            Ok(Command::Start) => {}
            Ok(Command::Stop) | Err(_) => {
                replies.try_send(Ok(())).ok();
                return StopCauseOwned::Caller;
            }
        }
        let started = clock::now();
        if let Err(error) = self.pcm.start() {
            replies.try_send(Err(refused(&error))).ok();
            return cause("snd_pcm_start", &error);
        }
        replies.try_send(Ok(())).ok();
        self.writer.event(EventOwned::Started { at: started });
        let cause = self.capture(Continuity::new(self.rate, started), commands, replies);
        self.pcm.drop().ok();
        cause
    }

    /// Reads every frame into the ring until a stop command or a fault; allocates nothing while it runs.
    fn capture(
        &mut self,
        mut continuity: Continuity,
        commands: &Receiver<Command>,
        replies: &SyncSender<Result<(), RefusalOwned>>,
    ) -> StopCauseOwned {
        let timeout = i32::try_from(self.wait.as_millis()).unwrap_or(i32::MAX);
        let waited = Nanos::new(u64::try_from(self.wait.as_nanos()).unwrap_or(u64::MAX));
        let mut last = Instant::now();
        loop {
            match commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
                    replies.try_send(Ok(())).ok();
                    return StopCauseOwned::Caller;
                }
                Ok(Command::Start) => {
                    replies
                        .try_send(Err(RefusalOwned::WrongState { what: "the stream already started".to_owned() }))
                        .ok();
                }
                Err(TryRecvError::Empty) => {}
            }
            for fd in &mut self.fds {
                fd.revents = 0;
            }
            match alsa::poll::poll(&mut self.fds, timeout) {
                Ok(_) => {}
                Err(error) if error.errno() == rustix::io::Errno::INTR.raw_os_error() => continue,
                Err(error) => return cause("poll", &error),
            }
            if self.fds.get(self.pcm_fds..).is_some_and(|ctl| ctl.iter().any(|fd| fd.revents != 0)) {
                self.controls_changed();
            }
            match self.drain(&mut continuity) {
                Ok(0) if last.elapsed() >= self.wait => {
                    self.writer.event(EventOwned::Stalled { waited });
                    last = Instant::now();
                }
                Ok(0) => {}
                Ok(_) => last = Instant::now(),
                Err(cause) => return cause,
            }
        }
    }

    /// Reads every frame waiting; the frames read or skipped.
    fn drain(&mut self, continuity: &mut Continuity) -> Result<u64, StopCauseOwned> {
        let status = self.pcm.status().map_err(|e| cause("snd_pcm_status", &e))?;
        running(self.pcm.state_raw())?;
        let stamp = if self.stamped {
            let time = status.get_htstamp();
            clock::since_boot(time.tv_sec, time.tv_nsec)
        } else {
            None
        };
        let then = u64::try_from(status.get_avail()).unwrap_or(0);
        let mut avail = match self.pcm.avail_update() {
            Ok(avail) => u64::try_from(avail).unwrap_or(0),
            Err(error) => return Err(cause("snd_pcm_avail_update", &error)),
        };
        let mut read = 0u64;
        let buffer = u64::from(self.buffer.get());
        let period = self.period.get();
        if avail > buffer {
            // The card wrote over the oldest frames: skip them, and a period more it may write over while this reads.
            let skip = (avail - buffer).saturating_add(u64::from(period)).min(avail);
            self.skip(skip)?;
            self.position = self.position.saturating_add(skip);
            self.gap = true;
            read = skip;
            avail -= skip;
        }
        while avail > 0 {
            let want = u32::try_from(avail.min(u64::from(period))).unwrap_or(period);
            let frames = self.read(want)?;
            if frames == 0 {
                break;
            }
            let read_time = clock::now();
            let host_time = stamp.map(|stamp| host_time(stamp, Count::new(then), Count::new(read), self.rate));
            let meta = BlockMeta {
                position: Index::new(self.position),
                frames: Count::new(frames),
                host_time: host_time.unwrap_or(read_time),
                read_time,
                flags: BlockFlags {
                    discontinuity: self.gap,
                    silent: false,
                    timestamp_error: host_time.is_none(),
                },
                queued: u32::try_from(avail - u64::from(frames)).ok().map(Count::new),
            };
            for event in continuity.block(&meta) {
                self.writer.event(event);
            }
            self.writer.commit(meta, self.len_of(frames));
            self.gap = false;
            self.position = self.position.saturating_add(u64::from(frames));
            read = read.saturating_add(u64::from(frames));
            avail -= u64::from(frames);
        }
        Ok(read)
    }

    /// The length in bytes of `frames` frames.
    fn len_of(&self, frames: u32) -> usize {
        (self.frame.get() as usize).saturating_mul(frames as usize)
    }

    /// Reads at most `want` frames, contiguous in the card's buffer, into the ring's next slot; the frames read.
    fn read(&mut self, want: u32) -> Result<u32, StopCauseOwned> {
        let frame_bytes = self.frame.get() as usize;
        let slot = self.writer.buffer(self.len_of(want)).expect("a slot holds a period");
        let frames = match self.reading {
            Reading::Mmap => self.pcm.io_bytes().mmap(want as usize, |mapped| {
                let frames = mapped.len().min(slot.len()) / frame_bytes;
                let bytes = frames * frame_bytes;
                match (slot.get_mut(..bytes), mapped.get(..bytes)) {
                    (Some(to), Some(from)) => {
                        to.copy_from_slice(from);
                        frames
                    }
                    _ => 0,
                }
            }),
            Reading::Read => self.pcm.io_bytes().readi(slot),
        };
        match frames {
            Ok(frames) => Ok(u32::try_from(frames).unwrap_or(0)),
            Err(error) if error.errno() == EAGAIN => Ok(0),
            Err(error) => Err(cause("snd_pcm_mmap_begin", &error)),
        }
    }

    /// Steps over `frames` frames the card wrote over, reading none of them.
    fn skip(&mut self, frames: u64) -> Result<(), StopCauseOwned> {
        let mut left = frames;
        let period = self.period.get();
        while left > 0 {
            let want = u32::try_from(left.min(u64::from(period))).unwrap_or(period);
            let skipped = match self.reading {
                Reading::Mmap => {
                    let frame_bytes = self.frame.get() as usize;
                    self.pcm.io_bytes().mmap(want as usize, |mapped| mapped.len() / frame_bytes)
                }
                // The slot is not committed: the next block takes it again.
                Reading::Read => {
                    let bytes = self.len_of(want);
                    let slot = self.writer.buffer(bytes).expect("a slot holds a period");
                    self.pcm.io_bytes().readi(slot)
                }
            };
            match skipped {
                Ok(0) => break,
                Ok(n) => left = left.saturating_sub(n as u64),
                Err(error) if error.errno() == EAGAIN => break,
                Err(error) => return Err(cause("snd_pcm_mmap_commit", &error)),
            }
        }
        Ok(())
    }

    /// Tells the gain and mute when a control of the card changed them.
    fn controls_changed(&mut self) {
        let Some(ctl) = &self.ctl else { return };
        let mut changed = false;
        for _ in 0..CTL_EVENTS_MAX {
            match ctl.read() {
                Ok(Some(_)) => changed = true,
                Ok(None) | Err(_) => break,
            }
        }
        if !changed {
            return;
        }
        let (volume, mute) = mixer::levels(self.card, self.device);
        let Some(volume) = volume else { return };
        let now = Some((volume, mute));
        if now == self.levels {
            return;
        }
        if let Some((volume, mute)) = &now {
            self.writer.event(EventOwned::StateChanged { volume: volume.clone(), mute: mute.unwrap_or(false) });
        }
        self.levels = now;
    }
}

/// The `CLOCK_MONOTONIC` time of the frame `read` frames past the first one waiting, when `waiting` frames waited at
/// `stamp`: the frame at the card's pointer was captured at `stamp`.
fn host_time(stamp: Nanos<u64>, waiting: Count<Frame, u64>, read: Count<Frame, u64>, rate: Rate) -> Nanos<u64> {
    let behind = i128::from(waiting.get()) - i128::from(read.get());
    let second = i128::try_from(SECOND.as_nanos()).expect("a second's nanoseconds fit an i128");
    let time = i128::from(stamp.get()) - behind * second / i128::from(rate.get().max(1));
    Nanos::new(u64::try_from(time.max(0)).unwrap_or(u64::MAX))
}

/// Whether a stream in ALSA state `state` still runs; the cause when it does not.
fn running(state: i32) -> Result<(), StopCauseOwned> {
    match state {
        s if s == State::Running as i32 => Ok(()),
        s if s == State::Disconnected as i32 => Err(StopCauseOwned::DeviceGone),
        s if s == State::Suspended as i32 => Err(StopCauseOwned::Invalidated { code: ESTRPIPE }),
        // The stop threshold is the boundary, so only a driver that stops on its own gets here.
        s if s == State::XRun as i32 => Err(StopCauseOwned::Invalidated { code: EPIPE }),
        s => Err(StopCauseOwned::Failed {
            call: format!("snd_pcm_state: the stream left running for state {s}"),
            code: 0,
        }),
    }
}

/// The cause an ALSA call's failure stops a stream with.
fn cause(call: &str, error: &alsa::Error) -> StopCauseOwned {
    match error.errno() {
        code @ (ESTRPIPE | EPIPE) => StopCauseOwned::Invalidated { code },
        _ if card::gone(error) => StopCauseOwned::DeviceGone,
        code => StopCauseOwned::Failed { call: call.to_owned(), code },
    }
}

#[cfg(test)]
mod tests {
    use eventfull_audio_in::Rate;
    use exact_units::{Count, Nanos};

    use super::{host_time, period_frames, ring_slots};

    fn hz(rate: u32) -> Rate {
        Rate::new(rate)
    }

    fn at(stamp: u64, waiting: u64, read: u64) -> u64 {
        host_time(Nanos::new(stamp), Count::new(waiting), Count::new(read), hz(48_000)).get()
    }

    #[test]
    fn rounds_periods_to_frames() {
        assert_eq!(period_frames(Nanos::new(10_000_000), hz(48_000)).get(), 480);
        assert_eq!(period_frames(Nanos::new(10_000_000), hz(44_100)).get(), 441);
        assert_eq!(period_frames(Nanos::new(1), hz(8_000)).get(), 1);
    }

    #[test]
    fn times_each_frame_from_the_pointer() {
        // 480 frames waited at 10 s: the first was captured 10 ms before, the 480th at the stamp.
        assert_eq!(at(10_000_000_000, 480, 0), 9_990_000_000);
        assert_eq!(at(10_000_000_000, 480, 480), 10_000_000_000);
        // Frames that came after the stamp lie after it.
        assert_eq!(at(10_000_000_000, 480, 960), 10_010_000_000);
        assert_eq!(at(1_000, 48_000, 0), 0);
    }

    #[test]
    fn sizes_the_ring() {
        assert_eq!(ring_slots(Nanos::new(10_000_000)), 200);
        assert_eq!(ring_slots(Nanos::new(1_000_000_000)), 8);
        assert_eq!(ring_slots(Nanos::new(100_000)), 4096);
    }
}
