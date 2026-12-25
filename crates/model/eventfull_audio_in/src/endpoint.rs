//! Capture endpoints, what a probe finds on one, and its state now.

use core::fmt;

use exact_units::prefix::One;
use exact_units::units::{Bit, Channel, Decibel, Item, Ratio};
use exact_units::{Count, Fixed, Index, Nanos};
use shrink_wrap::prelude::*;
pub use ww_usb_id::{UsbDevice, UsbId};

use crate::format::{Format, Rate, SampleKind};
use crate::mode::{Mode, Modes, ModesOwned};
use crate::refusal::RefusalOwned;
use crate::remote::Remote;

/// A gain in decibels against unity: output over input in amplitude, 20·lg; 0 dB passes the signal unchanged. No
/// reference level (dBFS, dBV) belongs to it. A float, as the system gives it.
pub type Gain = Fixed<Decibel, One, f32>;

/// A capture endpoint: one input of a device as its driver exposes it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Endpoint<'i> {
    /// The backend's id of the endpoint, stable across runs and plugs.
    pub id: &'i str,
    /// The endpoint's name, as the system shows it.
    pub name: &'i str,
    /// The name of the device it belongs to.
    pub device: &'i str,
    /// The USB device, when it is one and the backend can read it: its ids, its serial when it has one, and the port
    /// it is plugged into, so two cards of one vendor and product differ.
    pub usb: Option<UsbDevice>,
    /// The driver serving it, where the backend can read it.
    pub driver: Option<Driver<'i>>,
    /// Whether it is there and usable.
    pub presence: Presence,
    /// Whether it is the system's default capture endpoint.
    pub default: bool,
    /// Why this endpoint is not the system's own sound card; `None` where it is.
    #[default = None]
    #[since = "w2.5"]
    pub remote: Option<Remote>,
    /// How a stream can use it: exclusively, shared or both; `None` in a recording made before endpoints told it.
    #[default = None]
    #[since = "w2.7"]
    pub modes: Option<Modes<'i>>,
}

/// A device's driver.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Driver<'i> {
    /// The driver's service name (`usbaudio2` for Windows' USB Audio Class 2 driver).
    pub service: &'i str,
    /// The driver's name as installed (`USB Audio Class 2 Device`); empty when the system gives none.
    pub description: &'i str,
    /// Who provides it.
    pub provider: &'i str,
    /// Its version, as the system reports it.
    pub version: &'i str,
}

/// Whether an endpoint is there and usable.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Presence {
    /// Present and enabled.
    Active,
    /// Present, turned off by the person.
    Disabled,
    /// Its device is not connected.
    NotPresent,
    /// Its jack has nothing plugged in.
    Unplugged,
}

/// What a probe found on an endpoint: the formats its device takes exactly as they are, asked one by one, and what it
/// offers besides.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Probe<'i> {
    /// The endpoint probed.
    pub endpoint: Endpoint<'i>,
    /// The backend and its mode (`wasapi exclusive`).
    pub backend: &'i str,
    /// Every format the device accepted as asked, with the channel mask it accepted.
    pub formats: RefVec<'i, Format>,
    /// Formats asked.
    pub asked: Count<Item, u32>,
    /// The ranges the driver declares, which over-report: each is a box every accepted format lies in.
    pub declared: RefVec<'i, DeclaredRange>,
    /// The format the system's setting runs the device at for shared use (Windows' Default Format), which a stream
    /// of this backend does not use.
    pub device_format: Option<Format>,
    /// The format the system's shared engine mixes in, before it converts to the device format.
    pub mix_format: Option<Format>,
    /// The device's periods.
    pub periods: Periods,
    /// The channels' names as the driver gives them; empty when it gives none.
    pub channel_names: RefVec<'i, &'i str>,
    /// The device's own gain stage and mute.
    pub controls: Controls,
    /// Processing the system binds to the endpoint for shared streams.
    pub effects: Effects<'i>,
    /// Other endpoints of the same device, which a class driver clocks from the same source.
    pub same_device: RefVec<'i, SameDevice<'i>>,
    /// The device's clock source, where the backend can read it.
    pub clock: Clock<'i>,
    /// What is known about this device and driver from earlier checks.
    pub quirks: RefVec<'i, Quirk<'i>>,
    /// What the device offers that the backend cannot deliver as it is, each with why: a sample format the contract
    /// cannot carry (unsigned, big endian), an access the backend does not read, a gain stage it cannot tell apart.
    #[default = Default::default()]
    #[since = "w2.4"]
    pub left_out: RefVec<'i, &'i str>,
}

/// A range of formats a driver declares; an upper bound, not a promise for every format in it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct DeclaredRange {
    /// Most channels.
    pub channels_max: Count<Channel, u16>,
    /// The fewest bits a sample carries as the driver declares them: valid bits for most drivers (a USB Audio device
    /// declares 24 for 24 bits in a 4-byte slot), the container for some.
    pub bits_min: Count<Bit, u8>,
    /// The most bits a sample carries, read as [DeclaredRange::bits_min] is.
    pub bits_max: Count<Bit, u8>,
    /// The lowest rate.
    pub rate_min: Rate,
    /// The highest rate.
    pub rate_max: Rate,
    /// Integer or float; `None` for any or for a kind with no sample (compressed).
    pub kind: Option<SampleKind>,
}

