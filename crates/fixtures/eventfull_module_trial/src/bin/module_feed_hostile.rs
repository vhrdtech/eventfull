//! A module that lies in its feed on request: the host must refuse or end it with a clear reason (FEED-9).
//!
//! The run of an attach's output says which [FeedLie] it does. `ping` writes to the link itself, past the streams of the kit:
//!
//! - [FLOOD], [FLOOD_SMALL] and [FLOOD_COUNTS] write items past every window until the host closes the link. They block their
//!   thread meanwhile, so nothing of the host is read.
//! - [NO_FRAME] and [NO_COUNT] write one item that does not decode.
//!
//! It serves the contract's `Feed` itself: the kit's `Feeds` keeps an author from most of these lies.

use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use eventfull_feed_api::{
    AttachOwned, AttachedOwned, BlockPartOwned, Feed, FeedErrorOwned, FrameOwned, Late, Limits, Position, REASON_MAX, RunId, TRACKS_MAX,
    Taken,
};
use eventfull_module::Described;
use eventfull_module_trial::feed_shape;
use eventfull_module_trial::untrusted_feed::{
    EVENTS, FLOOD, FLOOD_COUNTS, FLOOD_SMALL, FRAME_LIES, FeedLie, MISLEADING, NO_COUNT, NO_FRAME, defined_otherwise, honest,
};
use eventfull_module_trial_api::FeedTrialled;
use exact_units::{Count, Fixed};
use futures_lite::stream::{self, Stream, StreamExt};
use shrink_wrap::tail_bytes::TailBytesOwned;
use shrink_wrap::{SerializeShrinkWrapOwned, UVlq32};
use tokio::sync::watch;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemSource, ItemStream, item_stream, next_item};
use wire_weaver::stream::{Cursor, Positioned, Session};
use ww_client_server::stream::StreamHead;
use ww_client_server::{EventKindOwned, EventOwned, resource_path};
use ww_tape::{ItemNum, TrackNum};

/// The path of the feed's output in the trial contract.
const OUTPUT: [u32; 2] = [1, 2];
/// The path of its counts of the frames taken there.
const INPUT_TAKEN: [u32; 2] = [1, 4];
/// A track that no attach names.
const NOT_ATTACHED: u32 = 9;
/// The kind byte of a link message that holds an event.
const DATA: u8 = 2;
/// The bytes of a flood written at once, about.
const BATCH_LEN: usize = 256 << 10;
/// The bytes of a block in a large frame of a flood.
const LARGE: u32 = 60 << 10;
/// The definitions among the honest frames.
const DEFINITIONS: usize = 6;

/// An attach, as the module keeps it.
#[derive(Clone)]
struct Held {
    attach: u32,
    lie: FeedLie,
    /// The caller goes on with tracks of the output.
    goes_on: bool,
    /// How many frames came.
    came: watch::Sender<u64>,
}

/// The feed of a module that lies.
#[derive(Default)]
pub struct HostileFeed(Mutex<Option<Held>>);

impl HostileFeed {
    fn held(&self) -> Result<Held, Error> {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.clone().ok_or_else(|| Error::unavailable("no attach"))
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and most answers are at hand"
)]
impl Feed for HostileFeed {
    async fn attach(&self, _cx: &CallContext, request: AttachOwned) -> Result<AttachedOwned, CallError<FeedErrorOwned>> {
        let Some(lie) = FeedLie::of(request.output) else {
            return Err(CallError::Api(FeedErrorOwned::UnknownRun));
        };
        let position = |track, run, item| Position {
            track: TrackNum::new(track),
            run,
            next_item: ItemNum::new(item),
            known_to: None,
        };
        // where it goes on with each input, by its number, its run and its first item
        let inputs = |at: &dyn Fn(u32, RunId, u64) -> Position| {
            request.inputs.iter().map(|i| at(i.track.get(), i.run, i.first_item.get())).collect()
        };
        let go_on = match lie {
            FeedLie::TrackTwice => vec![position(EVENTS, request.output, 0); 2],
            FeedLie::TracksTooMany => (1..).take(TRACKS_MAX + 1).map(|n| position(n, request.output, 0)).collect(),
            FeedLie::PositionOfAnotherRun => inputs(&|track, _, first| position(track, request.output, first.saturating_add(1))),
            FeedLie::PositionTooEarly => inputs(&|track, run, first| position(track, run, first.saturating_sub(1))),
            FeedLie::PositionNotAttached => inputs(&|_, run, first| position(NOT_ATTACHED, run, first)),
            FeedLie::PositionPast => inputs(&|track, run, _| position(track, run, u64::MAX)),
            FeedLie::Misleading => {
                let why = format!("{MISLEADING}{}", "x".repeat(10 * REASON_MAX));
                return Err(CallError::Api(FeedErrorOwned::Refused(why)));
            }
            _ => vec![],
        };
        let limits = match lie {
            FeedLie::Limits(limit) => limits_of(limit),
            _ => Limits::DEFAULT,
        };
        let held = Held {
            attach: request.number,
            lie,
            goes_on: !request.go_on.is_empty(),
            came: watch::Sender::new(0),
        };
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(held);
        Ok(AttachedOwned { go_on, limits, wanted: vec![] })
    }

