//! Made-up cameras for tests: no device, no real time unless asked, frames that carry their number, a known delay.
//!
//! The camera's light, stamps and arrivals lie on a clock of its own that starts at [FakeCamera::START]. A frame shows
//! the lamp as it was a [delay](FakeCamera::delayed) before the frame's stamp, so a test knows what a measurement of the
//! delay must find.

mod picture;

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use exact_units::units::Item;
use exact_units::{Bytes, Count, Index, Nanos};

pub use self::picture::{Reading, read_picture};
use crate::camera::{Access, CameraOwned, DriverOwned, HolderOwned, ListedOwned, ProbeOwned, UsbDevice, UsbId};
use crate::control::{ChoiceOwned, ControlKind, ControlLock, ControlOwned, ControlRangeOwned, ControlSettingOwned, ControlValueOwned};
use crate::follow::{Follow, Raw, Sink};
use crate::format::{
    Ask, Colour, ColourMatrix, ColourRange, ColourSpace, ColourTransfer, Format, FourCc, Interval, IntervalRange, OfferOwned, Side,
};
use crate::recorded::FrameMark;
use crate::refusal::RefusalOwned;
use crate::source::{CameraInput, CameraStream};
use crate::stream::{Captured, EventOwned, FRAME_MAX, StampClock, StampPoint, StopCauseOwned, StreamInfoOwned};

/// The number of the exposure control.
pub const EXPOSURE_ID: u32 = 0x009a_0902;

/// The number of the switch that lets the camera lower its rate in dim light.
pub const MAY_SLOW_ID: u32 = 0x009a_0903;

/// The number of the switch by which the camera picks the exposure itself.
const AUTO_EXPOSURE_ID: u32 = 0x009a_0901;

/// The number of the gain.
const GAIN_ID: u32 = 0x0098_0913;

/// The number of the mains frequency.
const POWER_LINE_ID: u32 = 0x0098_0918;

/// Buffers a fake camera fills in turn.
const BUFFERS: Count<Item, u32> = Count::new(4);

/// From a frame's stamp to its arrival.
const TRANSFER: Nanos<u64> = Nanos::new(5_000_000);

/// How much longer an interval gets in the dark.
const DARK_TIMES: u64 = 2;

/// Why a lock of the cameras cannot fail but after a panic.
const POISONED: &str = "a thread that used the fake cameras panicked";

/// What happens at one frame of a fake stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeStep {
    /// This many frames are lost before it.
    Lose(Count<Item, u32>),
    /// It ends after half its bytes.
    Cut,
    /// The driver marks it as damaged.
    Damage,
    /// It is longer than a frame may be.
    Huge,
    /// It and the frames after it, this many in all, find the program too slow and are dropped.
    Drop(Count<Item, u32>),
    /// The driver's count starts again at 0.
    CountAgain,
    /// Its stamp lies a second after its arrival.
    StampAhead,
    /// It has no stamp.
    NoStamp,
    /// Nothing comes for this long before it.
    Stall(Nanos<u64>),
    /// It gets dark before it.
    Darken,
    /// It gets bright before it.
    Brighten,
    /// The camera is unplugged before it.
    Unplug,
    /// The camera changes its picture's size before it.
    Reshape,
    /// A call of the driver fails before it, with this code.
    Fail(i32),
}

/// When a fake stream's frames come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FakePace {
    /// As fast as they are read.
    #[default]
    Free,
    /// As a camera's do.
    Real,
    /// When [FakeInput::release] lets them out.
    Stepped,
}

/// A made-up camera.
#[derive(Debug, Clone)]
pub struct FakeCamera {
    camera: CameraOwned,
    offers: Vec<OfferOwned>,
    controls: Vec<ControlOwned>,
    delay: Nanos<u64>,
    flashes: Vec<(Nanos<u64>, Nanos<u64>)>,
    script: Vec<(u64, FakeStep)>,
    pace: FakePace,
    access: Access,
    holder: Option<HolderOwned>,
    crowded: bool,
}

impl FakeCamera {
    /// The time a fake stream starts, on its own clock.
    pub const START: Nanos<u64> = Nanos::new(1_000_000_000_000);

    /// The id of [Self::webcam].
    pub const WEBCAM_ID: &'static str = "fake:webcam";

