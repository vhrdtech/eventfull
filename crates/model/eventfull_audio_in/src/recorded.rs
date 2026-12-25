//! What a recording keeps beside its samples: the [Source] it came from and a [BlockMark] per block. Saved data, as
//! [Event](crate::Event) is.

use exact_units::units::Frame;
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::endpoint::{Endpoint, EndpointOwned, StateOwned, Volume, VolumeOwned};
use crate::setup::{Setup, SetupOwned};
use crate::stream::{Block, BlockFlags, StreamInfo, StreamInfoOwned};

/// Where a recording came from: the stream as opened, with its format's valid bits, the endpoint and its driver, and
/// the device's levels when it started.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Source<'i> {
    /// The stream: the device's format, period and buffer, and the backend.
    pub stream: StreamInfo<'i>,
    /// The endpoint, its device and its driver with the version.
    pub endpoint: Endpoint<'i>,
    /// The gain stage's levels at the start; `None` for a device without one.
    pub volume: Option<Volume<'i>>,
    /// Whether the endpoint was muted at the start; `None` for a device without a mute.
    pub mute: Option<bool>,
    /// What the person noted of settings the host cannot read: a gain knob, a pad, the sensor wired to a channel.
    pub note: &'i str,
    /// How the person set up each channel's input on the hardware; `None` when not given.
    #[default = None]
    #[since = "w2.0"]
    pub setup: Option<Setup<'i>>,
}

impl SourceOwned {
    /// The source of `stream`, opened on `endpoint` in `state`. Sessions of other programs are left out.
    pub fn new(stream: StreamInfoOwned, endpoint: EndpointOwned, state: StateOwned, note: impl Into<String>) -> Self {
        Self {
            stream,
            endpoint,
            volume: state.volume,
            mute: state.mute,
            note: note.into(),
            setup: None,
        }
    }

    /// The same source with the hardware's `setup`.
    #[must_use]
    pub fn with_setup(mut self, setup: SetupOwned) -> Self {
        self.setup = Some(setup);
        self
    }
}

/// What the device said of one block: all of a [Block] but its samples.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct BlockMark {
    /// The device position as reported, as [Block::position].
    pub position: Index<Frame, u64>,
    /// Frames in the block.
    pub frames: Count<Frame, u32>,
    /// The performance-counter time of that position, as [Block::host_time].
    pub host_time: Nanos<u64>,
    /// The performance-counter time when the host had read the block.
    pub read_time: Nanos<u64>,
    /// What the device said about the buffer.
    pub flags: BlockFlags,
}

impl From<&Block<'_>> for BlockMark {
    fn from(b: &Block<'_>) -> Self {
        Self {
            position: b.position,
            frames: b.frames,
            host_time: b.host_time,
            read_time: b.read_time,
            flags: b.flags,
        }
    }
}
