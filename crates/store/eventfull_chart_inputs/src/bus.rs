//! The frames on a bus by owner, for its load over time.

use eventfull_core::TrackId;
use eventfull_follow::EventsInput;
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::{Ends, TrackKindOwned};

use crate::Error;
use crate::take::{Seconds, each, within};
use crate::words::{Names, Open, Words, WordsAt};

/// Frames one read takes at most.
pub const FRAMES_MAX: usize = 1_000_000;

/// Owners of frames at most: more than the 2048 ids of a CAN bus with short ones.
pub const OWNERS_MAX: usize = 4096;

/// Where the items of a track keep what a frame is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusSource {
    /// The events track, a span per frame.
    pub track: TrackId,
    /// Whose the frame is: an address or a message id.
    pub owner: Words,
}

/// A frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Its start and its end, in seconds from [Bus::origin].
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub span: [f64; 2],
    /// Its owner, by place in [Bus::owners].
    pub owner: usize,
    /// The number of its item in the track.
    pub ordinal: u64,
}

/// The frames on a bus.
#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    /// The tick the times count from: the span's start, else the first frame's.
    pub origin: Tick,
    /// The time watched, in seconds from [Self::origin]: the span asked for, else from the first frame to the end of the
    /// last. Where frames were left out it ends with the last one read.
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub span: [f64; 2],
    /// The owners as they come.
    pub owners: Vec<String>,
    /// The frames in the order of their start.
    pub frames: Vec<Frame>,
    /// Items of the span past [FRAMES_MAX], not read.
    pub left: u64,
    /// Items left out because they did not decode or name no owner.
    pub unread: u64,
}

/// The frames of `source` that start in `span`, or all, the first [FRAMES_MAX] of them.
///
/// # Errors
///
/// For a track that is no events track, whose items are instants or lack the owner's field, more than [OWNERS_MAX]
/// owners, or the store's.
pub fn read_bus<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    source: &BusSource,
    span: Option<TickSpan>,
    resolve: Resolve<'_, '_>,
) -> Result<Bus, Error> {
    let input = EventsInput::of(reader, source.track).map_err(|e| Error::Input(source.track, e))?;
    if matches!(&input.def.kind, TrackKindOwned::Events(def) if def.ends == Ends::Instants) {
        return Err(Error::NoLength);
    }
    let owner = WordsAt::of(&source.owner, &Open { reader, def: &input.def, resolve })?;
    let taken = within(reader, &input, span, FRAMES_MAX)?;
    let mut owners = Names::new(OWNERS_MAX);
    let mut frames = Vec::new();
    let mut unread = 0;
    let mut clock: Option<(i64, Seconds)> = None;
    // the latest end of a frame and the last start read
    let mut reached = [i64::MIN; 2];
    each(reader, &input, &taken, |item| {
        let (_, seconds) = if let Some(clock) = clock {
            clock
        } else {
            let origin = span.map_or(item.start, |s| s.start().0);
            *clock.insert((origin, Seconds::from(&input.clock, source.track, origin)?))
        };
        reached = [reached[0].max(item.end), item.start];
        let Some(owner) = owner.read(&item.payload) else {
            unread += 1;
            return Ok(());
        };
        frames.push(Frame {
            span: [seconds.at(item.start, 0.0), seconds.at(item.end, 0.0)],
            owner: owners.place(owner)?,
            ordinal: item.ordinal,
        });
        Ok(())
    })?;
    let (origin, seconds) = match (clock, span) {
        (Some(clock), _) => clock,
        (None, span) => {
            let origin = span.map_or(0, |s| s.start().0);
            (origin, Seconds::from(&input.clock, source.track, origin)?)
        }
    };
    let end = match span {
        Some(span) if taken.left == 0 => span.end().0,
        // frames after the last one read may start right after it
        _ if taken.left > 0 => reached[1],
        _ => reached[0].max(origin),
    };
    Ok(Bus {
        origin: Tick(origin),
        span: [0.0, seconds.at(end, 0.0)],
        owners: owners.into_list(),
        frames,
        left: taken.left,
        unread,
    })
}
