//! The app's side of a feed through the trial module: a run of one store goes in, what comes back goes into another.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{
    Begin, Broken, Carrier, EventRef, FeedReader, FeedSample, LevelsBatch, Pump, PumpError, ReadError, Receiver, SendError, Sender,
    WriteItems, go_on,
};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FrameOwned, Gap, HowOwned, Input, Late, Limits, RunId};
use eventfull_feed_store::{FeedEnd, SinkError, StoreSink, StoreSource, StoreTrack};
use eventfull_store::{Pressure, RunClosed, Store};
use eventfull_time::Tick;
use exact_units::Fixed;
use tokio::time::{Instant, Sleep};
use ww_tape::{CloseReason, DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use super::made::{Recording, begin};

/// How long a live item waits for others: short, so a test of many steps is.
const DELAY_MAX_MS: u32 = 2;

/// The largest block the app takes back: small, so the samples of a run come back in many.
pub const BLOCK_BYTES: u32 = 4096;

/// What a [Halting] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counts {
    /// Every frame, both ways.
    All,
    /// The same, from the first one that arrives on.
    FromArrival,
    /// Those that the module's program took. No more than wanted are sent.
    Taken,
    /// The blocks that arrived whole.
    Blocks,
}

/// A carrier that counts its frames and stands still after so many.
pub struct Halting<C> {
    /// None between a feed that stopped and its next link
    carrier: Option<C>,
    counts: Counts,
    frames: u64,
    halt_at: u64,
    /// The next part of a block is sent with a wrong byte
    damages: bool,
}

impl<C: Carrier> Halting<C> {
    pub fn new(carrier: C, halt_at: u64) -> Self {
        Self {
            carrier: Some(carrier),
            counts: Counts::All,
            frames: 0,
            halt_at,
            damages: false,
        }
    }

    /// One without a link.
    fn none() -> Self {
        Self {
            carrier: None,
            counts: Counts::All,
            frames: 0,
            halt_at: 0,
            damages: false,
        }
    }

    /// Counts only from the first frame that arrives on.
    pub fn counting_arrivals(self) -> Self {
        Self { counts: Counts::FromArrival, ..self }
    }

    /// Stands still once the module's program took that many frames, and sends it no more.
    pub fn counting_taken(self) -> Self {
        Self { counts: Counts::Taken, ..self }
    }

    /// Sends the first part of a block with a wrong byte.
    pub fn damaging(self) -> Self {
        Self { damages: true, ..self }
    }

    fn halted(&self) -> bool {
        let count = if self.counts == Counts::Taken { self.taken() } else { self.frames };
        count >= self.halt_at
    }

    /// The carrier, unless this stands still.
    fn going(&mut self) -> Option<&mut C> {
        if self.halted() { None } else { self.carrier.as_mut() }
    }
}

impl<C: Carrier> Carrier for Halting<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        let enough = self.counts == Counts::Taken && self.frames >= self.halt_at;
        // asked all the same: it wakes the task when more are taken
        match self.going().map_or(Poll::Pending, |c| c.poll_ready(cx)) {
            Poll::Ready(Ok(())) if enough => Poll::Pending,
            ready => ready,
        }
    }

    fn send(&mut self, mut frame: FrameOwned) -> Result<(), Broken> {
        self.frames += u64::from(matches!(self.counts, Counts::All | Counts::Taken));
        if self.damages
            && let FrameOwned::Block(part) = &mut frame
            && let Some(last) = part.bytes.last_mut()
        {
            *last ^= 0x10;
            self.damages = false;
        }
        self.carrier.as_mut().ok_or_else(Broken::default)?.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let frame = ready!(self.going().map_or(Poll::Pending, |c| c.poll_receive(cx)));
        if self.counts == Counts::FromArrival {
            self.counts = Counts::All;
        }
        let counted = match self.counts {
            Counts::All => true,
            Counts::Blocks => frame.as_ref().is_ok_and(ends_block),
            Counts::FromArrival | Counts::Taken => false,
        };
        self.frames += u64::from(counted);
        Poll::Ready(frame)
    }

    fn taken(&self) -> u64 {
        self.carrier.as_ref().map_or(0, Carrier::taken)
    }
}

