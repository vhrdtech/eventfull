//! What a job of the hostile module sends: a list, written down before it begins.

use std::collections::VecDeque;
use std::error::Error;
use std::future::{poll_fn, ready as now};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use eventfull_feed::{
    Begin, CarrierHalf, Cut, CutLimits, CutPart, Cutter, EventItems, FeedReader, ReadItems as _, Receiver, Sender, Source, Supply,
    SupplyBlock, TrackForm, halves,
};
use eventfull_feed_api::{AttachOwned, AttachedOwned, EndOwned, FeedErrorOwned, Gap, GapCause, HowOwned, Limits, Next};
use eventfull_module::feed::{FeedModule, ModuleCarrier};
use eventfull_pipeline::Item as _;
use futures_lite::future::block_on;
use shrink_wrap::prelude::*;
use ww_tape::chunk::{chunk_len, write_chunk};
use ww_tape::{
    BlockId, BlockKind, ChunkHead, ClockDefOwned, ClockNum, Codec, ColumnKind, ColumnSpec, DescribeOwned, EndMode, ItemNum, Magnitude,
    SeriesGrid, SessionTag, TileCoords, TrackDefOwned, TrackNum,
};

use super::level::{Order, Slot};
use super::{LEVEL, Lie, PERIOD, SEEN};
use crate::Seen;

/// Items sent.
const ITEMS: u16 = 3;
/// Samples of a block.
const SAMPLES: u64 = 100;
/// How far the second block of samples starts after the last sample of the first, where it is off the grid. Less than
/// [PERIOD].
const TOO_EARLY: i64 = 5;
/// The items that a block of a few bytes says it has: of 24 bytes each, unpacked, they are far more than 64 MiB.
const MANY: u32 = 4_000_000;

type Failure = Box<dyn Error + Send + Sync>;

/// The feed of the job in a [Slot].
pub struct HostileFeed(pub Arc<Slot>);

impl FeedModule for HostileFeed {
    fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> impl Future<Output = Result<AttachedOwned, FeedErrorOwned>> + Send {
        now(self.start(&request, carrier))
    }
}

impl HostileFeed {
    /// Starts the thread that sends the list.
    fn start(&self, request: &AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let order = self.0.begin().ok_or(FeedErrorOwned::UnknownRun)?;
        let refused = |why: String| FeedErrorOwned::Refused(why);
        let script = Script::of(&order).map_err(|e| refused(e.to_string()))?;
        let (near, far) = halves(carrier);
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&request.inputs);
        let mut sender = Sender::new(script);
        let begin = Begin {
            go_on: request.go_on.clone(),
            limits: request.limits,
            delay_max: Duration::ZERO,
            wanted: vec![],
        };
        sender.begin(&begin).map_err(|e| refused(e.to_string()))?;
        let mut talk = Talk {
            reader: FeedReader::new(near, receiver),
            read: false,
            sender,
            carrier: far,
        };
        let thread = thread::Builder::new().name("hostile".to_owned());
        let spawned = thread.spawn(move || block_on(poll_fn(|cx| talk.poll(cx))));
        spawned.map_err(|e| refused(format!("no thread for the job: {e}")))?;
        Ok(AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted: vec![] })
    }
}

/// Both ways of a feed at work.
struct Talk {
    reader: FeedReader<CarrierHalf<ModuleCarrier>>,
    /// Nothing more goes in
    read: bool,
    sender: Sender<Script>,
    carrier: CarrierHalf<ModuleCarrier>,
}

impl Talk {
    /// Takes the inputs and drops them, and sends the list. Ready once the feed is over: both ways are done, or the sending
    /// one stopped, whether by the list or as the app let go.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        while !self.read {
            match self.reader.poll_next(cx) {
                Poll::Ready(Ok(Some(_))) => {}
                Poll::Ready(Ok(None) | Err(_)) => self.read = true,
                Poll::Pending => break,
            }
        }
        match self.sender.poll_send(cx, Duration::ZERO, &mut self.carrier) {
            Poll::Ready(Ok(())) if self.read => Poll::Ready(()),
            Poll::Ready(Ok(())) | Poll::Pending => Poll::Pending,
            Poll::Ready(Err(_)) => Poll::Ready(()),
        }
    }
}

