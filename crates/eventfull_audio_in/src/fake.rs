//! [FakeInput]: a scripted source of generated samples, for tests and for the check tool without hardware.
//!
//! It keeps the contract's promises the way a backend must: it refuses a format its endpoint does not list, names
//! every gap through [Continuity], and ends with [EventOwned::Stopped]. Samples are a function of position and
//! channel ([fake_samples]), so a test can check a recording bit for bit.

use std::collections::VecDeque;
use std::time::Duration;

use exact_units::{Count, Fixed, Index, Nanos};

use crate::continuity::Continuity;
use crate::endpoint::{
    ClockOwned, Consent, Controls, DeclaredRange, Direction, DriverOwned, EffectsOwned, EndpointOwned, Gain, Periods, Presence, ProbeOwned,
    SameDeviceOwned, SessionOwned, SessionState, StateOwned, UsbDevice, UsbId, VolumeOwned, VolumeRange,
};
use crate::format::{Container, Format, Rate, SampleKind};
use crate::quirks::quirks;
use crate::refusal::RefusalOwned;
use crate::ring::BlockMeta;
use crate::source::{AudioInput, CaptureStream};
use crate::stream::{Block, BlockFlags, Captured, EventOwned, Period, StopCauseOwned, StreamInfoOwned};

/// What happens at a block of a fake stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeStep {
    /// The device skips `frames` before the block, unflagged.
    Skip(u32),
    /// The device sets its discontinuity flag on the block.
    Flag,
    /// The device marks the block silent; its samples are zeros.
    Silent,
    /// The device cannot timestamp the block.
    TimestampError,
    /// The host drops `frames` before the block for want of room.
    Overrun(u32),
    /// The device goes away instead of delivering the block.
    Gone,
}

/// One endpoint of a [FakeInput] and how its streams behave.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeEndpoint {
    /// The endpoint as listed.
    pub endpoint: EndpointOwned,
    /// The formats its device takes.
    pub formats: Vec<Format>,
    /// Its periods.
    pub periods: Periods,
    /// Its gain stage and mute.
    pub controls: Controls,
    /// Its state.
    pub state: StateOwned,
    /// Whether another program holds it in exclusive mode.
    pub held: bool,
    /// Whether it reports a block's position and host time at the block's end, not at its first frame.
    pub stamps_at_end: bool,
    /// What happens at which block, by block number from 0.
    pub script: Vec<(u64, FakeStep)>,
}

/// A source of fake endpoints.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FakeInput {
    /// Its endpoints.
    pub endpoints: Vec<FakeEndpoint>,
}

/// The id of [FakeEndpoint::umc202hd]'s endpoint.
pub const UMC202HD_ID: &str = "fake:umc202hd";

/// The fake counter's time when a stream starts, in nanoseconds.
const STARTED: u64 = 1_000_000;

/// The time from a block's end to the host having read it.
const READ_LATENCY: Nanos<u64> = Nanos::new(200_000);

fn db(level: f32) -> Gain {
    Gain::try_new(level).expect("a level written here is finite")
}

impl FakeEndpoint {
    /// An endpoint shaped like a Behringer UMC202HD on Windows' class driver, as measured: 2 channels, 24 valid bits in
    /// 32, six rates, periods of 10 ms and 3 ms, a gain stage from -127 to 0 dB.
    ///
    /// # Panics
    ///
    /// Never: its levels are finite constants.
    pub fn umc202hd() -> Self {
        let formats = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
            .map(|rate| Format::int(rate, 2, Container::bounded(32), 24).with_mask(0x3))
            .to_vec();
        Self {
            endpoint: EndpointOwned {
                id: UMC202HD_ID.to_owned(),
                name: "Line (UMC202HD 192k)".to_owned(),
                device: "UMC202HD 192k".to_owned(),
                usb: Some(umc202hd_usb()),
                driver: Some(DriverOwned {
                    service: "usbaudio2".to_owned(),
                    description: "USB Audio Class 2 Device".to_owned(),
                    provider: "Microsoft".to_owned(),
                    version: "10.0.26100.10248".to_owned(),
                }),
                presence: Presence::Active,
                default: true,
            },
            formats,
            periods: Periods { default: Nanos::new(10_000_000), min: Nanos::new(3_000_000) },
            controls: Controls {
                volume: Some(VolumeRange {
                    min: db(-127.0),
                    max: db(0.0),
                    step: db(1.0),
                    channels: Count::new(2),
                    hardware: true,
                }),
                mute: true,
            },
            state: StateOwned {
                presence: Presence::Active,
                volume: Some(VolumeOwned {
                    master: db(0.0),
                    scalar: exact_units::Fixed::try_new(1.0).expect("finite"),
                    channels: vec![db(0.0); 2],
                }),
                mute: Some(false),
                sessions: Vec::new(),
                same_device: vec![SameDeviceOwned {
                    id: "fake:umc202hd-out".to_owned(),
                    name: "Speakers (UMC202HD 192k)".to_owned(),
                    direction: Direction::Render,
                    shared_rate: Some(Fixed::new(48_000)),
                    sessions: Vec::new(),
                }],
                consent: Consent::Allowed,
            },
            held: false,
            stamps_at_end: false,
            script: Vec::new(),
        }
    }