    /// A webcam: Motion JPEG up to 1920x1080 at 30 a second and raw YUYV at 640x480, 40 ms late.
    pub fn webcam() -> Self {
        Self {
            camera: CameraOwned {
                id: Self::WEBCAM_ID.to_owned(),
                name: "Fake webcam".to_owned(),
                usb: Some(UsbDevice { id: UsbId::new(0x1209, 0x0001), serial: None, path: None }),
                driver: Some(DriverOwned { name: "fake".to_owned(), version: "1".to_owned() }),
                bus: "fake-1".to_owned(),
            },
            offers: vec![
                offer(FourCc::MJPG, "Motion-JPEG", 1920, 1080, &[30, 15]),
                offer(FourCc::MJPG, "Motion-JPEG", 1280, 720, &[60, 30]),
                offer(FourCc::YUYV, "YUYV 4:2:2", 640, 480, &[30]),
            ],
            controls: controls(),
            delay: Nanos::new(40_000_000),
            flashes: Vec::new(),
            script: Vec::new(),
            pace: FakePace::Free,
            access: Access::Allowed,
            holder: None,
            crowded: false,
        }
    }

    /// The camera under another id and name.
    #[must_use]
    pub fn named(mut self, id: &str, name: &str) -> Self {
        id.clone_into(&mut self.camera.id);
        name.clone_into(&mut self.camera.name);
        self
    }

    /// The camera with its frames stamped `delay` after the light they show.
    #[must_use]
    pub const fn delayed(mut self, delay: Nanos<u64>) -> Self {
        self.delay = delay;
        self
    }

    /// The camera with its lamp on from `from` until `to`, on the fake clock.
    #[must_use]
    pub fn with_flash(mut self, from: Nanos<u64>, to: Nanos<u64>) -> Self {
        self.flashes.push((from, to));
        self
    }

    /// The camera with `step` at its stream's frame `frame`, 0 first, as handed over by the driver.
    #[must_use]
    pub fn with_step(mut self, frame: u64, step: FakeStep) -> Self {
        self.script.push((frame, step));
        self
    }

    /// The camera with its frames coming at `pace`.
    #[must_use]
    pub const fn paced(mut self, pace: FakePace) -> Self {
        self.pace = pace;
        self
    }

    /// The camera while program `name` has it.
    #[must_use]
    pub fn used_by(mut self, process: u32, name: &str) -> Self {
        self.holder = Some(HolderOwned { process, name: name.to_owned() });
        self
    }

    /// The camera, which this program may not open.
    #[must_use]
    pub const fn denied(mut self) -> Self {
        self.access = Access::Denied;
        self
    }

    /// The camera on a bus without room for its frames.
    #[must_use]
    pub const fn crowded(mut self) -> Self {
        self.crowded = true;
        self
    }
}

fn offer(pixels: FourCc, name: &str, width: u32, height: u32, rates: &[u32]) -> OfferOwned {
    let interval = |rate: &u32| Interval::new(1, *rate).map(|one| IntervalRange { min: one, max: one });
    OfferOwned {
        pixels,
        name: name.to_owned(),
        compressed: pixels.is_jpeg(),
        width: Side::one(Count::new(width)),
        height: Side::one(Count::new(height)),
        intervals: rates.iter().filter_map(interval).collect(),
    }
}

fn controls() -> Vec<ControlOwned> {
    let control = |id, kind, name: &str, setting: ControlSettingOwned, range, locked| ControlOwned {
        value: ControlValueOwned { id, kind, name: name.to_owned(), setting: setting.clone() },
        range,
        default: Some(setting),
        locked,
    };
    let hertz = |index, name: &str| ChoiceOwned { index, name: name.to_owned() };
    let on = ControlSettingOwned::Switch { on: true };
    vec![
        control(
            AUTO_EXPOSURE_ID,
            ControlKind::AutoExposure,
            "Auto exposure",
            on.clone(),
            ControlRangeOwned::Switch,
            None,
        ),
        control(
            EXPOSURE_ID,
            ControlKind::Exposure,
            "Exposure time",
            ControlSettingOwned::Time { time: Nanos::new(10_000_000) },
            ControlRangeOwned::Time {
                min: Nanos::new(100_000),
                max: Nanos::new(500_000_000),
                step: Nanos::new(100_000),
            },
            Some(ControlLock::Inactive),
        ),
        control(
            MAY_SLOW_ID,
            ControlKind::MaySlowDown,
            "Exposure, dynamic framerate",
            on,
            ControlRangeOwned::Switch,
            None,
        ),
        control(
            GAIN_ID,
            ControlKind::Gain,
            "Gain",
            ControlSettingOwned::Int { value: 16 },
            ControlRangeOwned::Int { min: 0, max: 255, step: 1 },
            None,
        ),
        control(
            POWER_LINE_ID,
            ControlKind::PowerLine,
            "Power line frequency",
            ControlSettingOwned::Choice { index: 1, name: "50 Hz".to_owned() },
            ControlRangeOwned::Choice {
                items: vec![hertz(0, "Disabled"), hertz(1, "50 Hz"), hertz(2, "60 Hz")],
            },
            None,
        ),
    ]
}

