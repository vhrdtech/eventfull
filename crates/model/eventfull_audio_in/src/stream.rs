//! What a capture stream delivers: blocks of samples with their device position, and events.

use exact_units::units::{Frame, Item};
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::endpoint::{Volume, VolumeOwned};
use crate::format::Format;
use crate::mode::Mode;

/// Samples as the device delivered them in one buffer, with where they sit on the device's clock.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Block<'i> {
    /// The device position of the block as the device reported it: of its first frame, in frames since the stream
    /// started, unless [Event::StartOffset] says the device counts one block further.
    pub position: Index<Frame, u64>,
    /// Frames in the block.
    pub frames: Count<Frame, u32>,
    /// The performance-counter time of the frame at `position`, as the device reported it; see
    /// [BlockFlags::timestamp_error].
    pub host_time: Nanos<u64>,
    /// The performance-counter time when the host had read the block.
    pub read_time: Nanos<u64>,
    /// What the device said about the buffer.
    pub flags: BlockFlags,
    /// The frames, interleaved, in the stream's format; zeros where the device flagged the buffer silent.
    pub samples: RefVec<'i, u8>,
    /// Frames still waiting in the device's buffer as the block was read; `None` when the backend does not tell.
    #[default = None]
    #[since = "w2.1"]
    pub queued: Option<Count<Frame, u32>>,
}

/// What a device said about one buffer; every flag is kept.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default))]
pub struct BlockFlags {
    /// The device lost data before this buffer.
    pub discontinuity: bool,
    /// The device marked the buffer silent; its samples are zeros.
    pub silent: bool,
    /// The device could not timestamp the buffer; its host time is not to be trusted.
    pub timestamp_error: bool,
}

/// Something that happened to a stream, in order with its blocks.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Event<'i> {
    /// The stream started.
    Started {
        /// The performance-counter time just before the device was told to start.
        at: Nanos<u64>,
    },
    /// The device reports each block's position and host time at the block's end, so its first block, which holds the
    /// first frames captured, stands at `frames` instead of 0; nothing is missing.
    ///
    /// A position and its host time still belong together: the frame captured at a block's host time is the one after
    /// the block. A block's first frame is `position - frames` frames into the stream.
    StartOffset {
        /// Frames from a block's first frame to its position: the first block's length.
        frames: Count<Frame, u64>,
    },
    /// Frames are missing before the block at `at`.
    Discontinuity {
        /// The device position of the first frame after the gap.
        at: Index<Frame, u64>,
        /// Frames lost, from the device positions; `None` when the positions do not tell (a jump back).
        lost: Option<Count<Frame, u64>>,
        /// Whether the device flagged it, besides the positions.
        flagged: bool,
    },
    /// The host could not keep up: frames read from the device found no room and were dropped.
    Overrun {
        /// The device position of the first frame dropped.
        at: Index<Frame, u64>,
        /// Frames dropped.
        frames: Count<Frame, u64>,
    },
    /// The device delivered nothing for a while, the stream still running.
    Stalled {
        /// How long nothing came.
        waited: Nanos<u64>,
    },
    /// The device's gain stage or mute changed.
    StateChanged {
        /// Its levels now.
        volume: Volume<'i>,
        /// Whether it is muted now.
        mute: bool,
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
    /// Samples of the block at `at` carry set bits below their valid ones, in the container's padding: a recording
    /// that stores the valid bits alone leaves them out, so the bytes it rebuilds differ from the device's there.
    Padding {
        /// The device position of the block.
        at: Index<Frame, u64>,
        /// Its samples with a padding bit set.
        samples: Count<Item, u64>,
    },
}

/// Why a stream stopped.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum StopCause<'i> {
    /// The caller stopped it.
    Caller,
    /// The device went away (unplugged, disabled, its driver removed).
    DeviceGone,
    /// The system took the stream away (a format change, another program, the audio service restarting).
    Invalidated {
        /// The backend's code.
        code: i32,
    },
    /// A call of the backend failed.
    Failed {
        /// The call.
        call: &'i str,
        /// The backend's code.
        code: i32,
    },
}

/// A stream as opened: the format and period the device runs at.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct StreamInfo<'i> {
    /// The endpoint's id.
    pub endpoint: &'i str,
    /// The format, as asked and accepted.
    pub format: Format,
    /// The period the device runs at, which the device may round to its own alignment.
    pub period: Nanos<u64>,
    /// Frames the device's buffer holds.
    pub buffer: Count<Frame, u32>,
    /// The backend and its mode.
    pub backend: &'i str,
    /// Whether the capture thread runs at the system's real-time audio priority (MMCSS "Pro Audio" on Windows).
    pub realtime: bool,
    /// Whether the stream has the device for itself. The format of a shared stream is the one the system runs the
    /// endpoint at; its samples are not exact ([Mode::Shared]).
    #[default = Mode::Exclusive]
    #[since = "w2.7"]
    pub mode: Mode,
}

/// The period a stream is opened with.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum Period {
    /// The device's default.
    Default,
    /// The device's shortest.
    Minimum,
    /// This one; the device may round it up to its alignment.
    Asked {
        /// The period.
        period: Nanos<u64>,
    },
}

/// One thing a stream delivers: a block, which borrows the stream until the next call, or an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Captured<'a> {
    /// Samples.
    Block(Block<'a>),
    /// An event.
    Event(EventOwned),
}
