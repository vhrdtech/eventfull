//! Any order of news, acknowledgements, breaks and resumes gives each item once, in order (FEED-2).

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::convert::Infallible;
use std::io::Write as _;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{
    Begin, CutLimits, CutPart, Cutter, EventBatch, EventItems, FeedReader, LinkOptions, MemoryEnd, MemoryLink, News, ReadError,
    ReadItems as _, Receiver, SampleBatch, SendError, Sender, Source, Supply, SupplyBlock, TrackForm,
};
use eventfull_feed_api::{EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits, Mark, Next, RunId};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::{
    ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, DescribeOwned, ItemNum, Magnitude, MapSegment, Ratio64, Segment, SeriesGrid,
    TrackNum, track_key,
};

use crate::made::{made, record, track};
use crate::sender::Woken;

/// The tracks: events, samples, events, samples.
const TRACKS: usize = 4;
/// The clocks that are mapped to the clock of the tracks, by maps that change
const MAPPED: usize = 2;
/// The changes of a recording
const CHANGES: u32 = 60;
/// The sample at which a new stretch starts
const STRETCH: u64 = 60;
/// Far more than a feed of these sizes takes
const STEPS_MAX: u32 = 200_000;

/// Numbers by a seed (splitmix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number of `range`, which is not empty.
    fn of(&mut self, range: Range<u64>) -> u64 {
        range.start + self.next() % (range.end - range.start)
    }

    /// One of `n` places.
    fn at(&mut self, n: usize) -> usize {
        usize::try_from(self.of(0..wide(n))).expect("below a usize")
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.of(0..100) < percent
    }

    fn micros(&mut self, range: Range<u64>) -> Duration {
        Duration::from_micros(self.of(range))
    }
}

fn wide(n: usize) -> u64 {
    u64::try_from(n).expect("a usize fits")
}

fn is_events(at: usize) -> bool {
    at.is_multiple_of(2)
}

fn number(at: usize) -> TrackNum {
    track(u32::try_from(at + 1).expect("small"))
}

/// The place of track `number`.
fn place(number: TrackNum) -> usize {
    usize::try_from(number.get()).expect("small") - 1
}

/// The clock and the tracks. The later two are the first two under other names.
fn definitions() -> Vec<DescribeOwned> {
    let mut all = made().definitions;
    for (at, name) in [(2, "more events"), (3, "more iq")] {
        let mut like = all[at - 1].clone();
        let DescribeOwned::Track(def) = &mut like else {
            panic!("a clock and two tracks are made")
        };
        def.number = number(at);
        def.key = track_key(0xfeed, &[Segment::Name(name)]);
        all.push(like);
    }
    all
}

/// The number of the mapped clock at `at`.
fn clock_number(at: usize) -> ClockNum {
    ClockNum::new(u32::try_from(at + 2).expect("small"))
}

/// The mapped clock at `at`.
fn clock_of(at: usize) -> DescribeOwned {
    let Some(DescribeOwned::Clock(def)) = made().definitions.into_iter().next() else {
        panic!("a clock is made first")
    };
    DescribeOwned::Clock(ClockDefOwned {
        number: clock_number(at),
        key: ClockKey::new(wide(at + 2)),
        ..def
    })
}

/// Its map after `version` changes.
fn map_of(at: usize, version: u32) -> DescribeOwned {
    let segment = MapSegment::new(0, None, 1000 + i64::from(version), Ratio64::ONE, 0).expect("a segment");
    DescribeOwned::Map(ClockMapOwned {
        from: clock_number(at),
        to: ClockNum::new(1),
        segments: vec![segment],
    })
}

/// The bytes of all definitions, of the maps between two clocks only the longest: what one attach takes at most.
fn definitions_len() -> usize {
    let len = |d: &DescribeOwned| record(d).len();
    let mapped = |at| {
        let longest = (0..=CHANGES).map(|version| len(&map_of(at, version))).max();
        len(&clock_of(at)) + longest.expect("some versions")
    };
    definitions().iter().map(len).sum::<usize>() + (0..MAPPED).map(mapped).sum::<usize>()
}