/// What is sent, in order.
struct Script {
    supplies: VecDeque<Supply>,
    then: Then,
}

/// What follows the last of it.
#[derive(Debug, Clone, Copy)]
enum Then {
    /// It says that nothing follows.
    Finish,
    /// Nothing, and the feed stays open.
    Silence,
    /// The feed closes.
    Close,
}

impl Source for Script {
    /// Why the feed closes.
    type Error = &'static str;

    fn begin(&mut self, _: &Begin) -> Result<(), &'static str> {
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, &'static str>> {
        match (self.supplies.pop_front(), self.then) {
            (Some(supply), _) => Poll::Ready(Ok(Some(supply))),
            (None, Then::Finish) => Poll::Ready(Ok(None)),
            // the task is woken by the link alone
            (None, Then::Silence) => Poll::Pending,
            (None, Then::Close) => Poll::Ready(Err("the hostile module closes the feed")),
        }
    }

    fn wake_at(&self) -> Option<Duration> {
        None
    }

    fn taken(&mut self, _: Next) {}
}

impl Script {
    /// What the job `order` sends.
    fn of(order: &Order) -> Result<Self, Failure> {
        let then = match order.lie {
            Lie::Silent => return Ok(Self { supplies: VecDeque::new(), then: Then::Silence }),
            Lie::NeverEnds => Then::Silence,
            Lie::NoFinish => Then::Close,
            _ => Then::Finish,
        };
        let mut supplies = VecDeque::new();
        let clock = match order.plan.clocks.first() {
            Some(clock) => clock.clone(),
            None => order.request.tracks.first().ok_or("a job without a track")?.clock.clone(),
        };
        supplies.push_back(define(&DescribeOwned::Clock(clock.clone()))?);
        if order.lie == Lie::ClockNotPlanned {
            let number = ClockNum::new(clock.number.get().saturating_add(1));
            supplies.push_back(define(&DescribeOwned::Clock(ClockDefOwned { number, ..clock }))?);
        }
        let ty = Seen::ty();
        supplies.push_back(define(&DescribeOwned::Bundle { hash: ty.hash.to_vec(), bytes: ty.bundle.to_vec() })?);
        let mut ends = Vec::new();
        for planned in &order.plan.tracks {
            let def = &planned.def;
            supplies.push_back(define(&DescribeOwned::Track(def.clone()))?);
            let form = TrackForm::read(&DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(unwritten)?)?;
            let blocks = if planned.output == SEEN.0 {
                items(&form, order.lie)?
            } else if planned.output == LEVEL.0 {
                samples(&form, order.lie)?
            } else {
                vec![]
            };
            if order.lie == Lie::LostTooMany {
                let items = u64::MAX;
                supplies.push_back(Supply::Gap(Gap {
                    track: def.number,
                    first_item: ItemNum::ZERO,
                    items,
                    cause: GapCause::SourceLost,
                }));
            }
            let items = blocks.last().map_or(ItemNum::ZERO, |block| block.next_item);
            supplies.extend(blocks.into_iter().map(Supply::Block));
            ends.push(Supply::End(EndOwned { track: def.number, items, how: HowOwned::Finished }));
        }
        if order.lie == Lie::TrackNotPlanned {
            let last = order.plan.tracks.last().ok_or("a plan without a track")?;
            let def = unplanned(&last.def);
            supplies.push_back(define(&DescribeOwned::Track(def.clone()))?);
            ends.push(Supply::End(EndOwned { track: def.number, items: ItemNum::ZERO, how: HowOwned::Finished }));
        }
        if order.lie != Lie::NeverEnds {
            supplies.extend(ends);
        }
        Ok(Self { supplies, then })
    }
}

