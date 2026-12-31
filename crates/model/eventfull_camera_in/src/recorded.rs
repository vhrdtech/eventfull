//! What a recording keeps beside its frames: the [Source] they came from and a [FrameMark] for each. Saved data, as
//! [Event](crate::Event) is.
//!
//! A recording's run holds one format: when the camera changes its size or pixels the run ends, and another starts with
//! a source of its own.

use exact_units::units::{Frame, Pixel};
use exact_units::{Bytes, Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::camera::{Camera, CameraOwned};
use crate::control::{ControlValue, ControlValueOwned};
use crate::stream::{FrameFlags, StreamInfo, StreamInfoOwned};

/// Where a recording came from: the camera, the stream as opened, and its controls when it started.
///
/// Holds private data of the person, as [Camera] says.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Source<'i> {
    /// The camera.
    pub camera: Camera<'i>,
    /// The stream: the format the driver set, its buffers and its clock.
    pub stream: StreamInfo<'i>,
    /// Every control and its setting at the start; a later change is an [Event::ControlChanged](crate::Event).
    pub controls: RefVec<'i, ControlValue<'i>>,
    /// Whether the frames are stored as the camera sent them.
    pub stored: Stored<'i>,
    /// The camera's delays known when the recording started, one for each place of the picture measured.
    ///
    /// One measured later is an edit of the project, which can be undone, never a rewrite of this list: that part is the
    /// app's.
    pub delays: RefVec<'i, Delay>,
    /// What the person noted.
    pub note: &'i str,
}

impl SourceOwned {
    /// The source of `stream`, opened on `camera` with `controls` set; its frames stored as sent, no delay known.
    pub fn new(camera: CameraOwned, stream: StreamInfoOwned, controls: Vec<ControlValueOwned>, note: impl Into<String>) -> Self {
        Self {
            camera,
            stream,
            controls,
            stored: StoredOwned::AsSent,
            delays: Vec::new(),
            note: note.into(),
        }
    }
}

/// How a recording's frames are stored.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Stored<'i> {
    /// Byte for byte as the camera sent them.
    AsSent,
    /// Encoded by the program that recorded: a raw format, too big to store as it is.
    Encoded {
        /// The codec by FFmpeg's name (`mjpeg`).
        codec: &'i str,
        /// The encoder's quality, 1 to 100, where it has one.
        quality: Option<Count<exact_units::units::Item, u8>>,
    },
}

/// How long after the light its frame was stamped: the camera's exposure, readout and processing.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Delay {
    /// From the light to the driver's time of the frame that shows it.
    pub light_to_stamp: Nanos<i64>,
    /// How far off that may be, to either side.
    pub error: Nanos<u64>,
    /// The row of the picture it was measured at, from the top, 0 first: most cameras read a picture row by row.
    /// `None` when it stands for the whole height.
    pub row: Option<Index<Pixel, u32>>,
    /// How it was measured.
    pub method: DelayMethod,
    /// The exposure it was measured at; `None` when unknown.
    pub exposure: Option<Nanos<u64>>,
    /// When it was measured: nanoseconds since the Unix epoch.
    pub taken: Nanos<u64>,
}

/// How a camera's delay was measured.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum DelayMethod {
    /// A lamp blinked by a signal whose times are known.
    Flash,
    /// A screen that blinked: its own delay is in the result.
    Screen,
    /// A person gave it.
    Given,
}

/// What is known of one frame: all but its bytes.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct FrameMark {
    /// The driver's number of the frame, going on where the driver's own count starts again. A step of more than 1 is a
    /// gap.
    pub number: Index<Frame, u64>,
    /// The driver's time of the frame on [StreamInfo::clock]; `None` when it gave none or one that cannot be
    /// ([FrameFlags::time_refused]).
    pub driver_time: Option<Nanos<u64>>,
    /// The PC's monotonic time when the program had the frame.
    pub arrival: Nanos<u64>,
    /// Its length.
    pub bytes: Bytes<u32>,
    /// What is wrong with it.
    pub flags: FrameFlags,
}

impl FrameMark {
    /// The best time there is of the frame: the driver's, else the arrival.
    pub fn time(&self) -> Nanos<u64> {
        self.driver_time.unwrap_or(self.arrival)
    }
}
