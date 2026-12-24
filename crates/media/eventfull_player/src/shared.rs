//! What the player and its reader threads share: the picture queue and its orders, the sound order, thumbnails.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use eventfull_picture::Picture;
use eventfull_time::Tick;

use crate::audio::SoundFeed;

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
    pub(crate) stopped: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SoundOrder {
    pub(crate) generation: u64,
    pub(crate) from: Option<Tick>,
    /// How many times real time the sound plays, forward.
    pub(crate) times: u8,
    /// The live extent's end: the reader reads the source up to it and waits there for it to move on. None while the
    /// extent is not live: the reader reads on to the source's end.
    pub(crate) edge: Option<Tick>,
    pub(crate) stopped: bool,
}

pub(crate) struct Thumbs {
    /// Newest first: (ordinal, height).
    pub(crate) requests: VecDeque<(u64, u32)>,
    pub(crate) kept: HashMap<(u64, u32), Arc<Picture>>,
    /// Keys of `kept`, oldest first.
    pub(crate) order: VecDeque<(u64, u32)>,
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
    pub(crate) feed: Option<SoundFeed>,
    /// The playhead as the player last read its clock: a reader behind it skips ahead.
    pub(crate) playhead: AtomicI64,
    pub(crate) repaint: Option<Repaint>,
}

impl Shared {
    pub(crate) fn new(feed: Option<SoundFeed>, repaint: Option<Repaint>) -> Self {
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
                stopped: false,
            }),
            picture_order: Condvar::new(),
            pushed: Condvar::new(),
            sound: Mutex::new(SoundOrder { generation: 0, from: None, times: 1, edge: None, stopped: false }),
            sound_order: Condvar::new(),
            thumbs: Mutex::new(Thumbs {
                requests: VecDeque::new(),
                kept: HashMap::new(),
                order: VecDeque::new(),
                stopped: false,
            }),
            thumb_asked: Condvar::new(),
            feed,
            playhead: AtomicI64::new(0),
            repaint,
        }
    }

    pub(crate) fn pictures(&self) -> MutexGuard<'_, Pictures> {
        self.pictures.lock().expect("the picture queue's lock is not poisoned")
    }

    pub(crate) fn sound(&self) -> MutexGuard<'_, SoundOrder> {
        self.sound.lock().expect("the sound order's lock is not poisoned")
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
        let generation = p.generation;
        drop(p);
        self.picture_order.notify_all();
        self.pushed.notify_all();
        generation
    }

    /// Gives the sound reader a new order: sound from `from` at `times` real time, or none.
    pub(crate) fn order_sound(&self, from: Option<Tick>, times: u8) -> u64 {
        let mut s = self.sound();
        s.generation += 1;
        let generation = s.generation;
        if let Some(feed) = &self.feed {
            feed.restart(generation, from.is_some());
        }
        s.from = from;
        s.times = times;
        drop(s);
        self.sound_order.notify_all();
        generation
    }

    /// Tells the sound reader the live extent's end, none for an extent that is not live; a reader waiting there
    /// reads on.
    pub(crate) fn set_edge(&self, edge: Option<Tick>) {
        let mut s = self.sound();
        if s.edge == edge {
            return;
        }
        s.edge = edge;
        // under the order's lock, before the reader looks at the new end: a device waiting for the reader waits on
        if let Some(feed) = &self.feed {
            feed.edge_moved();
        }
        drop(s);
        self.sound_order.notify_all();
    }

    pub(crate) fn fault(&self, fault: ReaderFault) {
        self.pictures().fault = Some(fault);
    }

    /// Stops every reader: each returns from its wait and ends.
    pub(crate) fn stop(&self) {
        self.pictures().stopped = true;
        self.picture_order.notify_all();
        self.pushed.notify_all();
        self.sound().stopped = true;
        self.sound_order.notify_all();
        if let Some(feed) = &self.feed {
            feed.stop();
        }
        self.thumbs().stopped = true;
        self.thumb_asked.notify_all();
    }
}