/// Whether `frame` is the last part of a block.
fn ends_block(frame: &FrameOwned) -> bool {
    let FrameOwned::Block(part) = frame else {
        return false;
    };
    let bytes = u32::try_from(part.bytes.len()).expect("a frame is small");
    part.at.get() + bytes == part.len.get()
}

/// How many items came back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Back {
    pub frames: usize,
    /// Numbers, two to a complex sample
    pub values: usize,
}

/// A store's sink that counts the items it takes.
struct Counting {
    sink: StoreSink,
    back: Back,
}

impl WriteItems for Counting {
    type Error = SinkError;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), SinkError>> {
        self.sink.poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), SinkError> {
        self.sink.define(definition)
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), SinkError> {
        self.sink.restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, SinkError> {
        self.sink.begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), SinkError> {
        self.back.frames += 1;
        self.sink.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), SinkError> {
        self.sink.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), SinkError> {
        self.back.values += values.len();
        self.sink.push_flagged(track, values, flags)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), SinkError> {
        self.sink.push_levels(batch)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), SinkError> {
        self.sink.gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), SinkError> {
        self.sink.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), SinkError> {
        self.sink.late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), SinkError> {
        self.sink.end(track, how)
    }
}

/// Why [Feed::go] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// Every track ended and came back whole, and each side took the end.
    Over,
    /// As many items as asked for came back.
    Back,
    /// The carrier stands still.
    Halted,
    /// The link broke.
    Broken,
}

/// A feed of a recording through a module, into a new run of another store.
pub struct Feed<C> {
    request: AttachOwned,
    sender: Sender<StoreSource>,
    reader: FeedReader<Halting<C>>,
    pump: Pump,
    into: Counting,
    /// The module took the end of what went in
    sent: bool,
    /// The end of what comes back is here
    received: bool,
    started: Instant,
    timer: Pin<Box<Sleep>>,
}

/// What asks for a feed of `recording` from its start, with `output` as the run that comes out.
pub fn request(recording: &Recording, output: RunId) -> AttachOwned {
    request_of(&recording.tracks(), output)
}

/// What asks for a feed of `tracks`, each from its first item on.
pub fn request_of(tracks: &[StoreTrack], output: RunId) -> AttachOwned {
    let inputs = tracks.iter().map(|t| Input {
        track: t.number,
        run: RunId { record: t.run.record, nonce: t.run.nonce },
        first_item: t.first_item,
        by_module: false,
    });
    AttachOwned {
        // whoever attaches counts it, over all feeds of a module
        number: 0,
        inputs: inputs.collect(),
        output,
        go_on: vec![],
        limits: Limits { block: Fixed::new(BLOCK_BYTES), ..Limits::DEFAULT },
        delay_max: Fixed::new(DELAY_MAX_MS),
    }
}

/// The runs of the inputs of `request`.
fn input_runs(request: &AttachOwned) -> Vec<RunId> {
    request.inputs.iter().map(|input| input.run).collect()
}

/// Where the sender begins after `answer` to `request`.
fn begin_at(request: &AttachOwned, answer: &AttachedOwned) -> Begin {
    Begin {
        go_on: go_on(&request.inputs, answer).expect("an answer to its attach"),
        limits: answer.limits,
        delay_max: Duration::from_millis(DELAY_MAX_MS.into()),
        wanted: vec![],
    }
}

impl<C: Carrier> Feed<C> {
    /// A feed of all of `recording` that the module attached with `answer` to `request`, over `carrier`. The module holds
    /// nothing of it yet.
    pub fn new(
        (from, recording): (&Arc<Store>, &Recording),
        into: &Store,
        request: AttachOwned,
        answer: &AttachedOwned,
        carrier: Halting<C>,
    ) -> Self {
        assert_eq!(answer.go_on, vec![], "a module holds nothing of a new feed");
        let source = StoreSource::new(Arc::clone(from), recording.tracks(), Pressure::Everything);
        Self::of(source, into, request, answer, carrier)
    }