    /// The endpoint with `step` at block `block`.
    #[must_use]
    pub fn with_step(mut self, block: u64, step: FakeStep) -> Self {
        self.script.push((block, step));
        self
    }

    /// The endpoint with positions and host times reported at each block's end.
    #[must_use]
    pub fn stamping_at_end(mut self) -> Self {
        self.stamps_at_end = true;
        self
    }

    /// The endpoint while `process` plays on the same device at `rate`: only formats of that rate are taken.
    #[must_use]
    pub fn while_playing(mut self, rate: Rate, process: u32) -> Self {
        self.formats.retain(|f| f.rate == rate);
        for other in &mut self.state.same_device {
            other.shared_rate = Some(rate);
            other.sessions = vec![SessionOwned { process, name: String::new(), state: SessionState::Active }];
        }
        self
    }
}

impl FakeInput {
    /// A source of one endpoint.
    pub fn new(endpoint: FakeEndpoint) -> Self {
        Self { endpoints: vec![endpoint] }
    }

    fn find(&self, id: &str) -> Result<&FakeEndpoint, RefusalOwned> {
        self.endpoints
            .iter()
            .find(|e| e.endpoint.id == id)
            .ok_or_else(|| RefusalOwned::NoSuchEndpoint { id: id.to_owned() })
    }
}

impl AudioInput for FakeInput {
    type Stream = FakeStream;

