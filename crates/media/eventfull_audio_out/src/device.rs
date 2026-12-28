//! [CpalOut]: a cpal output stream on a thread of its own, taking the player's sound from its [SoundFeed].

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig, SupportedBufferSize,
};
use eventfull_player::{AudioFault, AudioOut, Heard, OpenAudio, SoundFeed};
use eventfull_sound::SoundShape;
use eventfull_time::FloatSecs;

use crate::position::{Position, STALL_MAX};

/// How long opening or starting a device may take before it counts as failed.
pub const START_WAIT_MAX: Duration = Duration::from_secs(5);

/// Commands waiting for the device's thread.
const COMMANDS_MAX: usize = 4;

/// The output period asked by default, in frames: 5.3 ms at 48 kHz, short enough that sound follows play at once.
pub const PERIOD_FRAMES_DEFAULT: u32 = 256;

/// How a [CpalOut] asks its device to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputSettings {
    /// Frames each callback takes, asked of the device and clamped to the range it supports. A sound server's own
    /// period (a PipeWire quantum of 1024 frames, 21 ms at 48 kHz) is audible after play; a short one is not.
    pub period_frames: u32,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self { period_frames: PERIOD_FRAMES_DEFAULT }
    }
}

/// The periods a device takes, in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeriodRange {
    /// The shortest.
    pub min: u32,
    /// The longest.
    pub max: u32,
}

/// The output period, in frames: what was asked, what the device's range let the stream ask, and what it runs at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputPeriod {
    /// The period [OutputSettings] asked.
    pub asked: u32,
    /// The periods the device takes; none where it names no range.
    pub range: Option<PeriodRange>,
    /// The period the stream asked, clamped to the device's range; none where the device names no range or refused
    /// it: its own default.
    pub set: Option<u32>,
    /// The period the stream says it runs at, once started.
    pub stream: Option<u32>,
    /// The frames the latest callback took, once one ran.
    pub callback: Option<u32>,
}

/// Which output device to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceChoice {
    /// The system's default output.
    Default,
    /// The output device whose cpal id (its `Display` form, such as `alsa:default`) is this.
    Id(String),
}

/// Why a device could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// The system has no such output device.
    NoDevice,
    /// The device refused: its configuration could not be read or a stream not built.
    Device(cpal::Error),
    /// The device takes samples in a format this crate does not convert to.
    Format(SampleFormat),
    /// The device reports 0 channels or a rate of 0.
    Shape,
    /// The device's thread could not start.
    Spawn(std::io::Error),
    /// The device did not answer within [START_WAIT_MAX].
    Timeout,
    /// The device's thread ended without an answer: it panicked.
    Ended,
}

impl core::fmt::Display for OpenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoDevice => f.write_str("no such sound output device"),
            Self::Device(_) => f.write_str("the sound device refused"),
            Self::Format(format) => write!(f, "the sound device takes {format} samples, which are not converted to"),
            Self::Shape => f.write_str("the sound device reports no channels or a rate of 0"),
            Self::Spawn(_) => f.write_str("the sound device's thread could not start"),
            Self::Timeout => write!(f, "the sound device did not answer in {} s", START_WAIT_MAX.as_secs()),
            Self::Ended => f.write_str("the sound device's thread ended"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Device(e) => Some(e),
            Self::Spawn(e) => Some(e),
            Self::NoDevice | Self::Format(_) | Self::Shape | Self::Timeout | Self::Ended => None,
        }
    }
}

/// What the player says of a device that could not be opened, with its cause.
impl From<OpenError> for AudioFault {
    fn from(e: OpenError) -> Self {
        let message = match std::error::Error::source(&e) {
            Some(cause) => format!("{e}: {cause}"),
            None => e.to_string(),
        };
        Self { message }
    }
}