    /// The same of what `source` supplies. The module may hold some of it, as `answer` says; the app holds nothing.
    pub fn of(source: StoreSource, into: &Store, request: AttachOwned, answer: &AttachedOwned, carrier: Halting<C>) -> Self {
        let mut receiver = Receiver::new(request.limits);
        assert_eq!(receiver.begin_output(request.output, &input_runs(&request)), vec![], "nothing came back yet");
        // each copy is a run of its own
        let copy = format!("copy {}", request.output.nonce);
        let mut sender = Sender::new(source);
        sender.begin(&begin_at(&request, answer)).expect("the source begins");
        let sink = StoreSink::for_module(begin(into, &copy), &request.inputs).expect("a sink");
        Self {
            request,
            sender,
            reader: FeedReader::new(carrier, receiver),
            pump: Pump::default(),
            into: Counting { sink, back: Back::default() },
            sent: false,
            received: false,
            started: Instant::now(),
            timer: Box::pin(tokio::time::sleep(Duration::ZERO)),
        }
    }

    /// The run what comes back goes into.
    pub fn copy(&self) -> eventfull_core::RunId {
        self.into.sink.writer().id()
    }

    /// How many items came back.
    pub fn back(&self) -> Back {
        self.into.back
    }

    /// How many items of `track` the module says came too late.
    pub fn late_items(&self, track: TrackNum) -> Option<u64> {
        self.into.sink.late_items(track)
    }

    /// Closes that run: aborted when a track of it did not end.
    pub fn close(self) -> RunClosed {
        self.into.sink.close(FeedEnd::Finished).expect("the copy closes")
    }

    /// Closes that run, which every track has to have ended for.
    pub fn close_whole(self) {
        let closed = self.close();
        assert_eq!(closed.close, CloseReason::Closed, "each track of the copy ended");
        assert!(closed.backfill.is_none(), "no item came to the copy too late");
    }

    /// Lets the carrier stand still as soon as one block came back whole. The feed has not begun yet.
    pub fn halt_at_block(&mut self) {
        let carrier = self.reader.carrier_mut();
        (carrier.counts, carrier.halt_at) = (Counts::Blocks, 1);
    }

    /// Lets the carrier go on without an end.
    pub fn let_go(&mut self) {
        self.reader.carrier_mut().halt_at = u64::MAX;
    }

    /// Leaves the carrier, and what asks to go on with this feed: from the positions of what came back.
    pub fn again(&mut self) -> AttachOwned {
        self.request.go_on = self.reader.resume_output(Halting::none(), self.request.output, &input_runs(&self.request));
        self.request.clone()
    }

    /// Goes on over `carrier`, as the module `answer`ed to what [Self::again] gave.
    pub fn go_on(&mut self, answer: &AttachedOwned, carrier: Halting<C>) {
        *self.reader.carrier_mut() = carrier;
        (self.sent, self.received) = (false, false);
        self.sender.begin(&begin_at(&self.request, answer)).expect("the source begins again");
    }

    /// Feeds until the feed is over, `wanted` came back, the carrier stands still or the link breaks.
    pub async fn go(&mut self, wanted: Option<Back>) -> Stopped {
        poll_fn(|cx| self.poll(cx, wanted)).await
    }

    fn poll(&mut self, cx: &mut Context<'_>, wanted: Option<Back>) -> Poll<Stopped> {
        loop {
            match self.sender.poll_send(cx, self.started.elapsed(), self.reader.carrier_mut()) {
                Poll::Ready(Err(SendError::Broken(_))) => return Poll::Ready(Stopped::Broken),
                Poll::Ready(Err(e)) => panic!("the sender failed: {e:?}"),
                Poll::Ready(Ok(())) => self.sent = true,
                Poll::Pending => {}
            }
            if !self.received {
                match self.pump.poll(cx, &mut self.reader, &mut self.into) {
                    Poll::Ready(Ok(())) => self.received = true,
                    Poll::Ready(Err(PumpError::Read(ReadError::Broken(_)))) => return Poll::Ready(Stopped::Broken),
                    Poll::Ready(Err(e)) => panic!("the receiver failed: {e:?}"),
                    Poll::Pending => {}
                }
            }
            if self.sent && self.received {
                return Poll::Ready(Stopped::Over);
            }
            if self.reader.carrier_mut().halted() {
                return Poll::Ready(Stopped::Halted);
            }
            if wanted.is_some_and(|w| self.into.back.frames >= w.frames && self.into.back.values >= w.values) {
                return Poll::Ready(Stopped::Back);
            }
            let Some(at) = self.sender.wake_at() else {
                return Poll::Pending;
            };
            self.timer.as_mut().reset(self.started + at);
            ready!(self.timer.as_mut().poll(cx));
        }
    }
}
