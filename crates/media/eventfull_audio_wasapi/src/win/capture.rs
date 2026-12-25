//! [WasapiStream]: event-driven capture, exclusive or shared, on a thread of its own.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eventfull_audio_in::ring::{BlockMeta, Next, RingReader, RingSize, RingWriter, ring};
use eventfull_audio_in::{
    BlockFlags, CaptureStream, Captured, Continuity, EventOwned, Format, Mode, Period, Rate, RefusalOwned, StopCauseOwned, StreamInfoOwned,
};
use exact_units::{Count, Index, Nanos};
use wasapi::{AudioCaptureClient, AudioClient, Device, Direction, Handle, StreamMode, WasapiError};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback};
use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};
use windows_core::w;

use super::clock::HostClock;
use super::com::{com, hresult, refused};
use super::probe::{accepts, format as format_of, format_refused, periods, wave};
use super::{device, volume};
use crate::{BACKEND, BACKEND_SHARED, codes};

/// Nanoseconds in one of WASAPI's reference time units.
const NANOS_PER_HNS: u64 = 100;

/// `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED`: the period must be rounded to the device's alignment.
const BUFFER_SIZE_NOT_ALIGNED: i32 = 0x8889_0019_u32.cast_signed();

/// Time the ring holds: how long the reader may fall behind before blocks drop.
const RING_SPAN: Duration = Duration::from_secs(2);

/// Fewest blocks the ring holds.
const RING_SLOTS_MIN: u16 = 8;

/// Most blocks the ring holds.
const RING_SLOTS_MAX: u16 = 4096;

/// Engine periods the buffer of a shared stream holds: the engine writes one while the thread reads another.
const SHARED_BUFFER_PERIODS: i64 = 4;

/// Events the ring holds besides its blocks.
const RING_EVENTS: u16 = 64;

/// Longest wait for the capture thread to open the device or answer a command.
const COMMAND_WAIT_MAX: Duration = Duration::from_secs(5);

/// Periods without a buffer before the thread reports a stall.
const STALL_PERIODS: u32 = 4;

/// Shortest wait before a stall is reported.
const STALL_WAIT_MIN: Duration = Duration::from_millis(100);

/// Packets read after one event before the thread waits again.
const PACKETS_PER_EVENT_MAX: u32 = 4;

enum Command {
    Start,
    Stop,
}

/// What the capture thread hands back once the device is open.
struct Opened {
    info: StreamInfoOwned,
    reader: RingReader,
}

/// What a stream is opened as.
#[derive(Clone, Copy)]
enum Asked {
    /// The device alone, at exactly this format.
    Exclusive(Format, Period),
    /// Beside other programs, at the audio engine's format and period.
    Shared,
}

/// A capture stream on a thread of its own, under MMCSS "Pro Audio" when Windows grants it.
///
/// Blocks of an exclusive stream come in the device's own format, those of a shared one in the audio engine's, with its positions, times and flags; gaps, host overruns, stalls and
/// volume or mute changes arrive as events in order, and [EventOwned::Stopped] ends the stream.
pub struct WasapiStream {
    info: StreamInfoOwned,
    commands: SyncSender<Command>,
    replies: Receiver<Result<(), RefusalOwned>>,
    reader: RingReader,
    thread: Option<JoinHandle<StopCauseOwned>>,
    ended: bool,
}

impl WasapiStream {
    /// Opens `id` at exactly `format`, stopped.
    pub(crate) fn open(id: &str, format: Format, period: Period) -> Result<Self, RefusalOwned> {
        format.check().map_err(|why| RefusalOwned::InvalidFormat { why: why.to_string() })?;
        Self::over(id, Asked::Exclusive(format, period))
    }

    /// Opens `id` beside other programs, stopped.
    pub(crate) fn open_shared(id: &str) -> Result<Self, RefusalOwned> {
        Self::over(id, Asked::Shared)
    }

