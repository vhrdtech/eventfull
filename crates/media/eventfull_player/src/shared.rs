//! What the player and its reader threads share: the picture queue and its orders, the sound order, thumbnails.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use eventfull_picture::Picture;
use eventfull_sound::SoundShape;
use eventfull_store::ReadWait;
use eventfull_time::Tick;
use logweaver_marks::{AsyncSpan, Pulled};

use crate::audio::{Gate, SoundFeed};
use crate::away::Away;
use crate::readers::{samples_before, samples_within};
use crate::renew::Reading;

/// A picture of the video with its place: what the frame view shows.
///
/// A picture of the fast video ([FastVideo](crate::FastVideo)) stands for every frame of the video its own frame
/// spans: from [OnScreen::ordinal], the frame on screen at its start, through [OnScreen::last].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnScreen {
    /// Its ordinal in the frame index.
    pub ordinal: u64,
    /// The last frame of the index it stands for: [OnScreen::ordinal] itself for a frame of the video.
    pub last: u64,
    /// Where it starts on the media clock.
    pub start: Tick,
    /// Whether it is a keyframe of the video; false for a picture of the fast video.
    pub keyframe: bool,
    /// Whether it is a picture of the fast video.
    pub fast: bool,
    /// Whether it stands in for the frames it stands for: a picture of the fast video, or a keyframe shown as a
    /// scrub's preview of the frames after it. The video's own frame replaces it once decoded.
    pub stand_in: bool,
    /// Its picture, one `Arc` per frame decoded.
    pub picture: Arc<Picture>,
}

impl OnScreen {
    /// Whether it stands for frame `ordinal` of the index.
    pub fn stands_for(&self, ordinal: u64) -> bool {
        (self.ordinal..=self.last).contains(&ordinal)
    }
}

/// Which reader failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderKind {
    /// The picture reader.
    Picture,
    /// The sound reader.
    Sound,
    /// The thumbnail reader.
    Thumbs,
    /// The fast video's reader.
    Fast,
}

/// A reader's failure to read: it goes on with the next order.
#[derive(Debug, Clone)]
pub struct ReaderFault {
    /// Which reader.
    pub reader: ReaderKind,
    /// What the source said.
    pub cause: Arc<dyn std::error::Error + Send + Sync>,
}

impl core::fmt::Display for ReaderFault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "the {:?} reader failed: {}", self.reader, self.cause)
    }
}

impl std::error::Error for ReaderFault {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.cause)
    }
}

/// What the picture reader is asked to decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PictureOrder {
    /// Nothing.
    Idle,
    /// The frame on screen at `at`.
    Exact { at: Tick },
    /// A stand-in for the frame at `at`, decoded fast: the fast video's picture with `fast`, else the video's keyframe
    /// before it.
    Preview { at: Tick, fast: bool },
    /// Frames on from `from`, backward when `reverse`, at `pace`.
    Play { from: Tick, reverse: bool, pace: Pace },
}

impl PictureOrder {
    /// Whether the fast video's reader decodes it; the picture reader decodes every other.
    pub(crate) fn is_fast(self) -> bool {
        matches!(self, Self::Play { pace: Pace::Fast, .. } | Self::Preview { fast: true, .. })
    }
}

/// Which frames play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Every frame of the video.
    Every,
    /// Keyframes of the video only, about one per `stride` frames.
    Keyframes { stride: u64 },
    /// Every frame of the fast video.
    Fast,
}

pub(crate) struct Pictures {
    pub(crate) generation: u64,
    pub(crate) order: PictureOrder,
    /// Decoded frames of this generation in the order they show.
    pub(crate) queue: VecDeque<OnScreen>,
    /// The reader finished this generation's order, or caught up with the index and waits for it to grow.
    pub(crate) done: bool,
    /// The index's length the reader waits to grow past, for frames it has not indexed yet.
    pub(crate) awaits_index: Option<u64>,
    /// The length of the index the order's reader reads, as the player last read it: the fast video's for fast play.
    pub(crate) index_len: u64,
    pub(crate) on_screen: Option<OnScreen>,
    pub(crate) fault: Option<ReaderFault>,
    /// The number of the fast video given last: its reader serves the fast orders, an earlier one's reader ends.
    pub(crate) fast: u64,
    /// Where the last frame queued of this generation starts: a reader whose bytes were away reads on after it.
    pub(crate) pushed_at: Option<Tick>,
    /// The order's reader lacked bytes of another PC and has queued no frame since.
    pub(crate) stalled: bool,
    /// The seek the order under way serves: it ends at its first frame queued. One replaced by a newer order is
    /// recorded as dropped.
    pub(crate) seek: Option<AsyncSpan>,
    /// The seek the next order serves.
    pub(crate) next_seek: Option<AsyncSpan>,
    /// What the picture reader's reads wait in; none over files of this PC.
    pub(crate) wait: Option<ReadWait>,
    /// What the fast video's reader's reads wait in.
    pub(crate) fast_wait: Option<ReadWait>,
    pub(crate) stopped: bool,
}

