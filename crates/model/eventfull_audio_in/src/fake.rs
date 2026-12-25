//! [FakeInput]: a scripted source of generated samples, for tests and for the check tool without hardware.
//!
//! It keeps the contract's promises the way a backend must: it refuses a format its endpoint does not list, names
//! every gap through [Continuity], and ends with [EventOwned::Stopped]. Samples are a function of position and
//! channel ([fake_samples]), so a test can check a recording bit for bit.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use exact_units::units::Channel;
use exact_units::{Count, Fixed, Index, Nanos};

use crate::continuity::Continuity;
use crate::endpoint::{
    ClockOwned, Consent, Controls, DeclaredRange, Direction, DriverOwned, EffectsOwned, EndpointOwned, Gain, Periods, Presence, ProbeOwned,
    SameDeviceOwned, SessionOwned, SessionState, StateOwned, UsbDevice, UsbId, VolumeOwned, VolumeRange,
};
use crate::format::{Container, Format, Rate, SampleKind};
use crate::mode::{Mode, ModesOwned, SharedOwned};
use crate::quirks::quirks;
use crate::refusal::RefusalOwned;
use crate::ring::BlockMeta;
use crate::source::{AudioInput, CaptureStream};
use crate::stream::{Block, BlockFlags, Captured, EventOwned, Period, StopCauseOwned, StreamInfoOwned};
use crate::watch::{ChangeKind, Tell, Watching};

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

/// When a fake stream's blocks come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FakePace {
    /// At once, one per call: for a reader that stops by itself.
    #[default]
    Free,
    /// As a real device captures them, a period each.
    Real,
    /// As a test lets them out ([FakeInput::release]).
    Stepped,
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
    /// Whether its gain and mute are refused while a stream of it is open, as a backend that cannot change them then.
    pub fixed_while_open: bool,
    /// Whether it is probed only while nobody has it open, as a backend that opens the device to ask it.
    pub probes_alone: bool,
    /// When its blocks come.
    pub pace: FakePace,
}

/// A source of fake endpoints. Its clones share the gains and mutes set on it.
#[derive(Debug, Clone, Default)]
pub struct FakeInput {
    /// Its endpoints, their state as they start.
    pub endpoints: Vec<FakeEndpoint>,
    /// What was set on them since, and their open streams.
    set: Arc<Mutex<Set>>,
}

/// The states set on a [FakeInput]'s endpoints and the streams open on them.
#[derive(Default)]
struct Set {
    /// Each endpoint's state once its gain or mute was set.
    states: Vec<(String, StateOwned)>,
    /// The streams open, by endpoint id.
    streams: Vec<(String, Weak<Mutex<Told>>)>,
    /// The watches of the system, by number.
    watches: Vec<(u64, String, Arc<Tell>)>,
    /// The number the next watch gets.
    next_watch: u64,
    /// How many probes were asked.
    probes: u32,
    /// How many streams were opened.
    opens: u32,
    /// How many shared opens are refused from now on, the engine not having the device back.
    away: u32,
    /// What lets each endpoint's blocks out, by endpoint id.
    gates: Vec<(String, Arc<Gate>)>,
}

impl core::fmt::Debug for Set {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Set")
            .field("states", &self.states)
            .field("streams", &self.streams.len())
            .field("watches", &self.watches.len())
            .field("probes", &self.probes)
            .finish_non_exhaustive()
    }
}

/// A watch of a [FakeInput]: dropped, it tells no more.
struct FakeWatch {
    set: Weak<Mutex<Set>>,
    number: u64,
}

impl Drop for FakeWatch {
    fn drop(&mut self) {
        if let Some(set) = self.set.upgrade() {
            locked(&set).watches.retain(|(number, _, _)| *number != self.number);
        }
    }
}

/// What an endpoint's streams wait at for their next block.
#[derive(Debug, Default)]
struct Gate {
    /// Blocks let out and not yet read.
    blocks: Mutex<u64>,
    changed: Condvar,
}

impl Gate {
    /// Waits at most `wait` for a block or for something told; true when a block was let out, which it takes.
    fn pass(&self, wait: Duration, told: &Mutex<Told>) -> bool {
        let blocks = locked(&self.blocks);
        let shut = |blocks: &mut u64| *blocks == 0 && !locked(told).any();
        let waited = self.changed.wait_timeout_while(blocks, wait, shut);
        let (mut blocks, _timeout) = waited.unwrap_or_else(PoisonError::into_inner);
        if *blocks == 0 || locked(told).any() {
            return false;
        }
        *blocks -= 1;
        true
    }