/// The tick of item `item`, which grows with it.
fn tick_of(at: usize, item: u64) -> i64 {
    let tick = match (is_events(at), item < STRETCH) {
        (true, _) => item * 10,
        (false, true) => item * 8,
        (false, false) => 9000 + (item - STRETCH) * 8,
    };
    i64::try_from(tick).expect("small")
}

fn grid_of(item: u64) -> SeriesGrid {
    let from = if item < STRETCH { 0 } else { STRETCH };
    SeriesGrid::start(from, tick_of(1, from), Magnitude::ONE)
}

/// Events `range` of the track at `at`. Each says by its payload which it is.
fn events_of(at: usize, range: Range<u64>) -> EventItems {
    let mut out = EventItems::default();
    for item in range {
        let start = tick_of(at, item);
        let small = u32::try_from(item).expect("small");
        let payload: Vec<u8> = (0..item % 5).flat_map(|_| [small.to_le_bytes(), number(at).get().to_le_bytes()].concat()).collect();
        out.starts.push(start);
        out.ends.push(start + i64::from(small % 4));
        out.flags.push(small % 3);
        out.lengths.push(u32::try_from(payload.len()).expect("small"));
        out.payload.extend(payload);
    }
    out
}

/// Samples `range` of the track at `at`, two channels: the number of the sample, and that of the track.
fn samples_of(at: usize, range: Range<u64>) -> Vec<i16> {
    let channel = |n: u64| i16::try_from(n).expect("small");
    range.flat_map(|item| [channel(item), channel(wide(at))]).collect()
}

/// A track while it is recorded.
#[derive(Default)]
struct Line {
    items: u64,
    /// Items that are gone again
    lost: BTreeSet<u64>,
    late: u64,
    how: Option<HowOwned>,
    /// Up to where the other side has it, as the source was told
    held: u64,
}

/// What is recorded while a feed carries it.
#[derive(Default)]
struct Recording {
    lines: [Line; TRACKS],
    /// How often each map changed
    maps: [u32; MAPPED],
    waiting: Option<Waker>,
}

impl Recording {
    fn changed(&mut self) {
        if let Some(task) = self.waiting.take() {
            task.wake();
        }
    }

    /// One change of one track that still runs, or of a map while one does.
    fn change(&mut self, random: &mut Random) {
        if random.chance(15) && self.lines.iter().any(|l| l.how.is_none()) {
            self.maps[random.at(MAPPED)] += 1;
            self.changed();
            return;
        }
        let line = &mut self.lines[random.at(TRACKS)];
        if line.how.is_some() {
            return;
        }
        match random.of(0..20) {
            0..14 => line.items += random.of(1..25),
            14..17 if line.items > 0 => {
                let from = random.of(0..line.items);
                line.lost.extend(from..=random.of(from..line.items));
            }
            19 if random.chance(20) => line.end(random),
            _ => line.late += random.of(1..4),
        }
        self.changed();
    }

    fn end(&mut self, random: &mut Random) {
        for line in self.lines.iter_mut().filter(|l| l.how.is_none()) {
            line.end(random);
        }
        self.changed();
    }
}

impl Line {
    fn end(&mut self, random: &mut Random) {
        self.how = Some(match random.of(0..3) {
            0 => HowOwned::Finished,
            1 => HowOwned::Cancelled,
            _ => HowOwned::Failed("the disk is full".into()),
        });
    }
}

/// Where a source is in one track.
#[derive(Default)]
struct Way {
    next: u64,
    late: u64,
    ended: bool,
    /// Since when it waits for more items to fill a block
    waits_since: Option<Duration>,
}