/// A device's periods: how often it hands over a buffer.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Periods {
    /// The period it uses when none is asked.
    pub default: Nanos<u64>,
    /// The shortest it takes.
    pub min: Nanos<u64>,
}

/// The device's own gain stage and mute, as it offers them: a control it lacks is absent.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Controls {
    /// The gain stage's range, when there is one.
    pub volume: Option<VolumeRange>,
    /// Whether the device has a mute.
    pub mute: bool,
}

/// The range and steps of a device's gain stage, in dB against unity.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct VolumeRange {
    /// The lowest gain.
    pub min: Gain,
    /// The highest gain.
    pub max: Gain,
    /// One step of gain.
    pub step: Gain,
    /// Channels with a gain of their own.
    pub channels: Count<Channel, u16>,
    /// Whether the device does the gain itself, not the system in software.
    pub hardware: bool,
}

impl VolumeRange {
    /// Refuses `gain` outside `min..=max`, or a `channel` without a gain of its own; `None` is the master gain.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::GainOutOfRange] or [RefusalOwned::NoSuchChannel].
    pub fn check(&self, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        if let Some(channel) = channel
            && channel.get() >= self.channels.get()
        {
            return Err(RefusalOwned::NoSuchChannel { channel, channels: self.channels });
        }
        let inside = gain.get() >= self.min.get() && gain.get() <= self.max.get();
        if inside {
            Ok(())
        } else {
            Err(RefusalOwned::GainOutOfRange { asked: gain, min: self.min, max: self.max })
        }
    }
}

/// Processing the system binds to an endpoint for shared streams; an exclusive stream bypasses it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Effects<'i> {
    /// What the system stores about the endpoint's effects: the effects bound to each slot, their names, the
    /// processing modes they support.
    pub properties: RefVec<'i, Effect<'i>>,
    /// Whether the person turned system effects off for the endpoint; `None` when the backend cannot tell.
    pub off: Option<bool>,
}

/// One property of an endpoint's effects.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Effect<'i> {
    /// What it is (`stream effect`, `mode effect`, `name`, `stream modes`), or the system's own key for one this
    /// backend does not name.
    pub property: &'i str,
    /// Its value: an effect's class id, a name, a list of processing modes.
    pub value: &'i str,
}

/// A device's clock source.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Clock<'i> {
    /// The backend cannot read it.
    Unreadable {
        /// Why.
        why: &'i str,
    },
    /// The source the device clocks from.
    Source {
        /// Its name (internal, S/PDIF, ADAT, word clock).
        name: &'i str,
        /// Whether it is locked; `None` when the device does not say.
        locked: Option<bool>,
    },
}

/// A fact about a device and driver found in an earlier check, shown with every probe, never applied silently.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Quirk<'i> {
    /// The device.
    pub usb: UsbId,
    /// The driver version it was found on; `None` for every version.
    pub driver_version: Option<&'i str>,
    /// What was found.
    pub what: &'i str,
}

/// An endpoint's state now.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct State<'i> {
    /// Whether it is there and usable.
    pub presence: Presence,
    /// The device's gain stage now, when it has one.
    pub volume: Option<Volume<'i>>,
    /// Whether the device is muted, when it has a mute.
    pub mute: Option<bool>,
    /// The audio sessions on the endpoint: who holds or held it.
    pub sessions: RefVec<'i, Session<'i>>,
    /// Other endpoints of the same device and who holds them: one streaming at its rate can keep the device from
    /// taking any other.
    pub same_device: RefVec<'i, SameDevice<'i>>,
    /// Whether the system lets desktop programs capture.
    pub consent: Consent,
    /// Who holds the device's reservation, where the system has one (`org.freedesktop.ReserveDevice1` on Linux): a
    /// sound server asked to let go when a stream opens. `None` when nobody holds it or the system has none.
    #[default = None]
    #[since = "w2.4"]
    pub reserved: Option<Holder<'i>>,
    /// The mode of the host's own stream of the endpoint, while it has one open; `None` from a backend, which does not
    /// know the host's streams.
    #[default = None]
    #[since = "w2.7"]
    pub open: Option<Mode>,
    /// The programs that capture from the endpoint through the system's sound server, where that tells them: in
    /// [State::sessions] the server's own session stands for all of them.
    #[default = Default::default()]
    #[since = "w2.7"]
    pub clients: RefVec<'i, Session<'i>>,
    /// What the system's sound engine does to the samples of shared streams besides the device's own gain stage;
    /// `None` where it has no levels of its own.
    #[default = None]
    #[since = "w2.7"]
    pub engine: Option<EngineLevels>,
}

