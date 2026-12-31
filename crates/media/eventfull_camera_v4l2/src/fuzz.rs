//! The body of the fuzz target `camera-replies`: a driver whose every answer is made of any bytes, asked, set and
//! captured from. Nothing may panic, and what comes of it stays within its limits.

use std::cell::RefCell;
use std::time::Duration;

use eventfull_camera_in::follow::Sink;
use eventfull_camera_in::{Ask, CameraOwned, ControlSettingOwned, EventOwned, FRAME_MAX, FourCc, FrameMark, SIDE_MAX};
use eventfull_v4l2_sys::{Call, Ready};
use exact_units::Nanos;

use crate::capture::{capture, stamps};
use crate::controls::{CONTROLS_MAX, set_control};
use crate::driver::{Calls, Errno, Frames, Took};
use crate::offers::OFFERS_MAX;
use crate::open::{probe, set};

/// What came of the bytes, by reading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    /// The sizes the camera offers; `None` when it was refused.
    pub offers: Option<usize>,
    /// The controls it has.
    pub controls: usize,
    /// Whether a format was set.
    pub set: bool,
    /// Frames captured.
    pub frames: usize,
    /// Events told.
    pub events: usize,
}

/// A driver that answers with the bytes it is given, one call after the other. At their end it is gone.
struct Made<'a> {
    left: RefCell<&'a [u8]>,
    now: u64,
}

impl<'a> Made<'a> {
    /// The next `count` bytes; fewer at the end, none after it.
    fn some(&self, count: usize) -> &'a [u8] {
        let left = *self.left.borrow();
        let (some, rest) = left.split_at(count.min(left.len()));
        *self.left.borrow_mut() = rest;
        some
    }

    fn byte(&self) -> Option<u8> {
        self.some(1).first().copied()
    }
}

/// Each answer starts with a byte: from 0xf0 on it is a code, below that a count of 4-byte fields that follow, each with
/// its place before it. What is not written stays as asked, as a driver leaves it.
impl Calls for Made<'_> {
    fn call(&self, _: Call, bytes: &mut [u8]) -> Result<(), Errno> {
        let head = self.byte().ok_or(Errno::NODEV)?;
        if head >= 0xf0 {
            let codes = [
                Errno::INVAL,
                Errno::NOTTY,
                Errno::NOENT,
                Errno::BUSY,
                Errno::ACCES,
                Errno::RANGE,
                Errno(5),
                Errno::NOSPC,
            ];
            return Err(codes.get(usize::from(head - 0xf0) % codes.len()).copied().unwrap_or(Errno::INVAL));
        }
        for _ in 0..head % 16 {
            let place = usize::from(self.byte().unwrap_or(0)) * 4;
            let field = self.some(4);
            if let Some(to) = bytes.get_mut(place..place + field.len()) {
                to.copy_from_slice(field);
            }
        }
        Ok(())
    }
}

impl Frames for Made<'_> {
    fn wait(&mut self, wait: Duration) -> Result<Ready, Errno> {
        let Some(byte) = self.byte() else {
            return Ok(Ready { woken: true, ..Ready::default() });
        };
        self.now = self.now.saturating_add(u64::try_from(wait.as_nanos()).unwrap_or(0) / 8 * u64::from(byte >> 4));
        Ok(Ready {
            frame: byte & 1 != 0,
            event: byte & 2 != 0,
            error: byte & 4 != 0,
            woken: false,
        })
    }

    fn take(&mut self, seen: &mut dyn FnMut(&[u8], &[u8])) -> Result<Took, Errno> {
        let mut reply = [0; 88];
        match self.byte() {
            None => return Err(Errno::NODEV),
            Some(0xff) => return Ok(Took::Nothing),
            Some(0xfe) => return Ok(Took::Strange(7)),
            Some(_) => self.call(Call::NextEvent, &mut reply)?,
        }
        let count = self.byte().unwrap_or(0);
        seen(&reply, self.some(count.into()));
        Ok(Took::Frame)
    }

    fn now(&self) -> Nanos<u64> {
        Nanos::new(self.now)
    }
}

#[derive(Default)]
struct Count {
    frames: usize,
    events: usize,
    last: Option<EventOwned>,
    number: Option<u64>,
}

impl Sink for Count {
    fn frame(&mut self, mark: FrameMark, bytes: &[u8]) {
        assert_eq!(mark.bytes.get() as usize, bytes.len(), "a mark tells the length of its frame");
        assert!(self.number.is_none_or(|before| before < mark.number.get()), "numbers go up");
        self.number = Some(mark.number.get());
        self.frames += 1;
    }

    fn event(&mut self, event: EventOwned) {
        self.events += 1;
        self.last = Some(event);
    }
}

/// Asks, sets and captures from a driver whose answers are `input`.
///
/// # Panics
///
/// When something is past its limit, or a stream ends without saying why.
pub fn replies(input: &[u8]) -> Seen {
    let mut driver = Made { left: RefCell::new(input), now: 1_000_000_000 };
    let mut seen = Seen::default();
    let camera = CameraOwned {
        id: String::new(),
        name: String::new(),
        usb: None,
        driver: None,
        bus: String::new(),
    };
    let mut ask = Ask::new(FourCc::MJPG, 640, 480, 30);
    if let Ok(probe) = probe(&driver, camera) {
        assert!(probe.offers.len() <= OFFERS_MAX.get() as usize, "{} sizes", probe.offers.len());
        assert!(probe.controls.len() <= CONTROLS_MAX.get() as usize, "{} controls", probe.controls.len());
        for offer in &probe.offers {
            assert!(offer.width.max <= SIDE_MAX, "{offer:?}");
            assert!(offer.height.max <= SIDE_MAX, "{offer:?}");
        }
        if let Some(offer) = probe.offers.first() {
            let interval = offer.intervals.first().map(|first| first.min);
            ask = Ask {
                pixels: offer.pixels,
                width: offer.width.max,
                height: offer.height.max,
                interval,
            };
        }
        if let Some(control) = probe.controls.first() {
            // refused or set: neither may panic
            drop(set_control(&driver, control.value.id, &control.value.setting));
        }
        drop(set_control(&driver, 1, &ControlSettingOwned::Switch { on: true }));
        (seen.offers, seen.controls) = (Some(probe.offers.len()), probe.controls.len());
    }
    let Ok(set) = set(&driver, ask) else { return seen };
    assert!(ask.met_by(&set.format), "{} is not {ask}", set.format);
    assert!(set.format.stride.is_none_or(|stride| stride <= FRAME_MAX), "{:?}", set.format);
    seen.set = true;
    stamps(input);
    let mut count = Count::default();
    capture(&mut driver, set.format, set.controls, &mut count);
    assert!(matches!(count.last, Some(EventOwned::Stopped { .. })), "a stream ends with why: {:?}", count.last);
    (seen.frames, seen.events) = (count.frames, count.events);
    seen
}