/// Supplies a [Recording], cut in another way at each attempt.
struct LiveSource {
    recording: Rc<RefCell<Recording>>,
    random: Random,
    definitions: Vec<DescribeOwned>,
    ways: [Way; TRACKS],
    /// The version of each map given since the last begin
    mapped: [Option<u32>; MAPPED],
    ready: VecDeque<Supply>,
    cutter: Cutter,
    delay_max: Duration,
}

impl LiveSource {
    fn new(recording: Rc<RefCell<Recording>>, seed: u64) -> Self {
        Self {
            recording,
            random: Random(seed),
            definitions: definitions(),
            ways: Default::default(),
            mapped: [None; MAPPED],
            ready: VecDeque::new(),
            cutter: Cutter::new(CutLimits::of(&Limits::DEFAULT)),
            delay_max: Duration::ZERO,
        }
    }

    /// Makes ready the maps that changed, each clock before its first.
    fn maps(&mut self) {
        let recording = Rc::clone(&self.recording);
        for (at, version) in recording.borrow().maps.iter().enumerate() {
            let given = self.mapped[at].replace(*version);
            let clock = given.is_none().then(|| clock_of(at));
            let map = (given != Some(*version)).then(|| map_of(at, *version));
            let new = clock.iter().chain(&map).map(|d| Supply::Define(Arc::from(record(d))));
            self.ready.extend(new);
        }
    }

    /// Makes ready what track `at` has to say next, if anything.
    fn some_of(&mut self, at: usize, now: Duration) {
        let recording = Rc::clone(&self.recording);
        let recording = recording.borrow();
        let (line, way) = (&recording.lines[at], &mut self.ways[at]);
        if way.ended {
            return;
        }
        let from = way.next;
        if from == line.items {
            if way.late < line.late {
                way.late = line.late;
                self.ready.push_back(Supply::Late(Late { track: number(at), items: line.late }));
            } else if let Some(how) = &line.how {
                way.ended = true;
                self.ready
                    .push_back(Supply::End(EndOwned { track: number(at), items: ItemNum::new(from), how: how.clone() }));
            }
            return;
        }
        let gone = (from..line.items).take_while(|i| line.lost.contains(i)).count();
        if gone > 0 {
            way.waits_since = None;
            way.next += wide(gone);
            self.ready.push_back(Supply::Gap(Gap {
                track: number(at),
                first_item: ItemNum::new(from),
                items: wide(gone),
                cause: GapCause::MemoryLimit,
            }));
            return;
        }
        let stretch = if !is_events(at) && from < STRETCH { STRETCH } else { u64::MAX };
        let until = (from..line.items.min(stretch)).find(|i| line.lost.contains(i)).unwrap_or(line.items.min(stretch));
        let since = *way.waits_since.get_or_insert(now);
        if line.how.is_none() && until - from < 20 && now < since + self.delay_max {
            return;
        }
        way.waits_since = None;
        let until = self.random.of(from..until) + 1;
        way.next = until;
        self.cut(at, from..until);
        if self.random.chance(50) {
            self.ready.push_back(Supply::Mark(Mark { track: number(at), until: Tick(tick_of(at, until)) }));
        }
        let way = &mut self.ways[at];
        if self.random.chance(30) {
            way.late = line.late;
            self.ready.push_back(Supply::Late(Late { track: number(at), items: line.late }));
        }
    }

    fn cut(&mut self, at: usize, range: Range<u64>) {
        let form = TrackForm::read(&record(&self.definitions[at + 1])).expect("a track that a feed carries");
        let first = ItemNum::new(range.start);
        let cut = if is_events(at) {
            self.cutter.events(&form, first, &events_of(at, range))
        } else {
            self.cutter.samples(&form, (first, grid_of(range.start)), &samples_of(at, range))
        };
        self.ready.extend(cut.expect("items that cut").into_iter().map(|part| match part {
            CutPart::Block(block) => Supply::Block(block),
            CutPart::TooLarge { track, items } => panic!("track {track:?}: items {items:?} are small"),
        }));
    }
}

impl Source for LiveSource {
    type Error = Infallible;