/// A fake camera and what happened to it.
struct Slot {
    made: FakeCamera,
    gone: bool,
    dark: bool,
    open: bool,
    told: Vec<EventOwned>,
    released: u64,
}

impl Slot {
    /// Whether the switch `id` is on.
    fn on(&self, id: u32) -> bool {
        let found = self.made.controls.iter().find(|control| control.value.id == id);
        found.is_some_and(|control| control.value.setting == ControlSettingOwned::Switch { on: true })
    }
}

struct Shared {
    slots: Mutex<Vec<Slot>>,
    changed: Condvar,
}

impl Shared {
    fn slots(&self) -> MutexGuard<'_, Vec<Slot>> {
        self.slots.lock().expect(POISONED)
    }
}

/// A [CameraInput] of made-up cameras. Its clones share them.
#[derive(Clone)]
pub struct FakeInput {
    shared: Arc<Shared>,
}

impl FakeInput {
    /// A backend of these cameras.
    pub fn new(cameras: impl IntoIterator<Item = FakeCamera>) -> Self {
        let slot = |made| Slot {
            made,
            gone: false,
            dark: false,
            open: false,
            told: Vec::new(),
            released: 0,
        };
        let slots = cameras.into_iter().map(slot).collect();
        Self {
            shared: Arc::new(Shared { slots: Mutex::new(slots), changed: Condvar::new() }),
        }
    }

    /// Changes camera `id` with `change`, then wakes its stream. Another id changes nothing.
    fn change(&self, id: &str, change: impl FnOnce(&mut Slot)) {
        if let Some(slot) = self.shared.slots().iter_mut().find(|slot| slot.made.camera.id == id) {
            change(slot);
        }
        self.shared.changed.notify_all();
    }

    /// Unplugs camera `id`: its stream ends with [StopCauseOwned::Unplugged], and it is listed no more.
    pub fn unplug(&self, id: &str) {
        self.change(id, |slot| slot.gone = true);
    }

    /// Plugs camera `id` in again.
    pub fn plug(&self, id: &str) {
        self.change(id, |slot| slot.gone = false);
    }

    /// Has program `holder` use camera `id` from now on, or nobody.
    pub fn set_holder(&self, id: &str, holder: Option<HolderOwned>) {
        self.change(id, |slot| slot.made.holder = holder);
    }

    /// Makes it dark or bright before camera `id`.
    pub fn set_dark(&self, id: &str, dark: bool) {
        self.change(id, |slot| slot.dark = dark);
    }

    /// Lets `frames` more frames of camera `id` out, whose pace is [FakePace::Stepped].
    pub fn release(&self, id: &str, frames: u64) {
        self.change(id, |slot| slot.released = slot.released.saturating_add(frames));
    }

    /// Whether a stream of camera `id` is open.
    pub fn is_open(&self, id: &str) -> bool {
        self.shared.slots().iter().any(|slot| slot.made.camera.id == id && slot.open)
    }

    /// Camera `id`, there and allowed.
    fn with<T>(&self, id: &str, ask: impl FnOnce(usize, &mut Slot) -> Result<T, RefusalOwned>) -> Result<T, RefusalOwned> {
        let mut slots = self.shared.slots();
        let found = slots.iter_mut().enumerate().find(|(_, slot)| slot.made.camera.id == id && !slot.gone);
        let (index, slot) = found.ok_or_else(|| RefusalOwned::NoSuchCamera { id: id.to_owned() })?;
        if slot.made.access == Access::Denied {
            return Err(RefusalOwned::Denied);
        }
        ask(index, slot)
    }
}