    fn backend(&self) -> &'static str {
        "fake"
    }

    fn endpoints(&self) -> Result<Vec<EndpointOwned>, RefusalOwned> {
        Ok(self.endpoints.iter().map(|e| e.endpoint.clone()).collect())
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        let e = self.find(id)?;
        let channels_max = e.formats.iter().map(|f| f.channels.get()).max().unwrap_or(0);
        let declared = DeclaredRange {
            channels_max: Count::new(channels_max),
            bits_min: e.formats.iter().map(|f| f.valid).min().unwrap_or(Count::new(0)),
            bits_max: e.formats.iter().map(|f| f.valid).max().unwrap_or(Count::new(0)),
            rate_min: e.formats.iter().map(|f| f.rate).min().unwrap_or(exact_units::Fixed::new(0)),
            rate_max: e.formats.iter().map(|f| f.rate).max().unwrap_or(exact_units::Fixed::new(0)),
            kind: Some(SampleKind::Int),
        };
        let asked = u32::try_from(e.formats.len()).unwrap_or(u32::MAX);
        Ok(ProbeOwned {
            endpoint: e.endpoint.clone(),
            backend: self.backend().to_owned(),
            formats: e.formats.clone(),
            asked: Count::new(asked),
            declared: vec![declared],
            device_format: Some(Format::int(44_100, channels_max, Container::bounded(32), 24).with_mask(0x3)),
            mix_format: Some(Format::float(48_000, channels_max, Container::bounded(32)).with_mask(0x3)),
            periods: e.periods,
            channel_names: Vec::new(),
            controls: e.controls,
            effects: EffectsOwned { properties: Vec::new(), off: Some(false) },
            same_device: e.state.same_device.clone(),
            clock: ClockOwned::Unreadable { why: "a fake device has no clock source to read".to_owned() },
            quirks: e
                .endpoint
                .usb
                .as_ref()
                .map(|usb| quirks(usb.id, e.endpoint.driver.as_ref().map(|d| d.version.as_str())))
                .unwrap_or_default(),
        })
    }

    fn state(&self, id: &str) -> Result<StateOwned, RefusalOwned> {
        Ok(self.find(id)?.state.clone())
    }

    fn open(&self, id: &str, format: Format, period: Period) -> Result<FakeStream, RefusalOwned> {
        let e = self.find(id)?;
        format.check().map_err(|why| RefusalOwned::InvalidFormat { why: why.to_string() })?;
        if e.endpoint.presence != Presence::Active {
            return Err(RefusalOwned::EndpointGone);
        }
        if !e.formats.contains(&format) {
            return Err(RefusalOwned::FormatRefused {
                asked: format,
                accepted: e.formats.clone(),
                held: e.state.same_device.iter().filter(|d| d.blocks(format.rate)).cloned().collect(),
            });
        }
        if e.held {
            return Err(RefusalOwned::InUse);
        }
        let period = match period {
            Period::Default => e.periods.default,
            Period::Minimum => e.periods.min,
            Period::Asked { period } if period < e.periods.min => {
                return Err(RefusalOwned::PeriodRefused { asked: period, min: e.periods.min });
            }
            Period::Asked { period } => period,
            Period::Unknown(_) => return Err(RefusalOwned::Unsupported { what: "a period of a newer wire revision".to_owned() }),
        };
        let frames = u64::from(format.rate.get()).saturating_mul(period.get()) / 1_000_000_000;
        let buffer = u32::try_from(frames.max(1)).map_err(|_overflow| RefusalOwned::PeriodRefused { asked: period, min: e.periods.min })?;
        Ok(FakeStream {
            info: StreamInfoOwned {
                endpoint: id.to_owned(),
                format,
                period,
                buffer: Count::new(buffer),
                backend: self.backend().to_owned(),
                realtime: false,
            },
            script: e.script.clone(),
            phase: Phase::Opened,
            block: 0,
            position: 0,
            pending: VecDeque::new(),
            continuity: Continuity::new(format.rate, Nanos::new(STARTED)),
            stamps_at_end: e.stamps_at_end,
            samples: Vec::with_capacity(format.frame_bytes() * usize::try_from(buffer).unwrap_or(0)),
            meta: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opened,
    Running,
    Ended,
}

/// A stream of a [FakeInput]: one block per call, never waiting.
#[derive(Debug)]
pub struct FakeStream {
    info: StreamInfoOwned,
    script: Vec<(u64, FakeStep)>,
    phase: Phase,
    block: u64,
    position: u64,
    pending: VecDeque<EventOwned>,
    continuity: Continuity,
    samples: Vec<u8>,
    stamps_at_end: bool,
    meta: Option<BlockMeta>,
}

impl FakeStream {
    /// The fake counter's time at `position`.
    fn time(&self, position: u64) -> Nanos<u64> {
        let rate = u64::from(self.info.format.rate.get());
        Nanos::new(STARTED + position.saturating_mul(1_000_000_000) / rate)
    }

    /// What the device reports of `frames` frames captured from `first` on.
    fn meta_at(&self, first: u64, frames: u32, flags: BlockFlags) -> BlockMeta {
        let end = first + u64::from(frames);
        let stamped = if self.stamps_at_end { end } else { first };
        BlockMeta {
            position: Index::new(stamped),
            frames: Count::new(frames),
            host_time: self.time(stamped),
            read_time: Nanos::new(self.time(end).get() + READ_LATENCY.get()),
            flags,
        }
    }

    fn steps(&self, block: u64) -> impl Iterator<Item = FakeStep> + '_ {
        self.script.iter().filter(move |(b, _)| *b == block).map(|(_, s)| *s)
    }

    /// Makes block number `self.block`, queueing the events before it, or queues the device's going away instead.
    fn make_block(&mut self) {
        let format = self.info.format;
        let frames = self.info.buffer.get();
        let mut flags = BlockFlags::default();
        for step in self.steps(self.block).collect::<Vec<_>>() {
            match step {
                FakeStep::Skip(n) => self.position += u64::from(n),
                FakeStep::Flag => flags.discontinuity = true,
                FakeStep::Silent => flags.silent = true,
                FakeStep::TimestampError => flags.timestamp_error = true,
                FakeStep::Overrun(n) => {
                    let meta = self.meta_at(self.position, n, BlockFlags::default());
                    self.pending.extend(self.continuity.block(&meta));
                    self.pending.push_back(EventOwned::Overrun { at: meta.position, frames: Count::new(u64::from(n)) });
                    self.position += u64::from(n);
                }
                FakeStep::Gone => {
                    self.pending.push_back(EventOwned::Stopped { cause: StopCauseOwned::DeviceGone });
                    return;
                }
            }
        }
        let meta = self.meta_at(self.position, frames, flags);
        self.pending.extend(self.continuity.block(&meta));
        self.samples = if flags.silent {
            vec![0; format.frame_bytes() * frames as usize]
        } else {
            fake_samples(format, self.position, frames)
        };
        self.meta = Some(meta);
        self.position += u64::from(frames);
        self.block += 1;
    }
}

impl CaptureStream for FakeStream {
    fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        if self.phase != Phase::Opened {
            return Err(RefusalOwned::WrongState { what: "the stream was started before".to_owned() });
        }
        self.phase = Phase::Running;
        self.pending.push_back(EventOwned::Started { at: Nanos::new(STARTED) });
        Ok(())
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        if self.phase == Phase::Running {
            self.pending.push_back(EventOwned::Stopped { cause: StopCauseOwned::Caller });
            self.phase = Phase::Ended;
        }
        Ok(())
    }

    fn next(&mut self, _wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        if let Some(event) = self.pending.pop_front() {
            if matches!(event, EventOwned::Stopped { .. }) {
                self.phase = Phase::Ended;
                self.pending.clear();
            }
            return Ok(Some(Captured::Event(event)));
        }
        if let Some(meta) = self.meta.take() {
            return Ok(Some(Captured::Block(Block {
                position: meta.position,
                frames: meta.frames,
                host_time: meta.host_time,
                read_time: meta.read_time,
                flags: meta.flags,
                samples: shrink_wrap::prelude::RefVec::new_bytes(&self.samples),
            })));
        }
        match self.phase {
            Phase::Opened => Ok(None),
            Phase::Ended => Err(RefusalOwned::WrongState { what: "the stream has ended".to_owned() }),
            Phase::Running => {
                self.make_block();
                self.next(Duration::ZERO)
            }
        }
    }
}