/// Opens the device `choice` names each time it is called, for [Player::reopen_with](eventfull_player::Player::reopen_with).
///
/// [DeviceChoice::Default] is the system's default output of that moment, whichever it is; one named by its id is waited for.
/// A device that does not answer is waited for without a limit, so a sound system that hangs holds one thread, not one a try.
pub fn opener(choice: DeviceChoice, settings: OutputSettings) -> OpenAudio {
    Arc::new(move || Ok(Arc::new(CpalOut::open_within(choice.clone(), settings, None)?) as Arc<dyn AudioOut>))
}

/// The names of the system's output devices with their ids for [DeviceChoice::Id].
///
/// # Errors
///
/// The sound system could not list its devices.
pub fn output_devices() -> Result<Vec<(String, String)>, OpenError> {
    let host = cpal::default_host();
    let devices = host.output_devices().map_err(OpenError::Device)?;
    let mut out = Vec::new();
    for d in devices {
        let id = d.id().map_err(OpenError::Device)?;
        out.push((d.to_string(), id.to_string()));
    }
    Ok(out)
}

/// What the device's thread and its callbacks share with the player.
#[derive(Debug)]
struct Shared {
    opened: Instant,
    position: Mutex<Position>,
    fault: Mutex<Option<AudioFault>>,
    /// The period asked, set and run at by the stream; the callbacks' own is in `position`.
    period: Mutex<OutputPeriod>,
}

impl Shared {
    /// The time since the device opened.
    fn now(&self) -> FloatSecs {
        FloatSecs::of(self.opened.elapsed().as_secs_f64())
    }

    fn position(&self) -> MutexGuard<'_, Position> {
        self.position.lock().expect("the play position's lock is not poisoned")
    }

    fn fault(&self) -> MutexGuard<'_, Option<AudioFault>> {
        self.fault.lock().expect("the device fault's lock is not poisoned")
    }

    fn period(&self) -> MutexGuard<'_, OutputPeriod> {
        self.period.lock().expect("the output period's lock is not poisoned")
    }

    /// Keeps the first fault: later ones follow from it.
    fn fail(&self, message: String) {
        self.fault().get_or_insert(AudioFault { message });
    }
}

enum Command {
    Start(SoundFeed, SyncSender<Result<(), AudioFault>>),
    Stop,
    Quit,
}

/// A sound output device through cpal: ALSA on Linux (PipeWire through its ALSA plugin), WASAPI on Windows,
/// CoreAudio on a Mac.
///
/// Its shape is the device's own rate and channels, so the player resamples once, to them. The play position is
/// the sound its callbacks wrote and booked, as far as the device's timestamps say it is heard, smoothed. A device that
/// disappears, changes or stops asking for samples for [STALL_MAX] reports an [AudioFault]; the stream
/// ends when the player stops it. Dropping it stops the stream and joins its thread.
pub struct CpalOut {
    shape: SoundShape,
    shared: Arc<Shared>,
    commands: SyncSender<Command>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl core::fmt::Debug for CpalOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CpalOut").field("shape", &self.shape).finish_non_exhaustive()
    }
}

impl CpalOut {
    /// Opens the device `choice` names in its own rate and channels, played as `settings` ask.
    ///
    /// # Errors
    ///
    /// No such device, a device that refuses or does not answer, or a sample format this crate does not convert to.
    pub fn open(choice: DeviceChoice, settings: OutputSettings) -> Result<Self, OpenError> {
        Self::open_within(choice, settings, Some(START_WAIT_MAX))
    }