impl CameraInput for FakeInput {
    type Stream = FakeStream;

    fn backend(&self) -> &'static str {
        "fake"
    }

    fn cameras(&self) -> Result<Vec<ListedOwned>, RefusalOwned> {
        let listed = |slot: &Slot| ListedOwned {
            camera: slot.made.camera.clone(),
            access: slot.made.access,
            holders: slot.made.holder.iter().cloned().collect(),
        };
        Ok(self.shared.slots().iter().filter(|slot| !slot.gone).map(listed).collect())
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        self.with(id, |_, slot| {
            Ok(ProbeOwned {
                camera: slot.made.camera.clone(),
                backend: "fake".to_owned(),
                offers: slot.made.offers.clone(),
                controls: slot.made.controls.clone(),
                left_out: Vec::new(),
            })
        })
    }

    fn open(&self, id: &str, ask: Ask) -> Result<FakeStream, RefusalOwned> {
        let shared = Arc::clone(&self.shared);
        self.with(id, |index, slot| {
            if let Some(holder) = &slot.made.holder {
                return Err(RefusalOwned::Busy { holders: vec![holder.clone()] });
            }
            if slot.open {
                let own = HolderOwned { process: std::process::id(), name: String::new() };
                return Err(RefusalOwned::Busy { holders: vec![own] });
            }
            let Some(offer) = slot.made.offers.iter().find(|offer| offer.takes(&ask)) else {
                let offers = slot.made.offers.clone();
                return Err(RefusalOwned::FormatRefused { asked: ask, nearest: None, offers });
            };
            let format = format(&ask, offer);
            slot.open = true;
            slot.told.clear();
            slot.released = 0;
            let info = StreamInfoOwned {
                camera: id.to_owned(),
                backend: "fake".to_owned(),
                format,
                buffers: BUFFERS,
                clock: StampClock::Monotonic,
                point: StampPoint::FrameStart,
            };
            Ok(FakeStream {
                shared,
                index,
                info,
                controls: slot.made.controls.iter().map(|control| control.value.clone()).collect(),
                follow: Follow::new(format, slot.on(MAY_SLOW_ID)),
                out: Out::default(),
                lent: Vec::new(),
                run: Run::Opened,
                stamp: Nanos::new(FakeCamera::START.get()),
                handed: 0,
                sequence: 0,
                shown: 0,
            })
        })
    }

    fn set_control(&self, id: &str, control: u32, setting: &ControlSettingOwned) -> Result<ControlValueOwned, RefusalOwned> {
        let set = self.with(id, |_, slot| {
            let refused = |why| RefusalOwned::ControlRefused { id: control, why };
            let found = slot.made.controls.iter_mut().find(|has| has.value.id == control);
            let has = found.ok_or_else(|| refused("the camera has no such control".to_owned()))?;
            has.check(setting).map_err(refused)?;
            has.value.setting = setting.clone();
            let value = has.value.clone();
            if control == AUTO_EXPOSURE_ID {
                let locked = slot.on(AUTO_EXPOSURE_ID).then_some(ControlLock::Inactive);
                slot.made
                    .controls
                    .iter_mut()
                    .filter(|has| has.value.id == EXPOSURE_ID)
                    .for_each(|has| has.locked = locked);
            }
            if slot.open {
                slot.told.push(EventOwned::ControlChanged { value: value.clone() });
            }
            Ok(value)
        });
        self.shared.changed.notify_all();
        set
    }
}

/// The format a stream asked for `ask` of `offer` runs at.
fn format(ask: &Ask, offer: &OfferOwned) -> Format {
    let raw = !ask.pixels.is_jpeg();
    Format {
        pixels: ask.pixels,
        width: ask.width,
        height: ask.height,
        interval: ask.interval.or_else(|| offer.intervals.first().map(|first| first.min)),
        stride: raw.then(|| Bytes::new(ask.width.get().saturating_mul(2))),
        colour: Colour {
            space: ColourSpace::Srgb,
            matrix: ColourMatrix::Bt601,
            range: if raw { ColourRange::Limited } else { ColourRange::Full },
            transfer: ColourTransfer::Srgb,
        },
    }
}