/// The samples a fake device delivers for `frames` frames from `position` in `format`: a hash of frame and channel in
/// the valid bits, at the top of each container, the bits below them 0.
pub fn fake_samples(format: Format, position: u64, frames: u32) -> Vec<u8> {
    let channels = u64::from(format.channels.get());
    let bytes = format.sample_bytes();
    let mut out = Vec::with_capacity(format.frame_bytes() * frames as usize);
    for frame in position..position + u64::from(frames) {
        for channel in 0..channels {
            let hash = (frame.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ channel.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)).rotate_left(29);
            let word = match format.kind {
                SampleKind::Float if bytes == 8 => (f64::from((hash >> 40) as u32) / f64::from(1u32 << 24) - 0.5).to_bits(),
                SampleKind::Float => u64::from(((f64::from((hash >> 40) as u32) / f64::from(1u32 << 24) - 0.5) as f32).to_bits()),
                SampleKind::Int | SampleKind::Unknown(_) => {
                    let container = u32::from(format.container.get());
                    let valid = u32::from(format.valid.get());
                    (hash >> (64 - valid)) << (container - valid)
                }
            };
            out.extend(word.to_le_bytes().into_iter().take(bytes));
        }
    }
    out
}

/// The UMC202HD as Bogdan's PC enumerates it: no serial, so the port it is plugged into names it.
fn umc202hd_usb() -> UsbDevice {
    let path = ww_usb_id::UsbPath::new("PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)", &[7]).expect("a valid path");
    UsbDevice { path: Some(path), ..UsbDevice::new(UsbId::new(0x1397, 0x0507)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_samples_keep_the_low_bits_zero() {
        let s = fake_samples(Format::int(96_000, 2, Container::bounded(32), 24), 0, 4);
        assert_eq!(s.len(), 32);
        assert!(s.chunks(4).all(|c| c.first() == Some(&0)));
        assert_ne!(s, vec![0; 32]);
    }
}

