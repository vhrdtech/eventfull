//! What an open camera delivers: frames as they came, and events in order with them.

use exact_units::units::{Frame, Item};
use exact_units::{Bytes, Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::control::{ControlValue, ControlValueOwned};
use crate::format::{Format, Interval};
use crate::recorded::FrameMark;

/// Most bytes of one frame: a longer one is refused and counted ([Event::Refused]).
pub const FRAME_MAX: Bytes<u32> = Bytes::new(32 << 20);

/// A stream as opened: the format the driver set, and what its frames' times mean.
///
/// A stream has one format from its first frame to its last. A camera that changes its size or pixels ends the stream
/// ([StopCause::FormatChanged]); going on is another stream, and another run of a recording.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct StreamInfo<'i> {
    /// The camera's id: private data, as [crate::Camera::id].
    pub camera: &'i str,
    /// The backend.
    pub backend: &'i str,
    /// The format, as the driver set it.
    pub format: Format,
    /// Buffers the driver fills in turn: how many frames the program may fall behind before the driver loses one.
    pub buffers: Count<Item, u32>,
    /// The clock of [FrameMark::driver_time].
    pub clock: StampClock,
    /// Which moment of a frame its driver's time is.
    pub point: StampPoint,
}

/// The clock a driver stamps its frames by.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum StampClock {
    /// The PC's monotonic clock, the one of [FrameMark::arrival].
    Monotonic,
    /// The driver does not say, so its times are not taken.
    Unstated,
    /// The driver stamps no frames; there is the arrival alone.
    Arrival,
}

/// Which moment of a frame a driver's time is. The light was seen earlier in either case, by the camera's delay.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum StampPoint {
    /// Its first bytes came. Drivers call this the start of the exposure, which it is not.
    FrameStart,
    /// Its last bytes came.
    FrameEnd,
    /// The driver does not say.
    Unstated,
}

/// What is known to be wrong with a frame; every flag is kept with it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default))]
pub struct FrameFlags {
    /// The driver marked the frame as damaged.
    pub damaged: bool,
    /// The frame ends early: a JPEG without its end, a raw picture with rows missing.
    pub cut: bool,
    /// The driver's time was refused, as it lay after the arrival, long before it, or not after the frame before:
    /// [FrameMark::driver_time] is `None` for that reason.
    pub time_refused: bool,
}

/// Something that happened to a stream, in order with its frames.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Event<'i> {
    /// The camera started.
    Started {
        /// The monotonic time just before it was told to start.
        at: Nanos<u64>,
    },
    /// The driver counted frames that never came: lost on the bus or in the driver, before the frame `at`.
    Lost {
        /// The number of the first frame after the gap.
        at: Index<Frame, u64>,
        /// Frames lost; `None` when the driver's numbers do not tell (a jump back, or one too far to be true).
        frames: Option<Count<Frame, u64>>,
    },
    /// The program could not keep up: frames that came found no room and were dropped.
    Dropped {
        /// The number of the first frame dropped.
        at: Index<Frame, u64>,
        /// Frames dropped.
        frames: Count<Frame, u64>,
    },
    /// A frame longer than [FRAME_MAX], or than the buffer it came in, was refused.
    Refused {
        /// Its number.
        at: Index<Frame, u64>,
        /// Its length, as the driver told it.
        bytes: Bytes<u64>,
    },
    /// A control was set, by this program, another one or the camera itself.
    ControlChanged {
        /// The control and its setting now.
        value: ControlValue<'i>,
    },
    /// Frames come at another rate than before: slower or faster than the format's interval, or as it says again.
    RateChanged {
        /// The format's interval.
        asked: Interval,
        /// The interval measured, over the last frames.
        measured: Interval,
        /// Whether dim light explains it: the camera may lengthen its exposure over the interval, and does.
        dark: bool,
    },
    /// No frame came for a while, the stream still running.
    Stalled {
        /// How long nothing came.
        waited: Nanos<u64>,
    },
    /// Events the host had no room for, and dropped.
    EventsLost {
        /// How many.
        count: Count<Item, u64>,
    },
    /// The stream stopped; nothing follows.
    Stopped {
        /// Why.
        cause: StopCause<'i>,
    },
}

/// Why a stream stopped.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum StopCause<'i> {
    /// The caller stopped it.
    Caller,
    /// The camera went away: unplugged, or its driver removed.
    Unplugged,
    /// The camera changed its size or pixels.
    FormatChanged,
    /// A call of the backend failed.
    Failed {
        /// The call.
        call: &'i str,
        /// The system's code; 0 for an answer that cannot be.
        code: i32,
    },
}

/// One thing a stream delivers: a frame, which borrows the stream until the next call, or an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Captured<'a> {
    /// A frame.
    Frame {
        /// All that is known of it besides its bytes.
        mark: FrameMark,
        /// Its bytes, as the camera sent them.
        bytes: &'a [u8],
    },
    /// An event.
    Event(EventOwned),
}
