use std::collections::BTreeSet;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::RunId;
use eventfull_feed::{
    Begin, FeedReader, LinkOptions, MemoryEnd, MemoryLink, Pump, PumpError, ReadError, Receiver, SendError, Sender, Source as _, Supply,
    go_on,
};
use eventfull_feed_api::{AttachedOwned, HowOwned, Input, Limits, Next, Position};
use eventfull_feed_store::{FeedEnd, SourceError, StoreSink, StoreSource, StoreTrack};
use eventfull_store::{CloseAs, Pressure, Store, TrackLag};
use exact_units::Fixed;
use ww_tape::{ItemNum, TrackNum};

use crate::made::{Writing, begin, held, memory};

const STEPS: u32 = 30;
pub const DELAY_MAX: Duration = Duration::from_millis(20);

/// The two tracks, numbered otherwise than in their run.
pub fn tracks(w: &Writing) -> Vec<StoreTrack> {
    let track = |number, id| StoreTrack {
        number: TrackNum::new(number),
        run: w.run,
        id,
        first_item: ItemNum::ZERO,
        known_to: None,
    };
    vec![track(7, w.events), track(3, w.iq)]
}

/// What the other side asks for to get `tracks`.
pub fn inputs(tracks: &[StoreTrack]) -> Vec<Input> {
    let run = |r: RunId| eventfull_feed_api::RunId { record: r.record, nonce: r.nonce };
    tracks
        .iter()
        .map(|t| Input {
            track: t.number,
            run: run(t.run),
            first_item: t.first_item,
            by_module: false,
        })
        .collect()
}

/// Where a source goes on for a receiver of `inputs` at `positions`.
pub fn next_of(inputs: &[Input], positions: Vec<Position>) -> Vec<Next> {
    go_on(inputs, &AttachedOwned { go_on: positions, limits: Limits::DEFAULT, wanted: vec![] }).expect("an answer to its attach")
}

/// A feed from one store into another over a link made by a seed.
struct Feed {
    link: MemoryLink,
    inputs: Vec<Input>,
    begin: Begin,
    sender: Sender<StoreSource>,
    near: MemoryEnd,
    reader: FeedReader<MemoryEnd>,
    pump: Pump,
    sink: StoreSink,
    breaks: u32,
}

impl Feed {
    fn new(seed: u64, from: &Arc<Store>, tracks: Vec<StoreTrack>, into: &Store) -> Self {
        let link = MemoryLink::new(seed, LinkOptions { frames_max: 8, ..LinkOptions::default() });
        // blocks smaller than some sealed chunks, so that both ways of sending one are taken
        let limits = Limits {
            frame: Fixed::new(300),
            block: Fixed::new(1200),
            ..Limits::DEFAULT
        };
        let inputs = inputs(&tracks);
        let begin_at = Begin { go_on: vec![], limits, delay_max: DELAY_MAX, wanted: vec![] };
        let (near, far) = link.connect();
        let mut receiver = Receiver::new(limits);
        receiver.begin_inputs(&inputs);
        let mut sender = Sender::new(StoreSource::new(Arc::clone(from), tracks, Pressure::Everything));
        sender.begin(&begin_at).expect("the source begins");
        Self {
            link,
            sink: StoreSink::for_app(begin(into, "copy"), &inputs).expect("a sink"),
            inputs,
            begin: begin_at,
            sender,
            near,
            reader: FeedReader::new(far, receiver),
            pump: Pump::default(),
            breaks: 0,
        }
    }