    /// [Self::open], waiting for the device up to `wait_max`, or for as long as it takes.
    fn open_within(choice: DeviceChoice, settings: OutputSettings, wait_max: Option<Duration>) -> Result<Self, OpenError> {
        let (reply, opened) = mpsc::sync_channel(1);
        let (commands, receive) = mpsc::sync_channel(COMMANDS_MAX);
        let thread = std::thread::Builder::new()
            .name("eventfull-audio-out".to_owned())
            .spawn(move || device_thread(&choice, settings, &reply, &receive))
            .map_err(OpenError::Spawn)?;
        let answer = match wait_max {
            Some(wait_max) => opened.recv_timeout(wait_max),
            None => opened.recv().map_err(RecvTimeoutError::from),
        };
        let (shape, shared) = match answer {
            Ok(Ok(opened)) => opened,
            Ok(Err(e)) => {
                join(thread);
                return Err(e);
            }
            Err(RecvTimeoutError::Timeout) => return Err(OpenError::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                join(thread);
                return Err(OpenError::Ended);
            }
        };
        Ok(Self { shape, shared, commands, thread: Mutex::new(Some(thread)) })
    }

    /// Opens the system's default output device, played as `settings` ask.
    ///
    /// # Errors
    ///
    /// As [CpalOut::open].
    pub fn open_default(settings: OutputSettings) -> Result<Self, OpenError> {
        Self::open(DeviceChoice::Default, settings)
    }

    /// The output period: asked, set within the device's range, and run at by the stream and its callbacks.
    pub fn period(&self) -> OutputPeriod {
        let callback = self.shared.position().frames_last().and_then(|f| u32::try_from(f).ok());
        OutputPeriod { callback, ..*self.shared.period() }
    }
}

/// Joins the device's thread; a panic in it was already reported by the panic hook.
fn join(thread: JoinHandle<()>) {
    thread.join().ok();
}

impl AudioOut for CpalOut {
    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self, feed: SoundFeed) -> Result<(), AudioFault> {
        if let Some(f) = self.fault() {
            return Err(f);
        }
        let (reply, started) = mpsc::sync_channel(1);
        let gone = || AudioFault { message: "the sound device's thread ended".to_owned() };
        self.commands.try_send(Command::Start(feed, reply)).map_err(|e| AudioFault {
            message: format!("the sound device's thread takes no commands: {e}"),
        })?;
        match started.recv_timeout(START_WAIT_MAX) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                let f = AudioFault {
                    message: format!("the sound device did not start in {} s", START_WAIT_MAX.as_secs()),
                };
                self.shared.fail(f.message.clone());
                Err(f)
            }
            Err(RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }

    fn stop(&self) {
        // a full queue already holds a command the thread has yet to take; it drops the stream on Quit at the latest
        if self.commands.try_send(Command::Stop).is_err() {
            self.shared.position().stopped();
        }
    }

    fn heard(&self) -> Heard {
        let now = self.shared.now();
        self.shared.position().heard(now)
    }

    fn latency(&self) -> Duration {
        let now = self.shared.now();
        Duration::from_secs_f64(self.shared.position().latency(now).get())
    }

    fn fault(&self) -> Option<AudioFault> {
        let now = self.shared.now();
        if self.shared.position().stalled(now) {
            self.shared.fail(format!("the sound device took no samples for {} s", STALL_MAX.as_secs()));
        }
        self.shared.fault().clone()
    }
}

impl Drop for CpalOut {
    fn drop(&mut self) {
        // an error: the thread already ended
        self.commands.send(Command::Quit).ok();
        let thread = self.thread.get_mut().expect("the thread's lock is not poisoned").take();
        if let Some(t) = thread {
            join(t);
        }
    }
}

