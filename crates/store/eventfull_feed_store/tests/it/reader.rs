//! One kernel gives the same over a feed and over the store directly (FEED-7).

use std::cell::Cell;
use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker, ready};

use eventfull_feed::{
    Begin, ByTime, EventItems, FeedReader, LinkOptions, MemoryEnd, MemoryLink, News, Pump, ReadError, ReadItems, Receiver, SendError,
    Sender,
};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Input, Limits};
use eventfull_feed_store::{FeedEnd, StoreReader, StoreSink, StoreSource, StoreTrack};
use eventfull_store::{Behind, CloseAs, Pressure, Store};
use exact_units::{Bytes, Fixed};
use ww_tape::ItemNum;

use crate::feed::{DELAY_MAX, inputs, next_of, tracks};
use crate::made::{Held, Writing, begin, held, memory};
use crate::whole_way::{Recording, TRACK_EVENTS};

const STEPS: u32 = 30;
/// The samples before their second stretch, which starts after the last event.
const FIRST_STRETCH: usize = 360;

/// Puts the last number sampled before each event at the end of its payload. It takes the samples as they are.
struct Kernel<R> {
    inner: ByTime<R>,
    last: i16,
}

impl<R: ReadItems> ReadItems for Kernel<R> {
    type Error = R::Error;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, R::Error>> {
        let mut news = ready!(self.inner.poll_next(cx))?;
        match &mut news {
            Some(News::Samples(batch)) => {
                let values = batch.values.get::<i16>().expect("the element of the track");
                self.last = *values.last().expect("a batch is never empty");
            }
            Some(News::Events(batch)) => batch.items = self.stamped(&batch.items),
            _ => {}
        }
        Poll::Ready(Ok(news))
    }
}

impl<R> Kernel<R> {
    fn stamped(&self, items: &EventItems) -> EventItems {
        let mut stamped = EventItems { payload: vec![], lengths: vec![], ..items.clone() };
        for payload in items.payloads() {
            stamped.payload.extend_from_slice(payload);
            stamped.payload.extend_from_slice(&self.last.to_le_bytes());
            stamped.lengths.push(u32::try_from(payload.len() + 2).expect("small"));
        }
        stamped
    }
}

/// Runs the kernel into a new store, over what `reader` makes of a run that is written meanwhile.
fn kernel_over<R: ReadItems<Error: Debug>>(written_before: u32, reader: impl FnOnce(&Arc<Store>, Vec<StoreTrack>) -> R) -> Held {
    let (from, into) = (memory(), memory());
    let mut writing = Writing::begin(&from);
    (0..written_before).for_each(|_| writing.step());
    let inner = ByTime::new(reader(&from, tracks(&writing)), Bytes::new(1 << 30));
    let mut kernel = Kernel { inner, last: 0 };
    let mut sink = StoreSink::for_app(begin(&into, "kernel"), &crate::feed::inputs(&tracks(&writing))).expect("a sink");
    let mut pump = Pump::default();
    let mut cx = Context::from_waker(Waker::noop());
    for _ in written_before..STEPS {
        assert!(pump.poll(&mut cx, &mut kernel, &mut sink).is_pending(), "the run is still written");
        writing.step();
    }
    assert!(pump.poll(&mut cx, &mut kernel, &mut sink).is_pending(), "the run is still written");
    writing.close(CloseAs::Closed);
    // one poll takes a bounded number of news
    let mut polls = (0..10_000).map(|_| pump.poll(&mut cx, &mut kernel, &mut sink));
    let done = polls.find(Poll::is_ready).expect("the kernel ends with the run");
    assert!(matches!(done, Poll::Ready(Ok(()))), "the kernel ends with the run: {done:?}");
    assert_eq!(kernel.inner.out_of_order(), 0, "every item in its order");
    let out = sink.writer().id();
    sink.close(FeedEnd::Finished).expect("the output closes");
    held(&into, out, (writing.events, writing.iq))
}

fn over_the_store(written_before: u32) -> Held {
    kernel_over(written_before, |store, tracks| {
        StoreReader::new(store, &tracks, Pressure::Everything).expect("the reader begins")
    })
}

/// A feed of a store with both its ends, over a link that breaks by a seed and goes on.
struct Linked<'a> {
    link: MemoryLink,
    inputs: Vec<Input>,
    begin: Begin,
    sender: Sender<StoreSource>,
    near: MemoryEnd,
    reader: FeedReader<MemoryEnd>,
    breaks: &'a Cell<u32>,
}

