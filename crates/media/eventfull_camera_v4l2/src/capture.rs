//! The capture loop: a driver's frames and events into a sink until the stream ends, over any [Frames].

use std::time::Duration;

use eventfull_camera_in::follow::{Follow, Raw, Sink};
use eventfull_camera_in::{ControlKind, ControlOwned, ControlSettingOwned, EventOwned, Format, StampClock, StampPoint, StopCauseOwned};
use exact_units::{Bytes, Nanos};

use crate::controls::changed;
use crate::driver::{Calls, Errno, Frames, Took};
use crate::reply::{BufferReply, EventReply, Topic, subscribe};

/// The first wait without a frame that is told as a stall; each next one of the same stall is twice as long.
const STALL: Duration = Duration::from_secs(1);

/// The longest a stall goes untold again.
const STALL_MAX: Duration = Duration::from_secs(60);

/// Most events taken from the driver before the next frame is looked for.
const EVENTS_AT_ONCE_MAX: u32 = 64;

/// Most waits in a row that say something is ready where nothing is.
const EMPTY_WAKES_MAX: u32 = 1000;

/// `V4L2_BUF_FLAG_ERROR`: the driver doubts the frame's bytes.
const DAMAGED: u32 = 0x40;
/// `V4L2_BUF_FLAG_TIMESTAMP_MASK`: the clock of a buffer's time.
const CLOCK_BITS: u32 = 0xe000;
/// `V4L2_BUF_FLAG_TIMESTAMP_MONOTONIC`.
const MONOTONIC: u32 = 0x2000;
/// `V4L2_BUF_FLAG_TSTAMP_SRC_MASK`: the moment of it.
const POINT_BITS: u32 = 0x7_0000;
/// `V4L2_BUF_FLAG_TSTAMP_SRC_EOF`.
const FRAME_END: u32 = 0;
/// `V4L2_BUF_FLAG_TSTAMP_SRC_SOE`.
const FRAME_START: u32 = 0x1_0000;

/// What the times of a queue's buffers mean, from the `struct v4l2_buffer` of any of them.
pub fn stamps(buffer: &[u8]) -> (StampClock, StampPoint) {
    let flags = BufferReply::read(buffer).flags;
    if flags & CLOCK_BITS != MONOTONIC {
        return (StampClock::Unstated, StampPoint::Unstated);
    }
    let point = match flags & POINT_BITS {
        FRAME_END => StampPoint::FrameEnd,
        FRAME_START => StampPoint::FrameStart,
        _ => StampPoint::Unstated,
    };
    (StampClock::Monotonic, point)
}

/// Asks to be told when the picture's size or one of `controls` changes. A driver without such events tells none.
///
/// # Errors
///
/// The camera is gone.
pub fn listen(driver: &impl Calls, controls: &[ControlOwned]) -> Result<(), Errno> {
    let topics = controls.iter().map(|control| Topic::Control(control.value.id)).chain([Topic::Source]);
    for topic in topics {
        match subscribe(driver, topic) {
            Err(errno) if errno.is_gone() => return Err(errno),
            // refused: a driver without this event
            _ => {}
        }
    }
    Ok(())
}

/// The time of a buffer; `None` for the zero time of a frame not stamped, and for one that cannot be.
fn stamp(buffer: &BufferReply) -> Option<Nanos<u64>> {
    if buffer.flags & CLOCK_BITS != MONOTONIC || !(0..1_000_000).contains(&buffer.micros.get()) {
        return None;
    }
    let seconds = u64::try_from(buffer.seconds.get()).ok()?.checked_mul(1_000_000_000)?;
    let nanos = seconds.checked_add(u64::try_from(buffer.micros.get()).ok()? * 1000)?;
    (nanos > 0).then_some(Nanos::new(nanos))
}

/// Whether `controls` let the camera lower its rate.
fn may_slow(controls: &[ControlOwned]) -> bool {
    let on = ControlSettingOwned::Switch { on: true };
    controls
        .iter()
        .any(|control| control.value.kind == ControlKind::MaySlowDown && control.value.setting == on)
}

/// Moves the frames and events of `driver`, which streams `format`, into `sink` until the stream ends; the last event is
/// why.
pub fn capture<D: Frames>(driver: &mut D, format: Format, controls: Vec<ControlOwned>, sink: &mut impl Sink) {
    let follow = Follow::new(format, may_slow(&controls));
    let mut capture = Capture {
        driver,
        follow,
        controls,
        stall: STALL,
        waited: Duration::ZERO,
        empty: 0,
    };
    let cause = loop {
        if let Err(cause) = capture.turn(sink) {
            break cause;
        }
    };
    sink.event(EventOwned::Stopped { cause });
}