    async fn input(&self, _cx: &CallContext, mut items: ItemSource<FrameOwned>) -> Result<(), Error> {
        let held = self.held()?;
        while next_item(&mut items).await.is_some() {
            held.came.send_modify(|came| *came += 1);
        }
        Ok(())
    }

    async fn output(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        let Held { attach, lie, goes_on, .. } = self.held()?;
        let frames = match lie {
            FeedLie::Frames(place) => {
                let lie = usize::try_from(place).ok().and_then(|place| FRAME_LIES.get(place));
                (lie.ok_or_else(|| Error::unavailable("no such lie"))?.frames)()
            }
            FeedLie::DefinesAnew if goes_on => defined_otherwise(),
            FeedLie::OtherCounts | FeedLie::DefinesAnew => honest([0, 0]),
            FeedLie::Stops => honest([0, 0]).into_iter().take(1).collect(),
            FeedLie::Closes => {
                let frames: Vec<FrameOwned> = honest([0, 0]).into_iter().take(DEFINITIONS).collect();
                return Ok(item_stream(positioned(attach, stream::iter(frames))));
            }
            _ => vec![],
        };
        Ok(item_stream(positioned(attach, stream::iter(frames)).chain(stream::pending())))
    }

    async fn output_resume(&self, _cx: &CallContext, _cursor: Cursor) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(Error::unavailable("a feed goes on by an attach"))
    }

    async fn output_taken(&self, _cx: &CallContext, mut items: ItemSource<Taken>) -> Result<(), Error> {
        while next_item(&mut items).await.is_some() {}
        Ok(())
    }

    async fn input_taken(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<Taken>>, Error> {
        let Held { attach, lie, came, .. } = self.held()?;
        let own = |frames| Taken { attach, frames };
        let earlier = Taken { attach: attach.wrapping_sub(1), frames: 99 };
        let later = Taken { attach: attach.wrapping_add(1), frames: 99 };
        // each count, and how many frames came before it goes out
        let counts = match lie {
            FeedLie::CountAbove => vec![(0, own(0)), (0, own(1))],
            FeedLie::CountBack => vec![(0, own(0)), (2, own(2)), (2, own(1))],
            FeedLie::OtherCounts => vec![(0, own(0)), (0, earlier), (0, later), (2, own(2)), (2, earlier)],
            FeedLie::OtherStart => vec![(0, Taken { frames: 0, ..later })],
            FeedLie::LateStart => vec![(0, own(1))],
            _ => vec![(0, own(0))],
        };
        let counts = stream::unfold((counts.into_iter(), came.subscribe()), |(mut counts, mut came)| async move {
            let (after, count) = counts.next()?;
            if came.wait_for(|came| *came >= after).await.is_err() {
                return None;
            }
            Some((count, (counts, came)))
        });
        Ok(item_stream(positioned(attach, counts).chain(stream::pending())))
    }

    async fn input_taken_resume(&self, _cx: &CallContext, _cursor: Cursor) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(Error::unavailable("a feed goes on by an attach"))
    }

    async fn detach(&self, _cx: &CallContext) -> Result<(), Error> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

/// Limits that are all `limit`.
fn limits_of(limit: u32) -> Limits {
    Limits {
        frame: Fixed::new(limit),
        block: Fixed::new(limit),
        unpacked: Fixed::new(limit),
        unfinished: Fixed::new(limit),
        definition: Fixed::new(limit),
        definitions: Fixed::new(limit),
        tracks: Count::new(limit),
    }
}