    fn begin(&mut self, begin: &Begin) -> Result<(), Infallible> {
        let mut recording = self.recording.borrow_mut();
        for (at, line) in recording.lines.iter_mut().enumerate() {
            let next = begin.go_on.iter().find(|p| p.track == number(at)).map_or(0, |p| p.item.get());
            assert!(next >= line.held, "track {at}: goes on from {next}, but {} were said to be taken", line.held);
            assert!(next <= line.items, "track {at}: goes on from {next} of {}", line.items);
            line.held = next;
            self.ways[at] = Way { next, ..Way::default() };
        }
        self.ready = self.definitions.iter().map(|d| Supply::Define(Arc::from(record(d)))).collect();
        self.mapped = [None; MAPPED];
        self.cutter = Cutter::new(CutLimits::of(&begin.limits));
        self.delay_max = begin.delay_max;
        Ok(())
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
        if self.ready.is_empty() && self.random.chance(30) {
            self.maps();
        }
        let first = self.random.at(TRACKS);
        for i in 0..TRACKS {
            if !self.ready.is_empty() {
                break;
            }
            self.some_of((first + i) % TRACKS, now);
        }
        if self.ready.is_empty() {
            self.maps();
        }
        if let Some(supply) = self.ready.pop_front() {
            return Poll::Ready(Ok(Some(supply)));
        }
        if self.ways.iter().all(|w| w.ended) {
            return Poll::Ready(Ok(None));
        }
        self.recording.borrow_mut().waiting = Some(cx.waker().clone());
        Poll::Pending
    }

    fn wake_at(&self) -> Option<Duration> {
        self.ways.iter().filter_map(|w| w.waits_since).min().map(|since| since + self.delay_max)
    }

    fn taken(&mut self, next: Next) {
        let at = place(next.track);
        let line = &mut self.recording.borrow_mut().lines[at];
        assert!(line.held < next.item.get(), "track {at}: taken up to {} after {}", next.item.get(), line.held);
        assert!(next.item.get() <= self.ways[at].next, "track {at}: more is taken than was supplied");
        line.held = next.item.get();
    }
}

/// What came of one track.
#[derive(Default)]
struct Came {
    next: u64,
    late: u64,
    mark: Option<i64>,
    /// How it ended in this attach
    how: Option<HowOwned>,
}

/// What came, checked as it comes.
struct Got {
    recording: Rc<RefCell<Recording>>,
    tracks: [Came; TRACKS],
    attach: Attach,
    /// Maps that replaced another one after items came
    maps_replaced: u32,
}

/// What came in this attach.
#[derive(Default)]
struct Attach {
    /// Definitions of the tracks and of their clock
    defined: usize,
    /// Definitions of the mapped clocks
    clocks: usize,
    /// The last version of each map
    maps: [Option<u32>; MAPPED],
    /// Some items came
    items: bool,
}

impl Got {
    fn add(&mut self, news: News) {
        match news {
            News::Define(definition) => self.define(&definition),
            News::Restart(track) => panic!("track {track:?} has one run"),
            News::Events(batch) => self.events(&batch),
            News::Samples(batch) => self.samples(&batch),
            News::Levels(b) => panic!("these tests have no bank: {b:?}"),
            News::Gap(gap) => {
                let next = self.follows(gap.track, gap.first_item, gap.items);
                let lines = &self.recording.borrow().lines;
                let lost = &lines[place(gap.track)].lost;
                assert!((gap.first_item.get()..next).all(|i| lost.contains(&i)), "a gap of items that are there: {gap:?}");
            }
            News::Mark(mark) => {
                let at = place(mark.track);
                let came = &mut self.tracks[at];
                assert!(mark.until.0 <= tick_of(at, came.next), "an item before the mark is still to come: {mark:?}");
                assert!(came.mark.is_none_or(|m| m < mark.until.0), "a mark is news only when it is later: {mark:?}");
                came.mark = Some(mark.until.0);
            }
            News::Late(late) => {
                let came = &mut self.tracks[place(late.track)];
                assert!(came.late < late.items, "a late count is news only when it grew: {late:?}");
                came.late = late.items;
            }
            News::End(end) => {
                let came = &mut self.tracks[place(end.track)];
                assert_eq!(end.items.get(), came.next, "the end counts what came: {end:?}");
                assert_eq!(came.how.replace(end.how), None, "a track ends once");
            }
        }
    }