/// A queue's length as a gauge records it.
fn gauge(len: usize) -> i64 {
    i64::try_from(len).unwrap_or(i64::MAX)
}

impl Pictures {
    /// Whether the order's reader lacks bytes of another PC now.
    pub(crate) fn lacks(&self) -> bool {
        let wait = if self.order.is_fast() { &self.fast_wait } else { &self.wait };
        !self.done && (self.stalled || wait.as_ref().is_some_and(ReadWait::is_waiting))
    }

    /// Ends the seek under way: its frame is queued, or there is none to queue.
    pub(crate) fn end_seek(&mut self) {
        if let Some(seek) = self.seek.take() {
            seek.end();
        }
    }

    /// Ends the reads that wait, for an order nobody wants any more.
    fn end_waits(&self) {
        self.wait.iter().chain(&self.fast_wait).for_each(ReadWait::end);
    }
}

pub(crate) struct SoundOrder {
    pub(crate) generation: u64,
    /// The renewal of its sound asked last, 0 for the order as given.
    pub(crate) renewal: u64,
    pub(crate) from: Option<Tick>,
    /// The feed of the device that plays it; none while there is no device.
    pub(crate) feed: Option<SoundFeed>,
    /// How many times real time the sound plays, forward.
    pub(crate) times: u8,
    /// The live extent's end: the reader reads the source up to it and waits there for it to move on. None while the
    /// extent is not live: the reader reads on to the source's end.
    pub(crate) edge: Option<Tick>,
    /// The extent is live: where the source has no sound before the edge the reader gives silence, and looks again.
    pub(crate) live: bool,
    /// The feed's gate is shut: play that stands goes on once the feed holds enough, which the host is told.
    pub(crate) gated: bool,
    /// The reader lacked bytes of another PC and has given the feed nothing since.
    pub(crate) stalled: bool,
    /// What the reader's reads wait in; none over files of this PC.
    pub(crate) wait: Option<ReadWait>,
    pub(crate) stopped: bool,
}

impl SoundOrder {
    /// What the sound reader reads for it.
    pub(crate) fn reading(&self) -> Reading {
        Reading { generation: self.generation, renewal: self.renewal }
    }

    /// Samples the device takes of it before its edge, in `shape`; none without sound or an edge.
    fn samples_to_edge(&self, shape: SoundShape) -> Option<u64> {
        let source = samples_before(shape, self.from?, self.edge?);
        Some(source.div_ceil(u64::from(self.times.max(1))))
    }

    /// Whether the reader lacks bytes of another PC now.
    pub(crate) fn lacks(&self) -> bool {
        self.from.is_some() && (self.stalled || self.wait.as_ref().is_some_and(ReadWait::is_waiting))
    }
}

pub(crate) struct Thumbs {
    /// Newest first: (ordinal, height).
    pub(crate) requests: VecDeque<(u64, u32)>,
    pub(crate) kept: HashMap<(u64, u32), Arc<Picture>>,
    /// Keys of `kept`, oldest first.
    pub(crate) order: VecDeque<(u64, u32)>,
    /// What the reader's reads wait in; none over files of this PC.
    pub(crate) wait: Option<ReadWait>,
    pub(crate) stopped: bool,
}