    fn release(&self, blocks: u64) {
        let mut free = locked(&self.blocks);
        *free = free.saturating_add(blocks);
        drop(free);
        self.changed.notify_all();
    }
}

/// What a set gain or mute tells an open stream.
#[derive(Debug, Default)]
struct Told {
    /// Events to deliver before the next block.
    events: VecDeque<EventOwned>,
    /// The gain each channel's samples are scaled by, in dB; empty for 0 dB.
    gains: Vec<f32>,
    /// Whether the device was unplugged.
    gone: bool,
    /// Whether the stream has the device for itself.
    mode: Mode,
}

impl Told {
    fn any(&self) -> bool {
        self.gone || !self.events.is_empty()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Set {
    /// Keeps `state` as endpoint `id`'s.
    fn keep(&mut self, id: &str, state: StateOwned) {
        self.states.retain(|(of, _)| of != id);
        self.states.push((id.to_owned(), state));
    }

    /// What lets the blocks of endpoint `id` out.
    fn gate(&mut self, id: &str) -> Arc<Gate> {
        if let Some((_, gate)) = self.gates.iter().find(|(of, _)| of == id) {
            return Arc::clone(gate);
        }
        let gate = Arc::new(Gate::default());
        self.gates.push((id.to_owned(), Arc::clone(&gate)));
        gate
    }

    /// The streams of endpoint `id` still open.
    fn open(&mut self, id: &str) -> Vec<Arc<Mutex<Told>>> {
        self.streams.retain(|(_, told)| told.strong_count() > 0);
        self.streams.iter().filter(|(of, _)| of == id).filter_map(|(_, told)| told.upgrade()).collect()
    }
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
                remote: None,
                modes: Some(ModesOwned {
                    exclusive: true,
                    shared: Some(SharedOwned {
                        engine: "a fake engine".to_owned(),
                        format: Format::float(48_000, 2, Container::bounded(32)).with_mask(0x3),
                        switches_profile: false,
                    }),
                }),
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
                reserved: None,
                open: None,
                clients: Vec::new(),
                engine: None,
            },
            held: false,
            stamps_at_end: false,
            script: Vec::new(),
            fixed_while_open: false,
            probes_alone: false,
            pace: FakePace::Free,
        }
    }

    /// The endpoint on a system that shares nothing: exclusive use alone.
    #[must_use]
    pub fn exclusive_only(mut self) -> Self {
        self.endpoint.modes = Some(ModesOwned { exclusive: true, shared: None });
        self
    }

    /// The endpoint as a Bluetooth headset's: its device changes profile as it is opened.
    #[must_use]
    pub fn switching_profile(mut self) -> Self {
        if let Some(shared) = self.endpoint.modes.as_mut().and_then(|modes| modes.shared.as_mut()) {
            shared.switches_profile = true;
        }
        self
    }

    /// The endpoint with its gain and mute refused while a stream of it is open.
    #[must_use]
    pub const fn fixed_while_open(mut self) -> Self {
        self.fixed_while_open = true;
        self
    }

    /// The endpoint with its blocks coming at `pace`.
    #[must_use]
    pub const fn paced(mut self, pace: FakePace) -> Self {
        self.pace = pace;
        self
    }

    /// The endpoint while program `name` captures from it: it lets go when a stream opens, unless [Self::held].
    #[must_use]
    pub fn used_by(mut self, process: u32, name: &str) -> Self {
        self.state.sessions = vec![SessionOwned { process, name: name.to_owned(), state: SessionState::Active }];
        self
    }

    /// The endpoint with `step` at block `block`.
    #[must_use]
    pub fn with_step(mut self, block: u64, step: FakeStep) -> Self {
        self.script.push((block, step));
        self
    }

    /// The endpoint, probed only while nobody has it open.
    #[must_use]
    pub fn probed_alone(mut self) -> Self {
        self.probes_alone = true;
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
        Self { endpoints: vec![endpoint], set: Arc::default() }
    }

    /// Endpoint `id`'s state now: as it started, or as set since.
    fn state_of(&self, e: &FakeEndpoint) -> StateOwned {
        let set = locked(&self.set);
        let found = set.states.iter().find(|(id, _)| *id == e.endpoint.id);
        found.map_or_else(|| e.state.clone(), |(_, state)| state.clone())
    }

    /// Changes endpoint `id`'s state with `change` and tells its open streams.
    fn change(&self, id: &str, change: impl FnOnce(&mut StateOwned)) -> Result<(), RefusalOwned> {
        let e = self.find(id)?;
        let mut state = self.state_of(e);
        let mut set = locked(&self.set);
        let open = set.open(id);
        if e.fixed_while_open && !open.is_empty() {
            return Err(RefusalOwned::WrongState {
                what: "the device's gain and mute are fixed while a stream is open".to_owned(),
            });
        }
        change(&mut state);
        let gains = gains(&state);
        if let (Some(volume), Some(mute)) = (&state.volume, state.mute) {
            for told in &open {
                let mut told = locked(told);
                told.events.push_back(EventOwned::StateChanged { volume: volume.clone(), mute });
                told.gains.clone_from(&gains);
            }
        }
        set.keep(id, state);
        let gate = set.gate(id);
        drop(set);
        gate.release(0);
        Ok(())
    }

    /// Lets `blocks` more blocks of endpoint `id` out, whose pace is [FakePace::Stepped]; blocks nobody read yet add up.
    pub fn release(&self, id: &str, blocks: u64) {
        let gate = locked(&self.set).gate(id);
        gate.release(blocks);
    }

    /// Unplugs endpoint `id`: its open streams end with [StopCauseOwned::DeviceGone] and none opens until [Self::plug].
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchEndpoint].
    pub fn unplug(&self, id: &str) -> Result<(), RefusalOwned> {
        self.set_presence(id, Presence::NotPresent)
    }

    /// Plugs endpoint `id` in again.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchEndpoint].
    pub fn plug(&self, id: &str) -> Result<(), RefusalOwned> {
        self.set_presence(id, Presence::Active)
    }

    fn set_presence(&self, id: &str, presence: Presence) -> Result<(), RefusalOwned> {
        let e = self.find(id)?;
        let state = StateOwned { presence, ..self.state_of(e) };
        let mut set = locked(&self.set);
        if presence != Presence::Active {
            set.open(id).iter().for_each(|told| locked(told).gone = true);
        }
        set.keep(id, state);
        let gate = set.gate(id);
        drop(set);
        gate.release(0);
        Ok(())
    }

    /// Has the programs of `sessions` on endpoint `id` from now on.
    ///
    /// # Errors
    ///
    /// [RefusalOwned::NoSuchEndpoint].
    pub fn set_sessions(&self, id: &str, sessions: Vec<SessionOwned>) -> Result<(), RefusalOwned> {
        let e = self.find(id)?;
        let state = StateOwned { sessions, ..self.state_of(e) };
        locked(&self.set).keep(id, state);
        Ok(())
    }

    /// Refuses the next `opens` shared opens, as a sound server does until it has set a card up again that an exclusive
    /// stream had.
    pub fn keep_away(&self, opens: u32) {
        locked(&self.set).away = opens;
    }

    /// The modes of the streams of endpoint `id` open now.
    pub fn open_modes(&self, id: &str) -> Vec<Mode> {
        let open = locked(&self.set).open(id);
        open.iter().map(|told| locked(told).mode).collect()
    }

    /// How many streams were opened on it.
    pub fn opens(&self) -> u32 {
        locked(&self.set).opens
    }

    /// Whether a stream of endpoint `id` is open.
    pub fn streaming(&self, id: &str) -> bool {
        !locked(&self.set).open(id).is_empty()
    }

    /// Tells each watch of endpoint `id` that the system changed it, as a backend does on the system's notification.
    pub fn tell_change(&self, id: &str, kind: ChangeKind) {
        let tells: Vec<Arc<Tell>> = locked(&self.set)
            .watches
            .iter()
            .filter(|(_, watched, _)| watched == id)
            .map(|(_, _, tell)| Arc::clone(tell))
            .collect();
        for tell in tells {
            tell(kind);
        }
    }

    /// How many probes were asked of it.
    pub fn probes(&self) -> u32 {
        locked(&self.set).probes
    }

    /// How many watches of it live.
    pub fn watches(&self) -> usize {
        locked(&self.set).watches.len()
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
        // an endpoint made away stays away
        let presence = |e: &FakeEndpoint| match e.endpoint.presence {
            Presence::Active => self.state_of(e).presence,
            away => away,
        };
        let listed = |e| EndpointOwned { presence: presence(e), ..e.endpoint.clone() };
        Ok(self.endpoints.iter().map(listed).collect())
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        let e = self.find(id)?;
        if e.probes_alone && !(self.open_modes(id).is_empty() && self.state(id)?.sessions.is_empty()) {
            return Err(RefusalOwned::Held { reserved: None, sessions: self.state(id)?.sessions });
        }
        locked(&self.set).probes += 1;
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
            left_out: Vec::new(),
        })
    }

    fn state(&self, id: &str) -> Result<StateOwned, RefusalOwned> {
        Ok(self.state_of(self.find(id)?))
    }

    fn set_gain(&self, id: &str, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        let range = self
            .find(id)?
            .controls
            .volume
            .ok_or_else(|| RefusalOwned::Unsupported { what: "the device has no gain stage".to_owned() })?;
        range.check(gain, channel)?;
        self.change(id, |state| {
            let volume = state.volume.get_or_insert_with(|| VolumeOwned {
                master: gain,
                scalar: scalar(&range, gain),
                channels: vec![gain; usize::from(range.channels.get())],
            });
            match channel {
                None => {
                    volume.master = gain;
                    volume.scalar = scalar(&range, gain);
                    volume.channels.iter_mut().for_each(|level| *level = gain);
                }
                Some(channel) => {
                    if let Some(level) = volume.channels.get_mut(usize::from(channel.get())) {
                        *level = gain;
                    }
                }
            }
        })
    }

    fn set_mute(&self, id: &str, mute: bool) -> Result<(), RefusalOwned> {
        if !self.find(id)?.controls.mute {
            return Err(RefusalOwned::Unsupported { what: "the device has no mute".to_owned() });
        }
        self.change(id, |state| state.mute = Some(mute))
    }

    fn watch(&self, id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
        self.find(id)?;
        let mut set = locked(&self.set);
        let number = set.next_watch;
        set.next_watch += 1;
        set.watches.push((number, id.to_owned(), Arc::new(tell)));
        Ok(Watching::new(FakeWatch { set: Arc::downgrade(&self.set), number }))
    }

    fn open(&self, id: &str, format: Format, period: Period) -> Result<FakeStream, RefusalOwned> {
        let e = self.find(id)?;
        format.check().map_err(|why| RefusalOwned::InvalidFormat { why: why.to_string() })?;
        self.usable(e, Mode::Exclusive)?;
        if !e.formats.contains(&format) {
            return Err(RefusalOwned::FormatRefused {
                asked: format,
                accepted: e.formats.clone(),
                held: e.state.same_device.iter().filter(|d| d.blocks(format.rate)).cloned().collect(),
            });
        }
        self.opened(e, Mode::Exclusive, format, period)
    }

    fn open_shared(&self, id: &str, period: Period) -> Result<FakeStream, RefusalOwned> {
        let e = self.find(id)?;
        self.usable(e, Mode::Shared)?;
        let away = {
            let mut set = locked(&self.set);
            let away = set.away > 0;
            set.away = set.away.saturating_sub(1);
            away
        };
        let shared = e.endpoint.shared().filter(|_| !away);
        let shared = shared.ok_or_else(|| RefusalOwned::Unsupported { what: "shared use of the endpoint".to_owned() })?;
        self.opened(e, Mode::Shared, shared.format, period)
    }
}