fn unwritten(error: shrink_wrap::Error) -> Failure {
    format!("a definition does not write: {error:?}").into()
}

fn define(definition: &DescribeOwned) -> Result<Supply, Failure> {
    Ok(Supply::Define(Arc::from(definition.to_ww_bytes_owned().map_err(unwritten)?)))
}

/// A track like `def` that is another one.
fn unplanned(def: &TrackDefOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(def.number.get().saturating_add(1)),
        key: ww_tape::track_key(0xbad, &[ww_tape::Segment::Name("unplanned")]),
        label: "Unplanned".to_owned(),
        ..def.clone()
    }
}

/// The blocks of `cut`, none of whose items is too large for one.
fn blocks(cut: Cut) -> Vec<SupplyBlock> {
    let block = |part| match part {
        CutPart::Block(block) => Some(block),
        CutPart::TooLarge { .. } => None,
    };
    cut.into_iter().filter_map(block).collect()
}

/// The items, or a block that only says it has some.
fn items(form: &TrackForm, lie: Lie) -> Result<Vec<SupplyBlock>, Failure> {
    if lie == Lie::TooLarge {
        return Ok(vec![swollen(form)?]);
    }
    let mut items = EventItems::default();
    for value in 0..ITEMS {
        let payload = Seen { from: 0, value }.to_ww_bytes_owned().map_err(unwritten)?;
        items.starts.push(value.into());
        items.ends.push(value.into());
        items.flags.push(0);
        items.lengths.push(u32::try_from(payload.len())?);
        items.payload.extend(payload);
    }
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    Ok(blocks(cutter.events(form, ItemNum::ZERO, &items)?))
}

/// A block of a few bytes, its checksums good, that says it has [MANY] items.
fn swollen(form: &TrackForm) -> Result<SupplyBlock, Failure> {
    let head = ChunkHead {
        kind: BlockKind::Events,
        track_id: form.id,
        track_number: form.number,
        first_item: ItemNum::ZERO,
        count: MANY,
        first_tick: 0,
        last_tick: 10,
        latest_end: 10,
        time_mode: 0,
        end_mode: EndMode::Absent,
        grid: None,
        tile: TileCoords::NONE,
        level: 0,
    };
    let payloads = ColumnSpec { kind: ColumnKind::Payloads, codec: Codec::RAW, param: 0, len: 4 };
    let mut bytes = vec![0; chunk_len(&head, &[payloads], 0)];
    let id = BlockId::new(SessionTag::writable(1), 0);
    let len = write_chunk(&mut bytes, id, &head, &[(payloads, &[1, 2, 3, 4])], 0).map_err(|e| format!("a block does not write: {e:?}"))?;
    bytes.truncate(len);
    Ok(SupplyBlock {
        track: form.number,
        first_item: ItemNum::ZERO,
        next_item: ItemNum::new(MANY.into()),
        bytes: Arc::from(bytes),
        known_to: None,
    })
}

/// Two blocks of samples, the second on the grid of the first unless it lies.
fn samples(form: &TrackForm, lie: Lie) -> Result<Vec<SupplyBlock>, Failure> {
    let period = i64::try_from(PERIOD.parts().0)?;
    let second = i64::try_from(SAMPLES)?.checked_mul(period).ok_or("a time too late")?;
    let first_grid = SeriesGrid::start(0, 0, Magnitude::ONE);
    let second_grid = if lie == Lie::OffTheGrid {
        SeriesGrid::start(SAMPLES, second - period + TOO_EARLY, Magnitude::ONE)
    } else {
        first_grid
    };
    let values = vec![0.5_f32; usize::try_from(SAMPLES)?];
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let mut all = blocks(cutter.samples(form, (ItemNum::ZERO, first_grid), &values)?);
    all.extend(blocks(cutter.samples(form, (ItemNum::new(SAMPLES), second_grid), &values)?));
    Ok(all)
}