/// What a fake stream has ready.
#[derive(Default)]
struct Out {
    ready: VecDeque<Ready>,
}

enum Ready {
    Frame(FrameMark, Vec<u8>),
    Event(EventOwned),
}

impl Sink for Out {
    fn frame(&mut self, mark: FrameMark, bytes: &[u8]) {
        self.ready.push_back(Ready::Frame(mark, bytes.to_vec()));
    }

    fn event(&mut self, event: EventOwned) {
        self.ready.push_back(Ready::Event(event));
    }
}

/// How far a fake stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Opened,
    Running(Instant),
    Stopping,
    Ended,
}

/// An open made-up camera.
pub struct FakeStream {
    shared: Arc<Shared>,
    index: usize,
    info: StreamInfoOwned,
    controls: Vec<ControlValueOwned>,
    follow: Follow,
    out: Out,
    lent: Vec<u8>,
    run: Run,
    /// The stamp of the last frame.
    stamp: Nanos<u64>,
    /// Frames the driver handed over.
    handed: u64,
    /// The driver's number of the next frame.
    sequence: u32,
    /// Frames the camera made, which its pictures count.
    shown: u32,
}

/// What a script makes of one frame.
#[derive(Default)]
struct Made {
    cut: bool,
    damaged: bool,
    huge: bool,
    ahead: bool,
    unstamped: bool,
    drop: u32,
}

impl FakeStream {
    fn stop_for(&mut self, cause: StopCauseOwned) {
        self.out.event(EventOwned::Stopped { cause });
        self.run = Run::Stopping;
    }

    /// The camera's frame after the last one: how long it takes in this light, and what it shows.
    fn advance(&mut self, slot: &Slot) {
        let interval = self.info.format.interval.map_or(0, |interval| interval.nanos().get());
        let times = if slot.dark && slot.on(MAY_SLOW_ID) { DARK_TIMES } else { 1 };
        self.stamp = Nanos::new(self.stamp.get().saturating_add(interval.saturating_mul(times)));
        self.shown = self.shown.wrapping_add(1);
    }

    /// Hands over one frame of the script, or ends the stream.
    fn hand_over(&mut self, slot: &mut Slot) {
        let steps: Vec<FakeStep> = slot.made.script.iter().filter(|(at, _)| *at == self.handed).map(|(_, step)| *step).collect();
        let mut made = Made::default();
        for step in steps {
            match step {
                FakeStep::Lose(frames) => {
                    self.sequence = self.sequence.wrapping_add(frames.get());
                    (0..frames.get()).for_each(|_| self.advance(slot));
                }
                FakeStep::Cut => made.cut = true,
                FakeStep::Damage => made.damaged = true,
                FakeStep::Huge => made.huge = true,
                FakeStep::Drop(frames) => made.drop = frames.get(),
                FakeStep::CountAgain => self.sequence = 0,
                FakeStep::StampAhead => made.ahead = true,
                FakeStep::NoStamp => made.unstamped = true,
                FakeStep::Stall(waited) => {
                    self.stamp = Nanos::new(self.stamp.get().saturating_add(waited.get()));
                    self.out.event(EventOwned::Stalled { waited });
                }
                FakeStep::Darken => slot.dark = true,
                FakeStep::Brighten => slot.dark = false,
                FakeStep::Unplug => {
                    slot.gone = true;
                    return self.stop_for(StopCauseOwned::Unplugged);
                }
                FakeStep::Reshape => return self.stop_for(StopCauseOwned::FormatChanged),
                FakeStep::Fail(code) => return self.stop_for(StopCauseOwned::Failed { call: "a fake call".to_owned(), code }),
            }
        }
        if made.drop > 0 {
            // followed as any frame is, then no room for them: only their count reaches the reader
            let mut dropped = Out::default();
            for _ in 0..made.drop {
                self.frame(slot, &Made::default(), &mut dropped);
            }
            let first = dropped.ready.iter().find_map(|ready| match ready {
                Ready::Frame(mark, _) => Some(mark.number),
                Ready::Event(_) => None,
            });
            if let Some(at) = first {
                self.out.event(EventOwned::Dropped { at, frames: Count::new(u64::from(made.drop)) });
            }
            return;
        }
        let mut out = std::mem::take(&mut self.out);
        self.frame(slot, &made, &mut out);
        self.out = out;
    }