/// The device's thread: opens the device, answers with its shape, then builds and drops streams on command. cpal's
/// streams stay on the thread that built them, which some platforms require.
fn device_thread(
    choice: &DeviceChoice,
    settings: OutputSettings,
    reply: &SyncSender<Result<(SoundShape, Arc<Shared>), OpenError>>,
    commands: &Receiver<Command>,
) {
    let mut opened = match open_device(choice, settings) {
        Ok(o) => o,
        Err(e) => {
            // an error: the opener gave up waiting
            reply.send(Err(e)).ok();
            return;
        }
    };
    let shared = Arc::new(Shared {
        opened: Instant::now(),
        position: Mutex::new(Position::new(opened.shape.rate.get())),
        fault: Mutex::new(None),
        period: Mutex::new(OutputPeriod {
            asked: settings.period_frames,
            range: opened.range,
            set: opened.set,
            stream: None,
            callback: None,
        }),
    });
    if reply.send(Ok((opened.shape, Arc::clone(&shared)))).is_err() {
        return;
    }
    let mut stream: Option<Stream> = None;
    while let Ok(command) = commands.recv() {
        match command {
            Command::Start(feed, started) => {
                stream = None;
                let r = build_in_range(&mut opened, feed, &shared).and_then(|s| {
                    s.play().map_err(|e| fault_of(&e))?;
                    shared.position().started(shared.now());
                    Ok(s)
                });
                let answer = match r {
                    Ok(s) => {
                        stream = Some(s);
                        Ok(())
                    }
                    Err(f) => {
                        shared.fail(f.message.clone());
                        Err(f)
                    }
                };
                // an error: the player gave up waiting; the fault is kept for its next look
                started.send(answer).ok();
            }
            Command::Stop => {
                stream = None;
                shared.position().stopped();
            }
            Command::Quit => break,
        }
    }
    drop(stream);
}

/// The device and the stream configuration it is played in.
struct Opened {
    device: Device,
    config: StreamConfig,
    format: SampleFormat,
    shape: SoundShape,
    /// The periods the device takes; none where it names no range.
    range: Option<PeriodRange>,
    /// The period the configuration asks; none for the device's default.
    set: Option<u32>,
}

fn open_device(choice: &DeviceChoice, settings: OutputSettings) -> Result<Opened, OpenError> {
    let host = cpal::default_host();
    let device = match choice {
        DeviceChoice::Default => host.default_output_device(),
        DeviceChoice::Id(id) => {
            let mut found = None;
            for d in host.output_devices().map_err(OpenError::Device)? {
                if d.id().is_ok_and(|i| i.to_string() == *id) {
                    found = Some(d);
                    break;
                }
            }
            found
        }
    }
    .ok_or(OpenError::NoDevice)?;
    let default = device.default_output_config().map_err(OpenError::Device)?;
    let (channels, rate) = (default.channels(), default.sample_rate());
    // the device's own rate and channels; f32 where the device takes it at them, else its default format
    let f32_too = device.supported_output_configs().is_ok_and(|mut c| {
        c.any(|r| {
            r.sample_format() == SampleFormat::F32
                && r.channels() == channels
                && (r.min_sample_rate()..=r.max_sample_rate()).contains(&rate)
        })
    });
    let format = if f32_too { SampleFormat::F32 } else { default.sample_format() };
    if !CONVERTED.contains(&format) {
        return Err(OpenError::Format(format));
    }
    let shape = SoundShape {
        rate: NonZeroU32::new(rate).ok_or(OpenError::Shape)?,
        channels: NonZeroU16::new(channels).ok_or(OpenError::Shape)?,
    };
    let range = range_of(*default.buffer_size());
    let set = range.map(|r| settings.period_frames.clamp(r.min, r.max));
    let mut config = default.config();
    config.buffer_size = set.map_or(BufferSize::Default, BufferSize::Fixed);
    Ok(Opened { device, config, format, shape, range, set })
}

/// The periods a device names; none where it names none, or a range that holds none.
fn range_of(supported: SupportedBufferSize) -> Option<PeriodRange> {
    match supported {
        SupportedBufferSize::Range { min, max } if min <= max => Some(PeriodRange { min, max }),
        SupportedBufferSize::Range { .. } | SupportedBufferSize::Unknown => None,
    }
}

/// Builds the stream at the period set, or at the device's default where the device refuses that period; notes the
/// period the stream runs at.
fn build_in_range(opened: &mut Opened, feed: SoundFeed, shared: &Arc<Shared>) -> Result<Stream, AudioFault> {
    let stream = match build(opened, feed.clone(), shared) {
        Err(_) if opened.set.is_some() => {
            opened.set = None;
            opened.config.buffer_size = BufferSize::Default;
            shared.period().set = None;
            build(opened, feed, shared)?
        }
        r => r?,
    };
    shared.period().stream = stream.buffer_size().ok();
    Ok(stream)
}