    /// Goes on until nothing moves at this time; true once the feed is over.
    fn go(&mut self) -> bool {
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            let mut broken = false;
            match self.sender.poll_send(&mut cx, self.link.now(), &mut self.near) {
                Poll::Ready(Err(SendError::Broken(_))) => broken = true,
                Poll::Ready(Err(e)) => panic!("the sender failed: {e:?}"),
                Poll::Ready(Ok(())) | Poll::Pending => {}
            }
            match self.pump.poll(&mut cx, &mut self.reader, &mut self.sink) {
                Poll::Ready(Ok(())) => return true,
                Poll::Ready(Err(PumpError::Read(ReadError::Broken(_)))) => broken = true,
                Poll::Ready(Err(e)) => panic!("the receiver failed: {e:?}"),
                Poll::Pending => {}
            }
            if broken {
                self.breaks += 1;
                let (near, far) = self.link.connect();
                self.near = near;
                let positions = self.reader.resume_inputs(far, &self.inputs);
                self.begin.go_on = next_of(&self.inputs, positions);
                self.sender.begin(&self.begin).expect("the source begins again");
                continue;
            }
            let next = [self.link.next_arrival(), self.sender.wake_at()].into_iter().flatten().min();
            match next {
                Some(at) => {
                    assert!(at > self.link.now(), "what is due was done, else the task would spin");
                    self.link.advance_to(at);
                }
                None => return false,
            }
        }
    }
}

/// Feeds a run that is written meanwhile into another store; how often the link broke.
fn live(seed: u64) -> u32 {
    let (from, into) = (memory(), memory());
    let mut writing = Writing::begin(&from);
    (0..seed % 12).for_each(|_| writing.step());
    let tracks = tracks(&writing);
    let mut feed = Feed::new(seed, &from, tracks, &into);
    for _ in seed % 12..u64::from(STEPS) {
        assert!(!feed.go(), "seed {seed}: the run is still written");
        writing.step();
    }
    assert!(!feed.go(), "seed {seed}: the run is still written");
    writing.close(CloseAs::Closed);
    assert!(feed.go(), "seed {seed}: the feed ends with the run");
    let copy = feed.sink.writer().id();
    feed.sink.close(FeedEnd::Finished).expect("the copy closes");
    let ids = (writing.events, writing.iq);
    let (written, copied) = (held(&from, writing.run, ids), held(&into, copy, ids));
    assert_eq!(written.events.len(), 510, "the run holds what was written");
    assert_eq!(written.stretches.len(), 2, "the run holds two stretches of samples");
    assert_eq!(copied, written, "seed {seed}: the copy holds the same");
    feed.breaks
}

#[test]
fn a_live_run_arrives_whole_in_another_store() {
    let breaks: u32 = (0..60).map(live).sum();
    assert!(breaks > 30, "the links broke {breaks} times: too few to show anything");
}

/// The next items, gap or end supplied.
fn next(source: &mut StoreSource, now: Duration) -> Poll<Option<Supply>> {
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        match source.poll_next(&mut cx, now).map(|r| r.expect("the source supplies")) {
            Poll::Ready(Some(Supply::Define(_) | Supply::Mark(_) | Supply::Late(_))) => {}
            other => return other,
        }
    }
}

fn begin_at(go_on: Vec<Next>) -> Begin {
    Begin {
        go_on,
        limits: Limits::DEFAULT,
        delay_max: DELAY_MAX,
        wanted: vec![],
    }
}

#[test]
fn open_items_wait_no_longer_than_asked() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    let mut source = StoreSource::new(Arc::clone(&store), tracks(&writing), Pressure::Everything);
    source.begin(&begin_at(vec![])).expect("begins");
    assert!(next(&mut source, Duration::ZERO).is_pending(), "nothing is written");
    assert_eq!(source.wake_at(), None, "nothing waits");
    writing.step();
    let seen = Duration::from_millis(5);
    assert!(next(&mut source, seen).is_pending(), "the open items wait for more");
    assert_eq!(source.wake_at(), Some(seen + DELAY_MAX), "until they have waited long enough");
    let mut due = BTreeSet::new();
    while let Poll::Ready(Some(Supply::Block(block))) = next(&mut source, seen + DELAY_MAX) {
        due.insert((block.track.get(), block.next_item.get()));
    }
    assert_eq!(due, BTreeSet::from([(3, 40), (7, 17)]), "the samples and the events written");
    assert!(next(&mut source, seen + DELAY_MAX).is_pending(), "no more is there");
    assert_eq!(source.wake_at(), None, "nothing waits any more");
}