    /// Makes one frame and follows it into `out`.
    fn frame(&mut self, slot: &Slot, made: &Made, out: &mut Out) {
        let light = self.stamp.get().saturating_sub(slot.made.delay.get());
        let lit = slot.made.flashes.iter().any(|(from, to)| (from.get()..to.get()).contains(&light));
        let mut bytes = picture::picture(Reading { counter: Index::new(self.shown), lit }, &self.info.format);
        if made.cut {
            bytes.truncate(bytes.len() / 2);
        }
        let arrival = Nanos::new(self.stamp.get().saturating_add(TRANSFER.get()));
        let ahead = Nanos::new(arrival.get().saturating_add(1_000_000_000));
        let told = if made.huge {
            u64::from(FRAME_MAX.get()) + 1
        } else {
            bytes.len() as u64
        };
        let raw = Raw {
            sequence: self.sequence,
            stamp: (!made.unstamped).then_some(if made.ahead { ahead } else { self.stamp }),
            arrival,
            damaged: made.damaged,
            told: Bytes::new(told),
            bytes: &bytes,
        };
        self.follow.set_may_slow(slot.on(MAY_SLOW_ID));
        self.follow.take(&raw, out);
        self.sequence = self.sequence.wrapping_add(1);
        self.handed += 1;
        self.advance(slot);
    }

    /// How long until the next frame is due, at the camera's pace.
    fn due(&self, slot: &Slot, started: Instant) -> Duration {
        match slot.made.pace {
            FakePace::Free => Duration::ZERO,
            FakePace::Stepped if slot.released > 0 => Duration::ZERO,
            FakePace::Stepped => Duration::MAX,
            FakePace::Real => {
                let since = self.stamp.get().saturating_sub(FakeCamera::START.get());
                Duration::from_nanos(since).saturating_sub(started.elapsed())
            }
        }
    }

    /// Makes something ready, waiting at most `wait`.
    fn make_ready(&mut self, wait: Duration) {
        let shared = Arc::clone(&self.shared);
        let asked = Instant::now();
        let mut slots = shared.slots();
        while self.out.ready.is_empty() {
            let Run::Running(started) = self.run else { return };
            let Some(slot) = slots.get_mut(self.index) else { return };
            slot.told.drain(..).for_each(|event| self.out.event(event));
            if slot.gone {
                return self.stop_for(StopCauseOwned::Unplugged);
            }
            if !self.out.ready.is_empty() {
                return;
            }
            let due = self.due(slot, started);
            if due.is_zero() {
                slot.released = slot.released.saturating_sub(1);
                self.hand_over(slot);
                continue;
            }
            let left = due.min(wait.saturating_sub(asked.elapsed()));
            if left.is_zero() {
                return;
            }
            slots = shared.changed.wait_timeout(slots, left).expect(POISONED).0;
        }
    }
}

impl CameraStream for FakeStream {
    fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    fn controls(&self) -> &[ControlValueOwned] {
        &self.controls
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        if self.run != Run::Opened {
            return Err(RefusalOwned::WrongState { what: "the stream ran already".to_owned() });
        }
        if self.shared.slots().get(self.index).is_some_and(|slot| slot.made.crowded) {
            return Err(RefusalOwned::NoBandwidth);
        }
        self.run = Run::Running(Instant::now());
        self.out.event(EventOwned::Started { at: FakeCamera::START });
        Ok(())
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        if matches!(self.run, Run::Opened | Run::Running(_)) {
            self.stop_for(StopCauseOwned::Caller);
        }
        Ok(())
    }

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        if self.run == Run::Ended {
            return Err(RefusalOwned::WrongState {
                what: "the stream stopped and its last event was delivered".to_owned(),
            });
        }
        self.make_ready(wait);
        Ok(match self.out.ready.pop_front() {
            None => None,
            Some(Ready::Event(event)) => {
                if matches!(event, EventOwned::Stopped { .. }) {
                    self.run = Run::Ended;
                }
                Some(Captured::Event(event))
            }
            Some(Ready::Frame(mark, bytes)) => {
                self.lent = bytes;
                Some(Captured::Frame { mark, bytes: &self.lent })
            }
        })
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        if let Some(slot) = self.shared.slots().get_mut(self.index) {
            slot.open = false;
        }
    }
}