    fn over(id: &str, asked: Asked) -> Result<Self, RefusalOwned> {
        let (ready_tx, ready_rx) = sync_channel(1);
        let (command_tx, command_rx) = sync_channel(2);
        let (reply_tx, reply_rx) = sync_channel(2);
        let owned = id.to_owned();
        let thread = thread::Builder::new()
            .name("wasapi capture".to_owned())
            .spawn(move || run(&owned, asked, &ready_tx, &command_rx, &reply_tx))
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

impl CaptureStream for WasapiStream {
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

impl Drop for WasapiStream {
    fn drop(&mut self) {
        // The thread sees the command within one stall wait; a full channel already holds a stop or a start it answers.
        self.commands.try_send(Command::Stop).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// The capture thread: opens the device, waits for start, captures until stop or a fault, then names the cause.
fn run(
    id: &str,
    asked: Asked,
    ready: &SyncSender<Result<Opened, RefusalOwned>>,
    commands: &Receiver<Command>,
    replies: &SyncSender<Result<(), RefusalOwned>>,
) -> StopCauseOwned {
    let (mut session, opened) = match Session::open(id, asked) {
        Ok(open) => open,
        Err(refusal) => {
            ready.send(Err(refusal)).ok();
            return StopCauseOwned::Caller;
        }
    };
    if ready.send(Ok(opened)).is_err() {
        return StopCauseOwned::Caller;
    }
    let cause = session.run(commands, replies);
    session.writer.event(EventOwned::Stopped { cause: cause.clone() });
    cause
}

/// The open device on the capture thread.
struct Session {
    client: AudioClient,
    capture: AudioCaptureClient,
    event: Handle,
    writer: RingWriter,
    slot_bytes: usize,
    frame_bytes: usize,
    wait: Duration,
    clock: HostClock,
    rate: Rate,
    mmcss: Option<HANDLE>,
    watch: Option<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
    /// Whether the next packet is a shared stream's first: the engine flags it as a discontinuity, though nothing was
    /// lost before it.
    beginning: bool,
}

/// A client set up for a stream, its event not yet set.
struct Configured {
    client: AudioClient,
    format: Format,
    period: Nanos<u64>,
    mode: Mode,
}

/// Sets `device` up for this program alone at exactly `format`.
fn exclusive(id: &str, device: &Device, format: Format, period: Period) -> Result<Configured, RefusalOwned> {
    let mut client = device.get_iaudioclient().map_err(|error| refused("Activate", &error))?;
    if !accepts(&client, &format) {
        return Err(format_refused(id, format));
    }
    let periods = periods(&client)?;
    let asked = match period {
        Period::Default => periods.default,
        Period::Minimum => periods.min,
        Period::Asked { period } if period < periods.min => {
            return Err(RefusalOwned::PeriodRefused { asked: period, min: periods.min });
        }
        Period::Asked { period } => period,
        Period::Unknown(_) => return Err(RefusalOwned::Unsupported { what: "a period of a newer wire revision".to_owned() }),
    };
    let wave = wave(&format);
    let hns = i64::try_from(asked.get() / NANOS_PER_HNS).map_err(|_too_long| RefusalOwned::PeriodRefused { asked, min: periods.min })?;
    let aligned = client
        .calculate_aligned_period_near(hns, None, &wave)
        .map_err(|error| refused("GetDevicePeriod", &error))?;
    let hns = match client.initialize_client(&wave, Direction::Capture, StreamMode::EventsExclusive { period_hns: aligned }, None) {
        Ok(()) => aligned,
        Err(error) if hresult(&error) == Some(BUFFER_SIZE_NOT_ALIGNED) => {
            let frames = client.get_buffer_size().map_err(|error| refused("GetBufferSize", &error))?;
            let hns = aligned_hns(frames, format.rate.get());
            client = device.get_iaudioclient().map_err(|error| refused("Activate", &error))?;
            client
                .initialize_client(&wave, Direction::Capture, StreamMode::EventsExclusive { period_hns: hns }, None)
                .map_err(|error| refused("Initialize", &error))?;
            hns
        }
        Err(error) if hresult(&error) == Some(codes::INVALID_DEVICE_PERIOD) => {
            return Err(RefusalOwned::PeriodRefused { asked, min: periods.min });
        }
        Err(error) => return Err(refused("Initialize", &error)),
    };
    let period = Nanos::new(u64::try_from(hns).unwrap_or(0).saturating_mul(NANOS_PER_HNS));
    Ok(Configured { client, format, period, mode: Mode::Exclusive })
}

/// Sets `device` up beside other programs at the audio engine's mix format and period.
fn shared(device: &Device) -> Result<Configured, RefusalOwned> {
    let mut client = device.get_iaudioclient().map_err(|error| refused("Activate", &error))?;
    let mix = client.get_mixformat().map_err(|error| refused("GetMixFormat", &error))?;
    let format = format_of(&mix).ok_or_else(|| RefusalOwned::Unsupported {
        what: "shared use: the audio engine mixes in a format not carried".to_owned(),
    })?;
    let period = periods(&client)?.default;
    let hns = i64::try_from(period.get() / NANOS_PER_HNS).unwrap_or(0).saturating_mul(SHARED_BUFFER_PERIODS);
    let mode = StreamMode::EventsShared { autoconvert: false, buffer_duration_hns: hns };
    client
        .initialize_client(&mix, Direction::Capture, mode, None)
        .map_err(|error| refused("Initialize", &error))?;
    Ok(Configured { client, format, period, mode: Mode::Shared })
}

impl Session {
    fn open(id: &str, asked: Asked) -> Result<(Self, Opened), RefusalOwned> {
        com()?;
        let device = device::find(id)?;
        let Configured { client, format, period, mode } = match asked {
            Asked::Exclusive(format, period) => exclusive(id, &device, format, period)?,
            Asked::Shared => shared(&device)?,
        };
        let event = client.set_get_eventhandle().map_err(|error| refused("SetEventHandle", &error))?;
        let buffer = client.get_buffer_size().map_err(|error| refused("GetBufferSize", &error))?;
        let capture = client.get_audiocaptureclient().map_err(|error| refused("GetService", &error))?;
        let frame_bytes = format.frame_bytes();
        let slot_bytes = frame_bytes.saturating_mul(buffer as usize);
        let (writer, reader) = ring(RingSize {
            slots: Count::new(ring_slots(period)),
            slot_bytes,
            events: Count::new(RING_EVENTS),
        });
        let watch = watch(&device, &writer);
        let mmcss = mmcss();
        let wait = Duration::from_nanos(period.get()).saturating_mul(STALL_PERIODS).max(STALL_WAIT_MIN);
        let info = StreamInfoOwned {
            endpoint: id.to_owned(),
            format,
            period,
            buffer: Count::new(buffer),
            backend: if mode == Mode::Shared { BACKEND_SHARED } else { BACKEND }.to_owned(),
            realtime: mmcss.is_some(),
            mode,
        };
        let opened = Opened { info, reader };
        Ok((
            Self {
                client,
                capture,
                event,
                writer,
                slot_bytes,
                frame_bytes,
                wait,
                clock: HostClock::new(),
                rate: format.rate,
                mmcss,
                watch,
                beginning: mode == Mode::Shared,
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
        let started = self.clock.now();
        if let Err(error) = self.client.start_stream() {
            replies.try_send(Err(refused("Start", &error))).ok();
            return Self::cause("Start", &error);
        }
        replies.try_send(Ok(())).ok();
        self.writer.event(EventOwned::Started { at: started });
        let cause = self.capture(Continuity::new(self.rate, started), commands, replies);
        self.client.stop_stream().ok();
        cause
    }

    /// Reads every buffer into the ring until a stop command or a fault; allocates nothing while it runs.
    fn capture(
        &mut self,
        mut continuity: Continuity,
        commands: &Receiver<Command>,
        replies: &SyncSender<Result<(), RefusalOwned>>,
    ) -> StopCauseOwned {
        let wait_ms = u32::try_from(self.wait.as_millis()).unwrap_or(u32::MAX);
        let waited = Nanos::new(u64::try_from(self.wait.as_nanos()).unwrap_or(u64::MAX));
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
            if self.event.wait_for_event(wait_ms).is_err() {
                self.writer.event(EventOwned::Stalled { waited });
                if let Err(error) = self.client.get_current_padding() {
                    return Self::cause("GetCurrentPadding", &error);
                }
                continue;
            }
            for _ in 0..PACKETS_PER_EVENT_MAX {
                match self.packet(&mut continuity) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => return Self::cause("GetBuffer", &error),
                }
            }
        }
    }

    /// Reads one packet into the ring; false when none was waiting.
    fn packet(&mut self, continuity: &mut Continuity) -> Result<bool, WasapiError> {
        let buffer = self.writer.buffer(self.slot_bytes).expect("a slot holds the device's whole buffer");
        let (frames, info) = self.capture.read_from_device(buffer)?;
        if frames == 0 {
            return Ok(false);
        }
        let beginning = std::mem::take(&mut self.beginning);
        // What is left in the device's buffer once this packet is out: how far behind the thread runs.
        let queued = self.client.get_current_padding().ok().map(Count::new);
        let meta = BlockMeta {
            position: Index::new(info.index),
            frames: Count::new(frames),
            host_time: Nanos::new(info.timestamp.saturating_mul(NANOS_PER_HNS)),
            read_time: self.clock.now(),
            flags: BlockFlags {
                discontinuity: info.flags.data_discontinuity && !beginning,
                silent: info.flags.silent,
                timestamp_error: info.flags.timestamp_error,
            },
            queued,
        };
        for event in continuity.block(&meta) {
            self.writer.event(event);
        }
        self.writer.commit(meta, (frames as usize).saturating_mul(self.frame_bytes));
        Ok(true)
    }

    fn cause(call: &str, error: &WasapiError) -> StopCauseOwned {
        match hresult(error) {
            Some(codes::DEVICE_INVALIDATED) => StopCauseOwned::DeviceGone,
            Some(code @ codes::RESOURCES_INVALIDATED) => StopCauseOwned::Invalidated { code },
            code => StopCauseOwned::Failed { call: call.to_owned(), code: code.unwrap_or(0) },
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some((volume, callback)) = self.watch.take() {
            // SAFETY: a COM call on a live interface, with the callback registered on it.
            unsafe { volume.UnregisterControlChangeNotify(&callback) }.ok();
        }
        if let Some(handle) = self.mmcss.take() {
            // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread and is reverted once.
            unsafe { AvRevertMmThreadCharacteristics(handle) }.ok();
        }
    }
}

/// The period in reference time units of an aligned buffer of `frames` at `rate`, rounded to nearest.
fn aligned_hns(frames: u32, rate: u32) -> i64 {
    let hns = (10_000_000 * u64::from(frames) + u64::from(rate) / 2) / u64::from(rate.max(1));
    i64::try_from(hns).unwrap_or(i64::MAX)
}

fn ring_slots(period: Nanos<u64>) -> u16 {
    let span = u64::try_from(RING_SPAN.as_nanos()).unwrap_or(u64::MAX);
    let slots = span.div_ceil(period.get().max(1));
    u16::try_from(slots).unwrap_or(RING_SLOTS_MAX).clamp(RING_SLOTS_MIN, RING_SLOTS_MAX)
}

/// Registers a [volume::Watch] on the endpoint, when its volume interface is there.
fn watch(device: &Device, writer: &RingWriter) -> Option<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)> {
    let registered = volume::endpoint_volume(device.as_immdevice()).ok()?;
    let reads = volume::endpoint_volume(device.as_immdevice()).ok()?;
    let callback = volume::Watch::callback(reads, writer.events());
    // SAFETY: a COM call on a live interface; the callback stays alive in the session until it is unregistered.
    unsafe { registered.RegisterControlChangeNotify(&callback) }.ok()?;
    Some((registered, callback))
}

/// Joins this thread to MMCSS's "Pro Audio" task; `None` when Windows refuses.
fn mmcss() -> Option<HANDLE> {
    let mut index = 0u32;
    // SAFETY: a NUL-terminated task name and a valid out pointer.
    unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut index) }.ok()
}