/// Called from a reader thread when a picture arrives, so the host repaints.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Shared {
    pub(crate) pictures: Mutex<Pictures>,
    /// A new order, room in the queue or a stop: the picture reader waits on it.
    pub(crate) picture_order: Condvar,
    /// A frame pushed, an order done or a stop: [Player::wait_ready](crate::Player::wait_ready) and the thumbnail
    /// reader wait on it.
    pub(crate) pushed: Condvar,
    pub(crate) sound: Mutex<SoundOrder>,
    pub(crate) sound_order: Condvar,
    pub(crate) thumbs: Mutex<Thumbs>,
    pub(crate) thumb_asked: Condvar,
    /// The sound was renewed and no source has given sound since: once one does, the sound reader's fault is over.
    pub(crate) sound_retried: AtomicBool,
    /// The playhead as the player last read its clock: a reader behind it skips ahead.
    pub(crate) playhead: AtomicI64,
    pub(crate) repaint: Option<Repaint>,
    /// The files of another PC the sources read; none for files of this PC.
    pub(crate) away: Option<Away>,
}

impl Shared {
    pub(crate) fn new(feed: Option<SoundFeed>, repaint: Option<Repaint>, away: Option<Away>) -> Self {
        let wait = || away.as_ref().map(Away::wait);
        Self {
            pictures: Mutex::new(Pictures {
                generation: 0,
                order: PictureOrder::Idle,
                queue: VecDeque::new(),
                done: true,
                awaits_index: None,
                index_len: 0,
                on_screen: None,
                fault: None,
                fast: 0,
                pushed_at: None,
                stalled: false,
                seek: None,
                next_seek: None,
                wait: wait(),
                fast_wait: None,
                stopped: false,
            }),
            picture_order: Condvar::new(),
            pushed: Condvar::new(),
            sound: Mutex::new(SoundOrder {
                generation: 0,
                renewal: 0,
                from: None,
                feed,
                times: 1,
                edge: None,
                live: false,
                gated: false,
                stalled: false,
                wait: wait(),
                stopped: false,
            }),
            sound_order: Condvar::new(),
            thumbs: Mutex::new(Thumbs {
                requests: VecDeque::new(),
                kept: HashMap::new(),
                order: VecDeque::new(),
                wait: wait(),
                stopped: false,
            }),
            thumb_asked: Condvar::new(),
            sound_retried: AtomicBool::new(false),
            playhead: AtomicI64::new(0),
            repaint,
            away,
        }
    }

    /// The lengths of the readers' queues, read at each drain of the marks, until the handles drop.
    pub(crate) fn gauges(shared: &Arc<Self>) -> [Pulled; 3] {
        let (pictures, sound, thumbs) = (Arc::clone(shared), Arc::clone(shared), Arc::clone(shared));
        [
            logweaver_marks::pull("player.queue.pictures", move || gauge(pictures.pictures().queue.len())),
            logweaver_marks::pull("player.queue.sound", move || gauge(sound.feed().map_or(0, |f| f.available()))),
            logweaver_marks::pull("player.queue.thumbs", move || gauge(thumbs.thumbs().requests.len())),
        ]
    }

