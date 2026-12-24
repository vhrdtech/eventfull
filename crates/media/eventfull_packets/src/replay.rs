//! A packet track's packets read in order from one of them, each with its frame as the frame index's placement takes
//! it: the reading that recovery and the frame index share.

use eventfull_core::FrameType;

use crate::error::PacketTrackError;
use crate::place::{FrameIn, frame_duration};
use crate::read::TrackFile;

/// A packet as a replay read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stepped {
    pub item: u64,
    /// Its decode tick.
    pub decode: i64,
    /// Its frame, where it has one.
    pub frame: Option<FrameIn>,
    pub keyframe: bool,
    pub frame_type: FrameType,
}

/// The packets of a track from one item on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Replay {
    /// The next item to read.
    pub next: u64,
    /// The item that carries the setup in force, and its time base
    time_base: Option<(u64, i64, i64)>,
}

impl Replay {
    /// A replay from item `item`.
    pub(crate) fn from(item: u64) -> Self {
        Self { next: item, time_base: None }
    }

    /// Read the next packet of `file`; None where it is not sealed (yet).
    pub(crate) fn step(&mut self, file: &mut TrackFile) -> Result<Option<Stepped>, PacketTrackError> {
        let Some(p) = file.item(self.next)? else { return Ok(None) };
        let packet = p.packet()?;
        let setup_item = packet.setup_item;
        let (num, den) = if let Some((_, num, den)) = self.time_base.filter(|t| t.0 == setup_item) {
            (num, den)
        } else {
            let tb = if let Some(setup) = packet.setup.as_ref().filter(|_| setup_item == p.item) {
                setup.params.time_base
            } else {
                let (run, track) = file.place();
                let missing = || PacketTrackError::Track { run, track, not: "holding the setup its packets name" };
                let s = file.item(setup_item)?.ok_or_else(missing)?;
                let setup = s.packet()?.setup.ok_or_else(missing)?;
                setup.params.time_base
            };
            let t = (i64::from(tb.num), i64::from(tb.den));
            self.time_base = Some((setup_item, t.0, t.1));
            t
        };
        let frame = packet.frame.map(|f| FrameIn {
            start: f.0,
            keyframe: packet.keyframe,
            duration: frame_duration(packet.duration, num, den),
        });
        let stepped = Stepped {
            item: p.item,
            decode: p.start,
            frame,
            keyframe: packet.keyframe,
            frame_type: packet.frame_type,
        };
        self.next += 1;
        Ok(Some(stepped))
    }
}