impl FakeInput {
    /// Refuses a stream in `mode` of an endpoint that is away, or that a stream in the other mode has.
    fn usable(&self, e: &FakeEndpoint, mode: Mode) -> Result<(), RefusalOwned> {
        if e.endpoint.presence != Presence::Active || self.state_of(e).presence != Presence::Active {
            return Err(RefusalOwned::EndpointGone);
        }
        if self.open_modes(&e.endpoint.id).iter().any(|open| *open != mode) {
            return Err(RefusalOwned::InUse);
        }
        Ok(())
    }

    /// The stream of `e` in `mode`, once its format was accepted.
    fn opened(&self, e: &FakeEndpoint, mode: Mode, format: Format, period: Period) -> Result<FakeStream, RefusalOwned> {
        if e.held {
            return Err(RefusalOwned::InUse);
        }
        let id = e.endpoint.id.as_str();
        let mut state = self.state_of(e);
        let period = match period {
            Period::Default => e.periods.default,
            Period::Minimum => e.periods.min,
            Period::Asked { period } if period < e.periods.min => {
                return Err(RefusalOwned::PeriodRefused { asked: period, min: e.periods.min });
            }
            Period::Asked { period } => period,
            Period::Unknown(_) => return Err(RefusalOwned::Unsupported { what: "a period of a newer wire revision".to_owned() }),
        };
        let told = Told { events: VecDeque::new(), gains: gains(&state), gone: false, mode };
        let told = Arc::new(Mutex::new(told));
        if mode == Mode::Exclusive {
            // the programs that had it lose their streams
            for session in &mut state.sessions {
                session.state = SessionState::Inactive;
            }
        }
        let mut set = locked(&self.set);
        set.keep(id, state);
        set.streams.push((id.to_owned(), Arc::downgrade(&told)));
        set.opens += 1;
        let gate = set.gate(id);
        drop(set);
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
                mode,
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
            told,
            pace: e.pace,
            gate,
            began: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opened,
    Running,
    Ended,
}

/// A stream of a [FakeInput]: one block per call, which waits only where its [FakePace] says so.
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
    told: Arc<Mutex<Told>>,
    pace: FakePace,
    gate: Arc<Gate>,
    /// When it started, for [FakePace::Real].
    began: Option<Instant>,
}