/// Sample formats the stream converts the feed's f32 to.
const CONVERTED: [SampleFormat; 8] = [
    SampleFormat::F32,
    SampleFormat::F64,
    SampleFormat::I16,
    SampleFormat::I32,
    SampleFormat::I8,
    SampleFormat::U8,
    SampleFormat::U16,
    SampleFormat::U32,
];

fn build(opened: &Opened, feed: SoundFeed, shared: &Arc<Shared>) -> Result<Stream, AudioFault> {
    match opened.format {
        SampleFormat::F64 => build_as::<f64>(opened, feed, shared),
        SampleFormat::I16 => build_as::<i16>(opened, feed, shared),
        SampleFormat::I32 => build_as::<i32>(opened, feed, shared),
        SampleFormat::I8 => build_as::<i8>(opened, feed, shared),
        SampleFormat::U8 => build_as::<u8>(opened, feed, shared),
        SampleFormat::U16 => build_as::<u16>(opened, feed, shared),
        SampleFormat::U32 => build_as::<u32>(opened, feed, shared),
        _ => build_as::<f32>(opened, feed, shared),
    }
}

fn build_as<T>(opened: &Opened, feed: SoundFeed, shared: &Arc<Shared>) -> Result<Stream, AudioFault>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(opened.shape.channels.get());
    let on_data = {
        let shared = Arc::clone(shared);
        let mut values: Vec<f32> = Vec::new();
        move |data: &mut [T], info: &OutputCallbackInfo| {
            values.resize(data.len(), 0.0);
            let taken = feed.fill(&mut values);
            for (d, v) in data.iter_mut().zip(&values) {
                *d = T::from_sample(*v);
            }
            let t = info.timestamp();
            let delay = FloatSecs::of(t.playback.checked_duration_since(t.callback).unwrap_or_default().as_secs_f64());
            let now = shared.now();
            shared.position().wrote(now, delay, (data.len() / channels) as u64, taken);
        }
    };
    let on_error = {
        let shared = Arc::clone(shared);
        move |e: cpal::Error| {
            if ends_stream(e.kind()) {
                shared.fail(fault_of(&e).message);
            }
        }
    };
    opened
        .device
        .build_output_stream::<T, _, _>(opened.config, on_data, on_error, Some(START_WAIT_MAX))
        .map_err(|e| fault_of(&e))
}

/// Whether a stream error ends play: a lost or changed device does; an underrun or a refused real-time priority
/// does not.
fn ends_stream(kind: ErrorKind) -> bool {
    !matches!(kind, ErrorKind::Xrun | ErrorKind::RealtimeDenied)
}

fn fault_of(e: &cpal::Error) -> AudioFault {
    AudioFault { message: e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_or_changed_device_ends_play_and_an_underrun_does_not() {
        assert!(ends_stream(ErrorKind::DeviceNotAvailable));
        assert!(ends_stream(ErrorKind::DeviceChanged), "a new route may have another rate");
        assert!(ends_stream(ErrorKind::StreamInvalidated));
        assert!(ends_stream(ErrorKind::BackendError));
        assert!(!ends_stream(ErrorKind::Xrun));
        assert!(!ends_stream(ErrorKind::RealtimeDenied));
    }

    #[test]
    fn a_device_range_holds_its_periods_or_is_none() {
        let range = range_of(SupportedBufferSize::Range { min: 64, max: 8192 });
        assert_eq!(range, Some(PeriodRange { min: 64, max: 8192 }));
        assert_eq!(range_of(SupportedBufferSize::Unknown), None, "no range: the device's default");
        let backwards = SupportedBufferSize::Range { min: 512, max: 64 };
        assert_eq!(range_of(backwards), None, "a range that holds none: the device's default");
    }
}