#[test]
fn a_reader_that_stands_still_costs_the_writer_nothing() {
    let with = memory();
    let mut writing = Writing::begin(&with);
    let mut source = StoreSource::new(Arc::clone(&with), tracks(&writing), Pressure::Everything);
    source.begin(&begin_at(vec![])).expect("begins");
    // on this thread alone: a writer that waited for the source would never return
    (0..STEPS).for_each(|_| writing.step());
    writing.close(CloseAs::Closed);
    assert!(next(&mut source, Duration::ZERO).is_ready(), "the source looks and gives its first block");
    let [reader] = with.readers().try_into().expect("one cursor reads the store");
    assert_eq!((reader.run, reader.pressure), (writing.run, Pressure::Everything), "the source's cursor");
    let behind: u64 = reader.tracks.iter().map(TrackLag::behind).sum();
    assert!(behind > 1000, "{behind} items behind, of 510 events and 1200 samples");
    drop(source);
    assert_eq!(with.readers(), vec![], "gone with its source");
    let ids = (writing.events, writing.iq);
    let run = writing.run;
    let without = memory();
    let mut writing = Writing::begin(&without);
    (0..STEPS).for_each(|_| writing.step());
    writing.close(CloseAs::Closed);
    assert_eq!(held(&with, run, ids), held(&without, writing.run, ids), "the recording is the same");
}

#[test]
fn an_item_not_there_yet_is_refused() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    writing.step();
    let mut source = StoreSource::new(Arc::clone(&store), tracks(&writing), Pressure::Everything);
    let ahead = Next { track: TrackNum::new(3), item: ItemNum::new(41), known_to: None };
    let refused = source.begin(&begin_at(vec![ahead]));
    let there = ItemNum::ZERO..ItemNum::new(40);
    assert!(
        matches!(&refused, Err(SourceError::Position { asked, there: t, .. }) if asked.get() == 41 && *t == there),
        "40 samples are there: {refused:?}"
    );
}

#[test]
fn an_aborted_run_ends_its_tracks_as_failed() {
    let store = memory();
    let mut writing = Writing::begin(&store);
    writing.close(CloseAs::Aborted { why: "the cable is out" });
    let mut source = StoreSource::new(Arc::clone(&store), tracks(&writing), Pressure::Everything);
    source.begin(&begin_at(vec![])).expect("begins");
    let Poll::Ready(Some(Supply::End(end))) = next(&mut source, Duration::ZERO) else {
        panic!("the tracks are empty and have ended");
    };
    assert_eq!(end.how, HowOwned::Failed("the cable is out".into()), "with the reason of the run");
}

#[test]
fn a_feed_that_ends_halfway_leaves_a_run_that_says_so() {
    let (from, into) = (memory(), memory());
    let mut writing = Writing::begin(&from);
    writing.step();
    let mut feed = Feed::new(1, &from, tracks(&writing), &into);
    assert!(!feed.go(), "the run is still written");
    let copy = feed.sink.writer().id();
    let closed = feed.sink.close(FeedEnd::Stopped { why: "the module ended" }).expect("the copy closes");
    assert_eq!(closed.id, copy, "the run of the sink");
    let mut again = StoreSource::new(
        Arc::clone(&into),
        tracks(&writing)
            .into_iter()
            .map(|t| StoreTrack { run: copy, first_item: ItemNum::ZERO, ..t })
            .collect(),
        Pressure::Everything,
    );
    again.begin(&begin_at(vec![])).expect("the copy reads");
    let mut failed = 0;
    while let Poll::Ready(Some(supply)) = next(&mut again, Duration::ZERO) {
        if let Supply::End(end) = supply {
            assert_eq!(end.how, HowOwned::Failed("the module ended".into()), "why it stopped");
            failed += 1;
        }
    }
    assert_eq!(failed, 2, "both tracks");
}