impl<'a> Linked<'a> {
    fn new(seed: u64, store: &Arc<Store>, tracks: Vec<StoreTrack>, breaks: &'a Cell<u32>) -> Self {
        let link = MemoryLink::new(seed, LinkOptions { frames_max: 8, ..LinkOptions::default() });
        // smaller than some sealed chunks, so that the blocks are cut otherwise than the store holds them
        let limits = Limits {
            frame: Fixed::new(300),
            block: Fixed::new(1200),
            ..Limits::DEFAULT
        };
        let inputs = inputs(&tracks);
        let begin = Begin { go_on: vec![], limits, delay_max: DELAY_MAX, wanted: vec![] };
        let mut sender = Sender::new(StoreSource::new(Arc::clone(store), tracks, Pressure::Everything));
        sender.begin(&begin).expect("the source begins");
        let (near, far) = link.connect();
        let mut reader = FeedReader::new(far, Receiver::new(limits));
        reader.begin_inputs(&inputs);
        Self { link, inputs, begin, sender, near, reader, breaks }
    }

    fn resume(&mut self) {
        self.breaks.set(self.breaks.get() + 1);
        let (near, far) = self.link.connect();
        self.near = near;
        let positions = self.reader.resume_inputs(far, &self.inputs);
        self.begin.go_on = next_of(&self.inputs, positions);
        self.sender.begin(&self.begin).expect("the source begins again");
    }
}

impl ReadItems for Linked<'_> {
    type Error = ReadError;

    /// Pending once nothing moves at any time to come.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadError>> {
        loop {
            match self.sender.poll_send(cx, self.link.now(), &mut self.near) {
                Poll::Ready(Ok(())) | Poll::Pending => {}
                Poll::Ready(Err(SendError::Broken(_))) => {
                    self.resume();
                    continue;
                }
                Poll::Ready(Err(e)) => panic!("the sender failed: {e:?}"),
            }
            match self.reader.poll_next(cx) {
                Poll::Ready(Err(ReadError::Broken(_))) => {
                    self.resume();
                    continue;
                }
                Poll::Pending => {}
                ready @ Poll::Ready(_) => return ready,
            }
            let due = [self.link.next_arrival(), self.sender.wake_at()].into_iter().flatten().min();
            let Some(at) = due else {
                return Poll::Pending;
            };
            assert!(at > self.link.now(), "what is due was done, else the task would spin");
            self.link.advance_to(at);
        }
    }
}

#[test]
fn one_kernel_gives_the_same_over_a_feed_and_over_the_store() {
    let direct = over_the_store(0);
    assert_eq!(direct.events.len(), 510, "every event came through the kernel");
    assert_eq!(direct.stretches.len(), 2, "both stretches of samples did");
    let first: Vec<_> = direct.flagged.iter().take(3).cloned().collect();
    assert_eq!(first, [(0..5, 4), (30..45, 1), (70..85, 2)], "the flags of the samples");
    assert_eq!(direct.flagged.len(), 31, "one run at the start and one at the end of each step");
    for (i, (start, _, _, payload)) in direct.events.iter().enumerate() {
        // a sample of two numbers every 8 ticks; at the same tick the samples' track is first, by its number
        let sample = usize::try_from(start / 8).expect("from 0 on").min(FIRST_STRETCH - 1);
        let last = i16::try_from(sample * 2 + 1).expect("small").to_le_bytes();
        assert!(payload.ends_with(&last), "event {i} at {start} has the number sampled last before it");
    }
    let breaks = Cell::new(0);
    for seed in 0..40 {
        let before = u32::try_from(seed % 12).expect("small");
        let fed = kernel_over(before, |store, tracks| Linked::new(seed, store, tracks, &breaks));
        assert_eq!(fed, direct, "seed {seed}: the output over a feed");
    }
    assert!(breaks.get() > 20, "the links broke {} times: too few to show anything", breaks.get());
}

#[test]
fn a_run_read_live_and_one_read_closed_give_the_same() {
    assert_eq!(over_the_store(STEPS), over_the_store(0), "whatever was sealed when the reader came to it");
}

/// Whether a task was woken.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// All there is now but definitions, for the task of `waker`.
fn all(reader: &mut StoreReader, waker: &Waker) -> Vec<News> {
    let mut cx = Context::from_waker(waker);
    let mut all = Vec::new();
    while let Poll::Ready(Some(news)) = reader.poll_next(&mut cx).map(|r| r.expect("the store reads")) {
        if !matches!(news, News::Define(_)) {
            all.push(news);
        }
    }
    all
}

/// How many events, samples and items of gaps `news` has.
fn counts(news: &[News]) -> (usize, usize, u64) {
    news.iter().fold((0, 0, 0), |(events, samples, lost), n| match n {
        News::Events(b) => (events + b.items.len(), samples, lost),
        News::Samples(b) => (events, samples + b.len(), lost),
        News::Gap(g) => (events, samples, lost + g.items),
        _ => (events, samples, lost),
    })
}