    fn define(&mut self, definition: &DescribeOwned) {
        match definition {
            DescribeOwned::Map(map) => {
                let at = (0..MAPPED).find(|at| clock_number(*at) == map.from).expect("a mapped clock");
                let recorded = self.recording.borrow().maps[at];
                let version = (0..=recorded).find(|v| map_of(at, *v) == *definition).expect("a map that was recorded");
                let before = self.attach.maps[at].replace(version);
                assert!(before.is_none_or(|b| b < version), "map {at}: version {version} after {before:?}");
                self.maps_replaced += u32::from(before.is_some() && self.attach.items);
            }
            DescribeOwned::Clock(clock) if clock.number != ClockNum::new(1) => {
                let expected = (0..MAPPED).map(clock_of).any(|c| c == *definition);
                assert!(expected, "a clock that was recorded: {definition:?}");
                self.attach.clocks += 1;
            }
            _ => self.attach.defined += 1,
        }
    }

    /// Counts `items` items from `first`; the number of the next one.
    fn follows(&mut self, number: TrackNum, first: ItemNum, items: u64) -> u64 {
        let came = &mut self.tracks[place(number)];
        assert_eq!(first.get(), came.next, "track {}: items follow on", number.get());
        assert_eq!(came.how, None, "track {}: nothing after the end", number.get());
        came.next += items;
        came.next
    }

    fn events(&mut self, batch: &EventBatch) {
        self.attach.items = true;
        let next = self.follows(batch.track, batch.first_item, wide(batch.items.len()));
        let expected = events_of(place(batch.track), batch.first_item.get()..next);
        assert_eq!(batch.items, expected, "the events of their numbers");
    }

    fn samples(&mut self, batch: &SampleBatch) {
        self.attach.items = true;
        let values = batch.values.get::<i16>().expect("the element of the track");
        let first = batch.first_item.get();
        let next = self.follows(batch.track, batch.first_item, wide(values.len() / 2));
        let at = place(batch.track);
        assert_eq!(values, samples_of(at, first..next), "the samples of their numbers");
        assert_eq!((batch.grid, batch.first_tick), (grid_of(first), tick_of(at, first)), "on the grid of their stretch");
    }
}

/// What may happen next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    Send,
    Read,
    Record,
    Time,
}

/// Both ends of a feed over a link. A side is polled only when its task was woken or its time has come: a wake that
/// is missing shows as a feed that hangs.
struct Feed {
    random: Random,
    link: MemoryLink,
    recording: Rc<RefCell<Recording>>,
    /// Changes still to come
    changes: u32,
    /// Breaks still to come once the recording has ended, so that ends are lost too
    late_breaks: u32,
    sender: Sender<LiveSource>,
    near: MemoryEnd,
    send_task: Arc<Woken>,
    reader: FeedReader<MemoryEnd>,
    read_task: Arc<Woken>,
    begin: Begin,
    got: Got,
    breaks: u32,
    /// The reader has the end
    finished: bool,
    /// The sender is done
    sent: bool,
}

fn inputs() -> Vec<Input> {
    let run = RunId { record: [7; 16], nonce: 1 };
    (0..TRACKS)
        .map(|at| Input {
            track: number(at),
            run,
            first_item: ItemNum::ZERO,
            by_module: false,
        })
        .collect()
}