    pub(crate) fn pictures(&self) -> MutexGuard<'_, Pictures> {
        self.pictures.lock().expect("the picture queue's lock is not poisoned")
    }

    pub(crate) fn sound(&self) -> MutexGuard<'_, SoundOrder> {
        self.sound.lock().expect("the sound order's lock is not poisoned")
    }

    /// The feed of the sound device; none without one.
    pub(crate) fn feed(&self) -> Option<SoundFeed> {
        self.sound().feed.clone()
    }

    pub(crate) fn thumbs(&self) -> MutexGuard<'_, Thumbs> {
        self.thumbs.lock().expect("the thumbnails' lock is not poisoned")
    }

    pub(crate) fn playhead(&self) -> Tick {
        Tick(self.playhead.load(Ordering::Acquire))
    }

    pub(crate) fn repaint(&self) {
        if let Some(r) = &self.repaint {
            r();
        }
    }

    /// Gives the picture reader a new order: the queue empties and a new generation starts.
    pub(crate) fn order_pictures(&self, order: PictureOrder) -> u64 {
        let mut p = self.pictures();
        p.generation += 1;
        p.order = order;
        p.queue.clear();
        p.done = order == PictureOrder::Idle;
        p.awaits_index = None;
        p.pushed_at = None;
        p.stalled = false;
        p.seek = p.next_seek.take();
        // under the lock the reader takes an order in, so it ends no read of the new one
        p.end_waits();
        let generation = p.generation;
        drop(p);
        self.picture_order.notify_all();
        self.pushed.notify_all();
        generation
    }

    /// Wakes the readers that lack bytes: some came, or the link was lost or is back.
    pub(crate) fn arrived(&self) {
        self.picture_order.notify_all();
        self.sound_order.notify_all();
        self.thumb_asked.notify_all();
        self.repaint();
    }

    /// Gives the sound reader a new order: sound from `from` at `times` real time, or none. With `gate` the feed gives
    /// the device nothing of it before [SoundFeed::open_gate].
    pub(crate) fn order_sound(&self, from: Option<Tick>, times: u8, gate: Gate) -> u64 {
        let mut s = self.sound();
        s.generation += 1;
        let generation = s.generation;
        s.renewal = 0;
        s.from = from;
        s.times = times;
        s.gated = gate == Gate::Shut;
        if let Some(feed) = &s.feed {
            feed.restart(generation, from.is_some(), gate, s.samples_to_edge(feed.shape()));
        }
        s.stalled = false;
        if let Some(wait) = &s.wait {
            wait.end();
        }
        drop(s);
        self.sound_order.notify_all();
        generation
    }

    /// Gives the sound reader the feed of another device, with no sound ordered: what it reads for the old one ends.
    pub(crate) fn give_feed(&self, feed: SoundFeed) {
        let old = self.sound().feed.replace(feed);
        if let Some(old) = old {
            old.stop();
        }
        self.order_sound(None, 1, Gate::Open);
    }

    /// Drops the sound before `next` of the order of `generation`, kept from the device by a shut gate, as far as the feed
    /// holds it: the tick of the first sample left. None after another order.
    pub(crate) fn pass_sound(&self, generation: u64, next: Tick) -> Option<Tick> {
        let mut s = self.sound();
        let (from, feed) = (s.from.filter(|_| s.generation == generation)?, s.feed.clone()?);
        let times = u64::from(s.times.max(1));
        let passed = feed.pass(generation, samples_within(feed.shape(), from, next) / times);
        let left = i64::try_from(passed.saturating_mul(times)).ok()?;
        s.from = feed.shape().tick_of(from, left);
        s.from
    }

    /// Asks the sound reader to open its source anew for the order of `generation`, once it is done with a renewal it
    /// reads; it waits for neither the reader nor the device.
    pub(crate) fn renew_sound(&self, generation: u64) {
        let mut s = self.sound();
        let Some(feed) = s.feed.clone() else { return };
        if s.generation != generation || s.from.is_none() {
            return;
        }
        s.renewal += 1;
        if feed.renew(generation, s.renewal) {
            // under the lock the reader takes a renewal in, so it ends no read of the new one
            s.stalled = false;
            s.wait.iter().for_each(ReadWait::end);
        }
        drop(s);
        self.sound_order.notify_all();
    }

    /// The sound's source gave sound: the fault a renewal was to mend is over.
    pub(crate) fn sound_works(&self) {
        if self.sound_retried.swap(false, Ordering::AcqRel) {
            let mut p = self.pictures();
            if p.fault.as_ref().is_some_and(|f| f.reader == ReaderKind::Sound) {
                p.fault = None;
            }
        }
    }

    /// Tells the sound reader the live extent's end, none for an extent that is not live; a reader waiting there
    /// reads on. `live` says whether the extent is.
    pub(crate) fn set_edge(&self, edge: Option<Tick>, live: bool) {
        let mut s = self.sound();
        s.live = live;
        if s.edge == edge {
            return;
        }
        s.edge = edge;
        // under the order's lock, before the reader looks at the new end: a device waiting for the reader waits on
        if let Some(feed) = &s.feed {
            feed.edge_moved(s.samples_to_edge(feed.shape()));
        }
        drop(s);
        self.sound_order.notify_all();
    }

    pub(crate) fn fault(&self, fault: ReaderFault) {
        self.pictures().fault = Some(fault);
    }

    /// Stops every reader: each returns from its wait and ends.
    pub(crate) fn stop(&self) {
        let mut p = self.pictures();
        p.stopped = true;
        p.end_waits();
        drop(p);
        self.picture_order.notify_all();
        self.pushed.notify_all();
        let mut s = self.sound();
        s.stopped = true;
        s.wait.iter().for_each(ReadWait::end);
        let feed = s.feed.clone();
        drop(s);
        self.sound_order.notify_all();
        if let Some(feed) = feed {
            feed.stop();
        }
        let mut t = self.thumbs();
        t.stopped = true;
        t.wait.iter().for_each(ReadWait::end);
        drop(t);
        self.thumb_asked.notify_all();
    }
}