#[test]
fn items_come_as_soon_as_they_are_written() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    let mut reader = StoreReader::new(&store, &tracks(&writing), Pressure::Everything).expect("begins");
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    assert_eq!(counts(&all(&mut reader, &waker)), (0, 0, 0), "nothing is written");
    woken.0.store(false, Ordering::Relaxed);
    writing.step();
    assert!(woken.0.load(Ordering::Relaxed), "the task that waits is woken");
    // fewer than a chunk holds, so none is sealed
    assert_eq!(counts(&all(&mut reader, &waker)), (17, 40, 0), "the items of one step, still open");
    writing.step();
    assert_eq!(counts(&all(&mut reader, &waker)), (17, 40, 0), "those of the next step only");
}

#[test]
fn a_track_is_read_from_the_item_asked_for() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    (0..5).for_each(|_| writing.step());
    // within a sealed chunk
    let from: Vec<StoreTrack> = tracks(&writing).into_iter().map(|t| StoreTrack { first_item: ItemNum::new(20), ..t }).collect();
    let mut reader = StoreReader::new(&store, &from, Pressure::Everything).expect("begins");
    let news = all(&mut reader, Waker::noop());
    assert_eq!(counts(&news), (65, 180, 0), "all but the first 20 of each");
    let firsts: Vec<_> = news
        .iter()
        .filter_map(|n| match n {
            News::Events(b) => b.items.starts.first().map(|start| (b.first_item.get(), *start)),
            News::Samples(b) => Some((b.first_item.get(), b.first_tick)),
            _ => None,
        })
        .filter(|(item, _)| *item == 20)
        .collect();
    assert!(
        firsts.contains(&(20, 200)) && firsts.contains(&(20, 160)),
        "event 20 at 200, sample 20 at 160: {firsts:?}"
    );
}

#[test]
fn an_aborted_run_says_why_at_the_end_of_each_track() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    writing.step();
    writing.close(CloseAs::Aborted { why: "the cable is out" });
    let mut reader = StoreReader::new(&store, &tracks(&writing), Pressure::Everything).expect("begins");
    let mut ends: Vec<EndOwned> = all(&mut reader, Waker::noop())
        .into_iter()
        .filter_map(|n| match n {
            News::End(end) => Some(end),
            _ => None,
        })
        .collect();
    ends.sort_by_key(|end| end.track);
    let said: Vec<(u32, u64)> = ends.iter().map(|end| (end.track.get(), end.items.get())).collect();
    assert_eq!(said, [(3, 40), (7, 17)], "each track with its items");
    let why = HowOwned::Failed("the cable is out".into());
    assert!(ends.iter().all(|end| end.how == why), "with the reason of the run: {ends:?}");
}

#[test]
fn a_reader_too_far_behind_goes_on_after_a_gap() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    let pressure = Pressure::RealTime { behind_max: Behind::Items(100) };
    let mut reader = StoreReader::new(&store, &tracks(&writing), pressure).expect("begins");
    (0..STEPS).for_each(|_| writing.step());
    writing.close(CloseAs::Closed);
    let news = all(&mut reader, Waker::noop());
    let causes: Vec<GapCause> = news
        .iter()
        .filter_map(|n| match n {
            News::Gap(gap) => Some(gap.cause),
            _ => None,
        })
        .collect();
    assert!(!causes.is_empty(), "510 events and 1200 samples, of which it may be 100 behind");
    assert!(causes.iter().all(|c| *c == GapCause::FellBehind), "and why: {causes:?}");
    let (events, samples, lost) = counts(&news);
    let there = u64::try_from(events + samples).expect("small");
    assert_eq!(there + lost, 1710, "each item came or is named by a gap");
}

#[test]
fn an_item_too_large_to_unpack_is_a_gap_and_the_others_come() {
    let mut recording = Recording::new();
    recording.write(3);
    // the most bytes the store packs, equal so that the block is small: with its times they are more than a feed unpacks
    recording.large_event(64 << 20);
    recording.write(8);
    recording.close();
    let mut reader = StoreReader::new(&recording.store, &recording.tracks(0)[..1], Pressure::Everything).expect("begins");
    let news = all(&mut reader, Waker::noop());
    assert_eq!(counts(&news), (8, 0, 1), "the three before it and the five after it");
    let gaps: Vec<_> = news.iter().filter(|n| matches!(n, News::Gap(_))).collect();
    let want = Gap {
        track: TRACK_EVENTS,
        first_item: ItemNum::new(3),
        items: 1,
        cause: GapCause::TooLarge,
    };
    assert_eq!(gaps, [&News::Gap(want)], "it alone, and why");
}