impl Feed {
    fn new(seed: u64) -> Self {
        let mut random = Random(seed);
        let options = LinkOptions {
            frames_max: 1 + random.at(9),
            delay_max: random.micros(0..5000),
            cut_permille: 200,
            break_permille: u32::try_from(random.of(0..12)).expect("small"),
        };
        let link = MemoryLink::new(random.next(), options);
        let small = |n: u64| Fixed::new(u32::try_from(n).expect("small"));
        let limits = Limits {
            frame: small(random.of(64..900)),
            block: small(random.of(1500..4000)),
            // room for one map between two clocks: one that was replaced must not count
            definitions: small(wide(definitions_len())),
            ..Limits::DEFAULT
        };
        let recording = Rc::new(RefCell::new(Recording::default()));
        let mut sender = Sender::new(LiveSource::new(Rc::clone(&recording), random.next()));
        let begin = Begin {
            go_on: vec![],
            limits,
            delay_max: random.micros(0..8000),
            wanted: vec![],
        };
        sender.begin(&begin).expect("the source begins");
        let (near, far) = link.connect();
        let mut receiver = Receiver::new(limits);
        assert!(receiver.begin_inputs(&inputs()).is_empty(), "nothing is held at first");
        let feed = Self {
            changes: CHANGES,
            late_breaks: 3,
            sender,
            near,
            send_task: Arc::default(),
            reader: FeedReader::new(far, receiver),
            read_task: Arc::default(),
            begin,
            got: Got {
                recording: Rc::clone(&recording),
                tracks: Default::default(),
                attach: Attach::default(),
                maps_replaced: 0,
            },
            breaks: 0,
            finished: false,
            sent: false,
            random,
            link,
            recording,
        };
        feed.wake_both();
        feed
    }

    fn wake_both(&self) {
        for task in [&self.send_task, &self.read_task] {
            Waker::from(Arc::clone(task)).wake();
        }
    }

    /// The next time at which something happens by itself.
    fn next_time(&self) -> Option<Duration> {
        let due = self.sender.wake_at().filter(|at| *at > self.link.now());
        [self.link.next_arrival(), due].into_iter().flatten().min()
    }

    fn turns(&self) -> Vec<Turn> {
        let due = self.sender.wake_at().is_some_and(|at| at <= self.link.now());
        [
            (Turn::Send, self.send_task.is_set() || due),
            (Turn::Read, self.read_task.is_set()),
            (Turn::Record, self.changes > 0),
            (Turn::Time, self.next_time().is_some()),
        ]
        .into_iter()
        .filter_map(|(turn, can)| can.then_some(turn))
        .collect()
    }

    /// Runs to the end of every track.
    fn run(&mut self) {
        for _ in 0..STEPS_MAX {
            if self.finished {
                return;
            }
            let late = self.changes == 0;
            if (!late || self.late_breaks > 0) && self.random.chance(if late { 10 } else { 2 }) {
                self.late_breaks -= u32::from(late);
                // half of the time neither side was told before
                if self.random.chance(50) {
                    self.link.break_now();
                } else {
                    self.resume();
                }
            }
            let turns = self.turns();
            assert!(!turns.is_empty(), "the feed hangs: no task is woken and no time is named");
            match turns[self.random.at(turns.len())] {
                Turn::Send => self.send(),
                Turn::Read => self.read(),
                Turn::Record => self.record(),
                Turn::Time => {
                    let at = self.next_time().expect("the turn is there with it");
                    self.link.advance_to(at);
                }
            }
        }
        panic!("the feed does not end in {STEPS_MAX} steps");
    }

    fn record(&mut self) {
        let mut recording = self.recording.borrow_mut();
        self.changes -= 1;
        if self.changes == 0 {
            recording.end(&mut self.random);
        } else {
            recording.change(&mut self.random);
        }
    }