struct Capture<'d, D> {
    driver: &'d mut D,
    follow: Follow,
    controls: Vec<ControlOwned>,
    /// How long a wait without a frame is told next.
    stall: Duration,
    /// Since the last frame.
    waited: Duration,
    empty: u32,
}

/// Why a stream stops when `call` fails.
fn failed(call: &str, errno: Errno) -> StopCauseOwned {
    if errno.is_gone() {
        StopCauseOwned::Unplugged
    } else {
        StopCauseOwned::Failed { call: call.to_owned(), code: errno.0 }
    }
}

impl<D: Frames> Capture<'_, D> {
    /// Waits once and takes what is ready; an error is why the stream stops.
    fn turn(&mut self, sink: &mut impl Sink) -> Result<(), StopCauseOwned> {
        let left = self.stall.saturating_sub(self.waited);
        let since = self.driver.now();
        let ready = self.driver.wait(left).map_err(|errno| failed("poll", errno))?;
        if ready.woken {
            return Err(StopCauseOwned::Caller);
        }
        if ready.event {
            self.events(sink)?;
        }
        // an error of the wait has its reason in the next call
        let took = (ready.frame || ready.error) && self.frame(sink)?;
        if took {
            (self.stall, self.waited, self.empty) = (STALL, Duration::ZERO, 0);
            return Ok(());
        }
        if ready.frame || ready.event || ready.error {
            self.empty += 1;
            if self.empty > EMPTY_WAKES_MAX {
                return Err(StopCauseOwned::Failed { call: "poll".to_owned(), code: 0 });
            }
        }
        let now = self.driver.now();
        self.waited += Duration::from_nanos(now.get().saturating_sub(since.get()));
        if self.waited >= self.stall {
            let waited = u64::try_from(self.waited.as_nanos()).unwrap_or(u64::MAX);
            sink.event(EventOwned::Stalled { waited: Nanos::new(waited) });
            self.stall = self.waited + self.stall.min(STALL_MAX);
        }
        Ok(())
    }

    /// Takes a frame; false when none was there.
    fn frame(&mut self, sink: &mut impl Sink) -> Result<bool, StopCauseOwned> {
        let arrival = self.driver.now();
        let follow = &mut self.follow;
        let took = self.driver.take(&mut |reply, buffer| {
            let reply = BufferReply::read(reply);
            // a length past the buffer leaves the whole of it, shorter than told, which is refused
            let used = usize::try_from(reply.used).ok().and_then(|used| buffer.get(..used));
            let raw = Raw {
                sequence: reply.sequence,
                stamp: stamp(&reply),
                arrival,
                damaged: reply.flags & DAMAGED != 0,
                told: Bytes::new(reply.used.into()),
                bytes: used.unwrap_or(buffer),
            };
            follow.take(&raw, sink);
        });
        match took.map_err(|errno| failed("VIDIOC_DQBUF", errno))? {
            Took::Frame => Ok(true),
            Took::Nothing => Ok(false),
            Took::Strange(_) => Err(StopCauseOwned::Failed { call: "VIDIOC_DQBUF".to_owned(), code: 0 }),
            Took::Kept(errno) => Err(failed("VIDIOC_QBUF", errno)),
        }
    }

    /// Takes the events that wait.
    fn events(&mut self, sink: &mut impl Sink) -> Result<(), StopCauseOwned> {
        for _ in 0..EVENTS_AT_ONCE_MAX {
            match EventReply::next(&*self.driver).map_err(|errno| failed("VIDIOC_DQEVENT", errno))? {
                None => return Ok(()),
                Some(EventReply::Source) => return Err(StopCauseOwned::FormatChanged),
                Some(EventReply::Control { id, value }) => {
                    let Some(known) = self.controls.iter_mut().find(|known| known.value.id == id) else {
                        continue;
                    };
                    if let Some(value) = changed(known, value) {
                        known.value = value.clone();
                        self.follow.set_may_slow(may_slow(&self.controls));
                        sink.event(EventOwned::ControlChanged { value });
                    }
                }
                Some(EventReply::Other) => {}
            }
        }
        Ok(())
    }
}