/// The gain and mute a sound engine applies to the shared streams of an endpoint.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct EngineLevels {
    /// Its gain, of the loudest channel; 0 dB passes the samples as they are.
    pub gain: Gain,
    /// Whether it delivers silence.
    pub mute: bool,
}

/// A program holding a device's reservation, as it names itself.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Holder<'i> {
    /// The program's name for itself (`PipeWire`, `PulseAudio`); empty when it gives none.
    pub application: &'i str,
    /// The program's name for the device (`alsa_card.usb-BEHRINGER_UMC202HD_192k-00`); empty when it gives none.
    pub device: &'i str,
    /// The priority it holds the reservation with: it lets go to a higher one if it wants to.
    pub priority: i32,
    /// Its process, when the system tells it.
    pub process: Option<u32>,
    /// The process's name; empty when unknown.
    pub process_name: &'i str,
}

/// `PipeWire (wireplumber, process 1966) for alsa_card.pci-0000_04_00.6 at priority -20`.
impl fmt::Display for HolderOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let application = if self.application.is_empty() {
            "a program"
        } else {
            self.application.as_str()
        };
        write!(f, "{application}")?;
        match (self.process, self.process_name.is_empty()) {
            (Some(process), true) => write!(f, " (process {process})")?,
            (Some(process), false) => write!(f, " ({}, process {process})", self.process_name)?,
            (None, false) => write!(f, " ({})", self.process_name)?,
            (None, true) => {}
        }
        if !self.device.is_empty() {
            write!(f, " for {}", self.device)?;
        }
        write!(f, " at priority {}", self.priority)
    }
}

/// Another endpoint of the same device, which a class driver clocks from the same source.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct SameDevice<'i> {
    /// The endpoint's id.
    pub id: &'i str,
    /// The endpoint's name, as the system shows it.
    pub name: &'i str,
    /// Whether it plays or captures.
    pub direction: Direction,
    /// The rate the system's shared engine runs it at; `None` when it is not usable now.
    pub shared_rate: Option<Rate>,
    /// The audio sessions on it.
    pub sessions: RefVec<'i, Session<'i>>,
}

/// Whether an endpoint plays or captures.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Direction {
    /// It plays.
    Render,
    /// It captures.
    Capture,
}

impl SameDeviceOwned {
    /// Whether a program streams on it now.
    pub fn streaming(&self) -> bool {
        self.sessions.iter().any(|s| s.state == SessionState::Active)
    }

    /// Whether a program streams on it or holds a stream open there; the system's own session, always open, does not
    /// count until it streams.
    pub fn held(&self) -> bool {
        self.streaming() || self.sessions.iter().any(|s| s.state == SessionState::Inactive && s.process != 0)
    }

    /// Whether it is [held](Self::held) at another rate than `rate`, which can keep the device from taking `rate`.
    pub fn blocks(&self, rate: Rate) -> bool {
        self.held() && self.shared_rate != Some(rate)
    }
}

/// `the same device's render endpoint Speakers (UMC202HD 192k) is in use at 48000 Hz by process 4711`.
impl fmt::Display for SameDeviceOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let direction = match self.direction {
            Direction::Render => "render",
            Direction::Capture => "capture",
            Direction::Unknown(_) => "other",
        };
        write!(f, "the same device's {direction} endpoint {} ", self.name)?;
        let (wanted, what) = if self.streaming() {
            (SessionState::Active, "is in use")
        } else if self.held() {
            (SessionState::Inactive, "has a stream open, not streaming,")
        } else {
            return write!(f, "is not in use");
        };
        write!(f, "{what}")?;
        if let Some(rate) = self.shared_rate {
            write!(f, " at {} Hz", rate.get())?;
        }
        let mut processes: Vec<u32> = self.sessions.iter().filter(|s| s.state == wanted).map(|s| s.process).collect();
        processes.sort_unstable();
        processes.dedup();
        for (i, process) in processes.iter().enumerate() {
            write!(f, "{}{process}", if i == 0 { " by process " } else { ", " })?;
        }
        Ok(())
    }
}

/// A gain stage's settings now, in dB against unity.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Volume<'i> {
    /// The master gain.
    pub master: Gain,
    /// The master gain as the system's slider shows it, 0 to 1.
    pub scalar: Fixed<Ratio, One, f32>,
    /// Each channel's gain.
    pub channels: RefVec<'i, Gain>,
}

/// One audio session on an endpoint.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Session<'i> {
    /// The process; 0 for the system's.
    pub process: u32,
    /// Its name, as the session gives it; empty when it gives none.
    pub name: &'i str,
    /// Whether it streams now.
    pub state: SessionState,
}

/// Whether a session streams.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum SessionState {
    /// It streams now.
    Active,
    /// Open, not streaming.
    Inactive,
    /// Ended.
    Expired,
}

/// Whether the system lets desktop programs capture: Windows' privacy setting, the device node's permissions on Linux.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Consent {
    /// Capture is allowed.
    Allowed,
    /// Capture is denied: streams deliver silence or fail to open.
    Denied,
    /// The backend cannot read the setting.
    Unreadable,
}