    fn send(&mut self) {
        self.send_task.take();
        let waker = Waker::from(Arc::clone(&self.send_task));
        let sent = self.sender.poll_send(&mut Context::from_waker(&waker), self.link.now(), &mut self.near);
        match sent {
            Poll::Ready(Err(SendError::Broken(_))) => self.resume(),
            Poll::Ready(Err(e)) => panic!("the sender failed: {e:?}"),
            Poll::Ready(Ok(())) => {
                assert!(self.finished, "the sender is done before the other side has the end");
                assert_eq!(self.sender.wake_at(), None, "nothing is left to do");
                self.sent = true;
            }
            Poll::Pending => {
                let at = self.sender.wake_at();
                assert!(at.is_none_or(|at| at > self.link.now()), "a time that is past makes the task spin: {at:?}");
            }
        }
    }

    /// Reads some of what is there.
    fn read(&mut self) {
        self.read_task.take();
        let waker = Waker::from(Arc::clone(&self.read_task));
        for _ in 0..=self.random.at(4) {
            match self.reader.poll_next(&mut Context::from_waker(&waker)) {
                Poll::Ready(Ok(Some(news))) => self.got.add(news),
                Poll::Ready(Ok(None)) => {
                    self.finished = true;
                    return;
                }
                Poll::Ready(Err(ReadError::Broken(_))) => return self.resume(),
                Poll::Ready(Err(e)) => panic!("the receiver refused: {e:?}"),
                Poll::Pending => return,
            }
        }
        // it stopped by itself, so it comes back by itself
        waker.wake();
    }

    /// Goes on over a new link, at times after an attempt that came to nothing.
    fn resume(&mut self) {
        self.breaks += 1;
        for _ in 0..=usize::from(self.random.chance(20)) {
            let (near, far) = self.link.connect();
            self.near = near;
            let positions = self.reader.resume_inputs(far, &inputs());
            self.begin.go_on = positions.iter().map(|p| Next { track: p.track, item: p.next_item, known_to: None }).collect();
            self.sender.begin(&self.begin).expect("the source begins again");
        }
        self.got.attach = Attach::default();
        self.wake_both();
    }

    /// Everything came, and the source knows.
    fn check(&mut self) {
        assert!(self.send_task.is_set(), "the last frame taken wakes the sender");
        self.send();
        assert!(self.sent, "the sender is done");
        let attach = &self.got.attach;
        assert_eq!((attach.defined, attach.clocks), (TRACKS + 1, MAPPED), "each definition once in an attach");
        assert_eq!(attach.maps, self.recording.borrow().maps.map(Some), "the last version of each map");
        for (at, (line, came)) in self.recording.borrow().lines.iter().zip(&self.got.tracks).enumerate() {
            assert_eq!(came.next, line.items, "track {at}: every item");
            assert_eq!(came.late, line.late, "track {at}: the last late count");
            assert_eq!(came.how, line.how, "track {at}: how it ended");
            assert_eq!(line.held, line.items, "track {at}: the source heard that all is taken");
        }
    }
}

/// Names the seed of a run that panics.
struct Seed(u64);

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            writeln!(std::io::stderr(), "failed with seed {}", self.0).ok();
        }
    }
}

#[test]
fn any_order_gives_each_item_once_and_in_order() {
    let mut breaks = 0;
    let mut items = 0;
    for seed in 0..400 {
        let _named = Seed(seed);
        let mut feed = Feed::new(seed);
        feed.run();
        feed.check();
        breaks += feed.breaks;
        items += feed.got.tracks.iter().map(|t| t.next).sum::<u64>();
    }
    assert!(breaks > 400, "the links broke {breaks} times: too few to show anything");
    assert!(items > 40_000, "only {items} items: too few to show anything");
}

/// The maps of a live recording grow with it: each replaces the one before, between the blocks, and at a resume the last
/// one comes again.
#[test]
fn maps_that_change_between_blocks_arrive_in_order() {
    let mut replaced = 0;
    for seed in 1000..1100 {
        let _named = Seed(seed);
        let mut feed = Feed::new(seed);
        feed.run();
        feed.check();
        replaced += feed.got.maps_replaced;
    }
    assert!(replaced > 100, "only {replaced} maps replaced another between blocks: too few to show anything");
}

/// Supplies blocks and gaps of one track, and keeps what it is told.
struct Told {
    supplies: VecDeque<Supply>,
    told: Vec<u64>,
}