/// `items` as a stream of the link, in a session of its own for each attach.
fn positioned<T: Send + 'static>(
    attach: u32,
    items: impl Stream<Item = T> + Send + 'static,
) -> impl Stream<Item = Result<Positioned<T>, Error>> + Send + 'static {
    let items = items
        .enumerate()
        .map(|(pos, item)| Ok(Positioned::item(u64::try_from(pos).unwrap_or(u64::MAX), item)));
    stream::once(Ok(Positioned::Session(Session::new(attach, 0)))).chain(items)
}

/// Writes `data` as items of the stream at `path`, one position after the other, until the host closes its end.
fn flood(path: [u32; 2], data: &[u8]) {
    let count = (BATCH_LEN / (data.len() + 1)).max(1);
    // the stream has sent position 0
    let mut positions = 1_u64..;
    loop {
        let batch: Vec<u8> = positions.by_ref().take(count).flat_map(|pos| item(path, pos, data)).collect();
        if write(&batch).is_err() {
            return;
        }
    }
}

/// Writes link messages, whole and at once: the kit writes its own from another thread.
fn write(messages: &[u8]) -> io::Result<()> {
    let mut output = io::stdout();
    output.write_all(messages)?;
    output.flush()
}

/// The first byte of `whole` alone as the second item of the stream at `path`: it does not decode.
fn cut_short(path: [u32; 2], whole: &[u8]) -> Result<(), Error> {
    let first = whole.get(..1).unwrap_or_default();
    write(&item(path, 1, first)).map_err(|_gone| Error::unavailable("the link is gone"))
}

/// The bytes of `value` on the link.
fn wire(value: &impl SerializeShrinkWrapOwned) -> Vec<u8> {
    value.to_ww_bytes_owned().expect("an honest value has a wire form")
}

/// The link message with the item `data` of the stream at `path` and `pos`: its length, its kind, an event that answers no
/// request.
fn item(path: [u32; 2], pos: u64, data: &[u8]) -> Vec<u8> {
    let kind = EventKindOwned::StreamItem {
        path: resource_path(path).to_vec(),
        head: StreamHead::at(pos),
        data: TailBytesOwned(data.to_vec()),
    };
    let event = EventOwned { seq: UVlq32(0), result: Ok(kind) };
    let event = event.to_ww_bytes_owned().expect("a short event has a wire form");
    let len = u32::try_from(event.len() + 1).expect("a short event");
    [&len.to_le_bytes()[..], &[DATA], &event].concat()
}

/// A frame with [LARGE] bytes of a block.
fn large() -> FrameOwned {
    let bytes = vec![0x55; usize::try_from(LARGE).expect("a small number")];
    FrameOwned::Block(BlockPartOwned {
        track: TrackNum::new(EVENTS),
        first_item: ItemNum::ZERO,
        at: Fixed::new(0),
        len: Fixed::new(LARGE),
        bytes,
    })
}

/// The module.
pub struct Hostile {
    module: Described,
    feed: HostileFeed,
}

impl FeedTrialled for Hostile {
    type Module<'a> = &'a Described;
    type Feed<'a> = &'a HostileFeed;

    fn module(&self) -> &Described {
        &self.module
    }

    fn feed(&self) -> &HostileFeed {
        &self.feed
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and a flood blocks on purpose"
    )]
    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, Error> {
        // of no attach, as those are counted from 1
        let count = Taken { attach: 0, frames: 0 };
        let late = FrameOwned::Late(Late { track: TrackNum::new(EVENTS), items: 1 });
        match value {
            FLOOD => flood(OUTPUT, &wire(&large())),
            FLOOD_SMALL => flood(OUTPUT, &wire(&FrameOwned::Finish)),
            FLOOD_COUNTS => flood(INPUT_TAKEN, &wire(&count)),
            NO_FRAME => cut_short(OUTPUT, &wire(&late))?,
            NO_COUNT => cut_short(INPUT_TAKEN, &wire(&count))?,
            _ => {}
        }
        Ok(value)
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: FeedTrial,
    terms: eventfull_module_trial_api::FEED_CONTRACT,
    local: "eventfull_module_trial_api::FeedTrialled",
    id: eventfull_module_trial_api::FEED_TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::FEED_TRIAL_WIRE_VERSION,
    module: crate::Hostile,
}

fn main() -> ExitCode {
    let shape = feed_shape();
    let module = Hostile {
        module: Described::new(shape.clone()),
        feed: HostileFeed::default(),
    };
    served::run(module, &shape)
}