/// The gain each channel's samples are scaled by in `state`, in dB: none when muted to 0 dB or unset.
fn gains(state: &StateOwned) -> Vec<f32> {
    let Some(volume) = &state.volume else { return Vec::new() };
    if state.mute == Some(true) {
        return vec![f32::NEG_INFINITY; volume.channels.len().max(1)];
    }
    volume.channels.iter().map(|level| level.get()).collect()
}

/// Where `gain` stands on `range` as a slider shows it, from 0 to 1, linear in dB.
fn scalar(range: &VolumeRange, gain: Gain) -> Fixed<exact_units::units::Ratio, exact_units::prefix::One, f32> {
    let span = range.max.get() - range.min.get();
    let at = if span > 0.0 { (gain.get() - range.min.get()) / span } else { 1.0 };
    Fixed::try_new(at.clamp(0.0, 1.0)).expect("a ratio clamped to 0..=1 is finite")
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
            queued: Some(Count::new(0)),
        }
    }

    /// Waits at most `wait` for the next block's time; false when it has not come.
    fn due(&self, wait: Duration) -> bool {
        match self.pace {
            FakePace::Free => true,
            FakePace::Stepped => self.gate.pass(wait, &self.told),
            FakePace::Real => {
                let blocks = self.block.saturating_add(1);
                let at = Duration::from_nanos(blocks.saturating_mul(self.info.period.get()));
                let left = at.saturating_sub(self.began.map_or(Duration::ZERO, |began| began.elapsed()));
                std::thread::sleep(left.min(wait));
                left <= wait
            }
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
            let gains = locked(&self.told).gains.clone();
            scaled(fake_samples(format, self.position, frames), format, &gains)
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
        self.began = Some(Instant::now());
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

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        if self.phase == Phase::Running {
            let mut told = locked(&self.told);
            self.pending.extend(core::mem::take(&mut told.events));
            if told.gone {
                self.pending.push_back(EventOwned::Stopped { cause: StopCauseOwned::DeviceGone });
            }
        }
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
                queued: meta.queued,
            })));
        }
        match self.phase {
            Phase::Opened => Ok(None),
            Phase::Ended => Err(RefusalOwned::WrongState { what: "the stream has ended".to_owned() }),
            Phase::Running if !self.due(wait) => Ok(None),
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

/// `samples` in `format` scaled by each channel's gain in `gains` (dB), as a gain stage before the converter would;
/// unchanged for no gains or 0 dB.
fn scaled(mut samples: Vec<u8>, format: Format, gains: &[f32]) -> Vec<u8> {
    if gains.iter().all(|gain| *gain == 0.0) {
        return samples;
    }
    let bytes = format.sample_bytes();
    let channels = usize::from(format.channels.get()).max(1);
    for (i, sample) in samples.chunks_exact_mut(bytes).enumerate() {
        let gain = gains.get(i % channels).or(gains.last()).copied().unwrap_or(0.0);
        let factor = 10f64.powf(f64::from(gain) / 20.0);
        match (format.kind, bytes) {
            (SampleKind::Float, 4) => {
                let mut word = [0; 4];
                word.copy_from_slice(sample);
                let value = f64::from(f32::from_le_bytes(word)) * factor;
                sample.copy_from_slice(&(value as f32).to_le_bytes());
            }
            (SampleKind::Float, 8) => {
                let mut word = [0; 8];
                word.copy_from_slice(sample);
                sample.copy_from_slice(&(f64::from_le_bytes(word) * factor).to_le_bytes());
            }
            (SampleKind::Float, _) => {}
            _ => {
                let low = 8usize.saturating_sub(bytes);
                let mut word = [0; 8];
                if let Some(top) = word.get_mut(low..) {
                    top.copy_from_slice(sample);
                }
                let value = (i64::from_le_bytes(word) as f64 * factor) as i64;
                let step = 1i64 << (low * 8 + usize::from(format.container.get() - format.valid.get()));
                let kept = value - value.rem_euclid(step);
                if let Some(top) = kept.to_le_bytes().get(low..) {
                    sample.copy_from_slice(top);
                }
            }
        }
    }
    samples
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
