//! [CpalOut]: a cpal output stream on a thread of its own, taking the player's sound from its [SoundFeed].

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig};
use eventfull_player::{AudioFault, AudioOut, Heard, SoundFeed};
use eventfull_sound::SoundShape;

use crate::position::{Position, STALL_MAX_S};

/// How long opening or starting a device may take before it counts as failed.
pub const START_WAIT_MAX: Duration = Duration::from_secs(5);

/// Commands waiting for the device's thread.
const COMMANDS_MAX: usize = 4;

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
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Device(e) => Some(e),
            Self::Spawn(e) => Some(e),
            Self::NoDevice | Self::Format(_) | Self::Shape | Self::Timeout => None,
        }
    }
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
}

impl Shared {
    fn now_s(&self) -> f64 {
        self.opened.elapsed().as_secs_f64()
    }

    fn position(&self) -> MutexGuard<'_, Position> {
        self.position.lock().expect("the play position's lock is not poisoned")
    }

    fn fault(&self) -> MutexGuard<'_, Option<AudioFault>> {
        self.fault.lock().expect("the device fault's lock is not poisoned")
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
/// disappears, changes or stops asking for samples for [STALL_MAX_S] seconds reports an [AudioFault]; the stream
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
    /// Opens the device `choice` names in its own rate and channels.
    ///
    /// # Errors
    ///
    /// No such device, a device that refuses or does not answer, or a sample format this crate does not convert to.
    pub fn open(choice: DeviceChoice) -> Result<Self, OpenError> {
        let (reply, opened) = mpsc::sync_channel(1);
        let (commands, receive) = mpsc::sync_channel(COMMANDS_MAX);
        let thread = std::thread::Builder::new()
            .name("eventfull-audio-out".to_owned())
            .spawn(move || device_thread(&choice, &reply, &receive))
            .map_err(OpenError::Spawn)?;
        let (shape, shared) = match opened.recv_timeout(START_WAIT_MAX) {
            Ok(Ok(opened)) => opened,
            Ok(Err(e)) => {
                join(thread);
                return Err(e);
            }
            Err(_) => return Err(OpenError::Timeout),
        };
        Ok(Self { shape, shared, commands, thread: Mutex::new(Some(thread)) })
    }

    /// Opens the system's default output device.
    ///
    /// # Errors
    ///
    /// As [CpalOut::open].
    pub fn open_default() -> Result<Self, OpenError> {
        Self::open(DeviceChoice::Default)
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
        let now = self.shared.now_s();
        self.shared.position().heard(now)
    }

    fn latency(&self) -> Duration {
        let now = self.shared.now_s();
        Duration::from_secs_f64(self.shared.position().latency_s(now))
    }

    fn fault(&self) -> Option<AudioFault> {
        let now = self.shared.now_s();
        if self.shared.position().stalled(now) {
            self.shared.fail(format!("the sound device took no samples for {STALL_MAX_S} s"));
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
fn device_thread(choice: &DeviceChoice, reply: &SyncSender<Result<(SoundShape, Arc<Shared>), OpenError>>, commands: &Receiver<Command>) {
    let opened = match open_device(choice) {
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
    });
    if reply.send(Ok((opened.shape, Arc::clone(&shared)))).is_err() {
        return;
    }
    let mut stream: Option<Stream> = None;
    while let Ok(command) = commands.recv() {
        match command {
            Command::Start(feed, started) => {
                stream = None;
                let r = build(&opened, feed, &shared).and_then(|s| {
                    s.play().map_err(|e| fault_of(&e))?;
                    shared.position().started(shared.now_s());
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
}

fn open_device(choice: &DeviceChoice) -> Result<Opened, OpenError> {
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
    Ok(Opened { device, config: default.config(), format, shape })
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
            let delay_s = t.playback.checked_duration_since(t.callback).unwrap_or_default().as_secs_f64();
            let now = shared.now_s();
            shared.position().wrote(now, delay_s, (data.len() / channels) as u64, taken);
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
}