impl Source for Told {
    type Error = Infallible;

    fn begin(&mut self, _: &Begin) -> Result<(), Infallible> {
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
        Poll::Ready(Ok(self.supplies.pop_front()))
    }

    fn wake_at(&self) -> Option<Duration> {
        None
    }

    fn taken(&mut self, next: Next) {
        self.told.push(next.item.get());
    }
}

/// Blocks, gaps and marks, by turns of `random`.
fn supplies(random: &mut Random) -> VecDeque<Supply> {
    let mut at = 0;
    let mut out = VecDeque::new();
    for _ in 0..random.of(1..30) {
        let (first_item, items) = (ItemNum::new(at), random.of(1..9));
        out.push_back(match random.of(0..4) {
            0 => Supply::Mark(Mark { track: number(0), until: Tick(tick_of(0, at)) }),
            1 => {
                at += items;
                Supply::Gap(Gap { track: number(0), first_item, items, cause: GapCause::FellBehind })
            }
            _ => {
                at += items;
                Supply::Block(SupplyBlock {
                    track: number(0),
                    first_item,
                    next_item: ItemNum::new(at),
                    bytes: Arc::from(vec![0; 1 + random.at(50)]),
                    known_to: None,
                })
            }
        });
    }
    out
}

/// Acknowledgements in any order, late or twice: the source hears of a block or a gap once, when the frame that completes
/// it is taken. It hears nothing of one that is too high.
#[test]
fn any_acknowledgements_tell_the_source_what_is_whole() {
    let mut cx = Context::from_waker(Waker::noop());
    for seed in 0..500 {
        let _named = Seed(seed);
        let mut random = Random(seed);
        let source = Told { supplies: supplies(&mut random), told: vec![] };
        let limits = Limits { frame: Fixed::new(10), ..Limits::DEFAULT };
        // up to where the track is whole with each frame, if that frame makes something whole
        let mut complete: Vec<Option<u64>> = vec![];
        let ends: Vec<(u64, u64)> = source
            .supplies
            .iter()
            .filter_map(|s| match s {
                Supply::Block(b) => Some((b.first_item.get(), b.next_item.get())),
                _ => None,
            })
            .collect();
        let mut sender = Sender::new(source);
        sender
            .begin(&Begin { go_on: vec![], limits, delay_max: Duration::ZERO, wanted: vec![] })
            .expect("begins");
        let mut most = 0;
        loop {
            if random.chance(60) {
                let Poll::Ready(Ok(frame)) = sender.poll_frame(&mut cx, Duration::ZERO) else {
                    panic!("the source never waits")
                };
                let Some(frame) = frame else { break };
                complete.push(match frame {
                    FrameOwned::Gap(g) => Some(g.first_item.get() + g.items),
                    FrameOwned::Block(p) if p.at.get() + u32::try_from(p.bytes.len()).expect("small") == p.len.get() => {
                        ends.iter().find(|e| e.0 == p.first_item.get()).map(|e| e.1)
                    }
                    _ => None,
                });
            } else {
                let frames = random.of(0..wide(complete.len()) + 1);
                sender.taken(frames).expect("so many were sent");
                most = most.max(usize::try_from(frames).expect("small"));
            }
            let expected: Vec<u64> = complete[..most].iter().flatten().copied().collect();
            assert_eq!(sender.source().told, expected, "after {most} of {} frames", complete.len());
        }
        let sent = wide(complete.len());
        if random.chance(50) {
            sender.taken(sent).expect("so many were sent");
            most = complete.len();
        }
        let told: Vec<u64> = complete[..most].iter().flatten().copied().collect();
        assert_eq!(sender.source().told, told, "what is whole");
        let more = sender.taken(sent + random.of(1..1000));
        assert!(matches!(more, Err(SendError::Broken(_))), "more than was sent: {more:?}");
        assert_eq!(sender.source().told, told, "and nothing more");
    }
}
