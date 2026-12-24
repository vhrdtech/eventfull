//! The reader threads: the picture reader decodes ahead of the playhead, the fast video's reader does too while fast
//! play shows it, the sound reader fills the device's feed, the thumbnail reader decodes the picture lane's tiles while
//! the picture reader is not short of frames.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::task::Poll;

use eventfull_picture::{FrameIndex, FrameRef, FrameShape, PixelFormat, Step, VideoFrame, VideoRead};
use eventfull_sound::{SoundRead, SoundShape, SoundStream};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

use crate::audio::SoundFeed;
use crate::index::{extent_of, keyframe_at_or_after, keyframe_at_or_before};
use crate::settings::PlayerSettings;
use crate::shared::{OnScreen, Pace, PictureOrder, Pictures, ReaderFault, ReaderKind, Shared};
use crate::stretch::Stretch;

type Cause = Arc<dyn std::error::Error + Send + Sync>;

/// What a picture reader reads by: the video's, or the fast video's.
pub(crate) struct PictureJob {
    pub(crate) shared: Arc<Shared>,
    /// The index of the frames it reads.
    pub(crate) index: Arc<dyn FrameIndex>,
    pub(crate) settings: PlayerSettings,
    /// The fast video's reader: the video's index its pictures are placed on, and the number of the fast video it
    /// reads ([Pictures::fast](crate::shared::Pictures::fast)). None for the picture reader and the thumbnail reader.
    pub(crate) fast: Option<(Arc<dyn FrameIndex>, u64)>,
}

/// Why a step of a reader ended early.
enum Halt {
    /// A newer order or a stop: drop the rest.
    Stale,
    /// The source failed.
    Failed(Cause),
}

fn cause<E: std::error::Error + Send + Sync + 'static>(e: E) -> Halt {
    Halt::Failed(Arc::new(e))
}

/// A picture reader: waits for an order it serves, decodes it into the queue, waits again; returns on a stop, and
/// the fast video's reader also once another fast video replaced its own.
///
/// The fast video's reader serves the orders to play at [Pace::Fast], the picture reader every other.
pub(crate) fn picture_thread<V: VideoRead>(mut video: V, job: &PictureJob) {
    let mut done = None;
    loop {
        let (generation, order) = {
            let p = job.shared.pictures();
            let p = job
                .shared
                .picture_order
                .wait_while(p, |p| !p.stopped && Some(p.generation) == done && !job.replaced(p.fast))
                .expect("the picture queue's lock is not poisoned");
            if p.stopped || job.replaced(p.fast) {
                return;
            }
            (p.generation, p.order)
        };
        if order.is_fast() != job.fast.is_some() {
            done = Some(generation);
            continue;
        }
        let ran = match order {
            PictureOrder::Idle => Ok(()),
            PictureOrder::Exact { at } => job.exact(&mut video, generation, at),
            PictureOrder::Preview { at, fast: _ } => job.preview(&mut video, generation, at),
            PictureOrder::Play { from, reverse: false, pace: Pace::Every | Pace::Fast } => job.forward(&mut video, generation, from),
            PictureOrder::Play { from, reverse: true, pace: Pace::Every | Pace::Fast } => job.backward(&mut video, generation, from),
            PictureOrder::Play { from, reverse, pace: Pace::Keyframes { stride } } => {
                job.keyframes(&mut video, generation, from, reverse, stride)
            }
        };
        if let Err(Halt::Failed(cause)) = ran {
            let reader = if job.fast.is_some() {
                ReaderKind::Fast
            } else {
                ReaderKind::Picture
            };
            job.shared.fault(ReaderFault { reader, cause });
        }
        let mut p = job.shared.pictures();
        if job.serves(&p, generation) {
            p.done = true;
        }
        drop(p);
        job.shared.pushed.notify_all();
        done = Some(generation);
    }
}

impl PictureJob {
    /// Whether this is a fast video's reader another fast video replaced: `serving` is the one that plays now.
    fn replaced(&self, serving: u64) -> bool {
        self.fast.as_ref().is_some_and(|(_, own)| *own != serving)
    }

    /// Whether this reader still decodes `generation`'s order: no stop, no newer order, no newer fast video.
    fn serves(&self, p: &Pictures, generation: u64) -> bool {
        !p.stopped && p.generation == generation && !self.replaced(p.fast)
    }

    /// Frame `f`'s ordinal in the index read, and its picture placed on the video's index.
    fn place(&self, f: VideoFrame) -> Option<(u64, OnScreen)> {
        let own = self.index.ordinal_at(f.start)?;
        let Some((video, _)) = &self.fast else {
            let shown = OnScreen {
                ordinal: own,
                last: own,
                start: f.start,
                keyframe: f.keyframe,
                fast: false,
                stand_in: false,
                picture: f.picture,
            };
            return Some((own, shown));
        };
        // the video's frames on screen during the fast frame's span
        let span = self.index.frame(own)?.span;
        let first = video.frame(0)?;
        let ordinal = match video.ordinal_at(span.start()) {
            Some(o) => o,
            None if first.span.start() < span.end() => 0,
            None => return None,
        };
        let end = Tick(span.end().0.saturating_sub(1)).max(span.start());
        let last = video.ordinal_at(end).map_or(ordinal, |l| l.max(ordinal));
        let shown = OnScreen {
            ordinal,
            last,
            start: f.start,
            keyframe: false,
            fast: true,
            stand_in: true,
            picture: f.picture,
        };
        Some((own, shown))
    }

    fn on_screen(&self, f: VideoFrame) -> Option<OnScreen> {
        self.place(f).map(|(_, shown)| shown)
    }

    /// Queues `frame` for `generation`, waiting for room.
    fn push(&self, generation: u64, frame: OnScreen) -> Result<(), Halt> {
        let ahead = self.settings.pictures_ahead;
        let p = self.shared.pictures();
        let mut p = self
            .shared
            .picture_order
            .wait_while(p, |p| self.serves(p, generation) && p.queue.len() >= ahead)
            .expect("the picture queue's lock is not poisoned");
        if !self.serves(&p, generation) {
            return Err(Halt::Stale);
        }
        p.queue.push_back(frame);
        drop(p);
        self.shared.pushed.notify_all();
        self.shared.repaint();
        Ok(())
    }

    fn decode_at<V: VideoRead>(&self, video: &mut V, ordinal: u64) -> Result<Option<OnScreen>, Halt> {
        let Some(f) = self.index.frame(ordinal) else { return Ok(None) };
        Ok(video.frame_at(f.span.start(), FrameShape::Planes).map_err(cause)?.and_then(|f| self.on_screen(f)))
    }

    /// The frame at `at`.
    fn exact<V: VideoRead>(&self, video: &mut V, generation: u64, at: Tick) -> Result<(), Halt> {
        match video.frame_at(at, FrameShape::Planes).map_err(cause)?.and_then(|f| self.on_screen(f)) {
            Some(f) => self.push(generation, f),
            None => Ok(()),
        }
    }

    /// A stand-in for the frame at `at`: the fast video's picture there for the fast video's reader, else the
    /// keyframe before it, standing for the frames from it through the one at `at`.
    fn preview<V: VideoRead>(&self, video: &mut V, generation: u64, at: Tick) -> Result<(), Halt> {
        if self.fast.is_some() {
            return self.exact(video, generation, at);
        }
        let Some(o) = self.index.ordinal_at(at) else { return Ok(()) };
        let k = keyframe_at_or_before(&*self.index, o, self.settings.keyframe_search_frames_max);
        let Some(mut f) = self.decode_at(video, k)? else { return Ok(()) };
        if f.ordinal < o {
            f.last = o;
            f.stand_in = true;
        }
        self.push(generation, f)
    }

    /// Every frame on from `from` to the file's end, each once the index holds it: an index that grows while this
    /// plays is followed. A file that is still written reads on from the frame after its end once the index has it.
    fn forward<V: VideoRead>(&self, video: &mut V, generation: u64, from: Tick) -> Result<(), Halt> {
        let mut from = from;
        loop {
            let Some(span) = TickSpan::new(from, OPEN_END.max(from)) else {
                return Ok(());
            };
            let mut last = None;
            for f in video.frames(span, FrameShape::Planes, Step::Every).map_err(cause)? {
                let f = f.map_err(cause)?;
                let start = f.start;
                self.await_index(generation, |index| end_of(index) > start)?;
                last = Some(start);
                if let Some(f) = self.on_screen(f) {
                    self.push(generation, f)?;
                }
            }
            // the file's end as read: the frame after it, once the index holds one
            let next = match last {
                Some(t) => self.index.ordinal_at(t).map_or(0, |o| o + 1),
                None => self.index.len(),
            };
            self.await_index(generation, |index| index.len() > next)?;
            match self.index.frame(next) {
                Some(f) if f.span.start() > from => from = f.span.start(),
                _ => return Ok(()),
            }
        }
    }

    /// Waits until `covered` holds of the index, the order counted done meanwhile: the reader caught up with it.
    ///
    /// [Player::update](crate::Player::update) reads the index's length and wakes the wait when it has grown.
    fn await_index(&self, generation: u64, covered: impl Fn(&dyn FrameIndex) -> bool) -> Result<(), Halt> {
        loop {
            let len = self.index.len();
            if covered(&*self.index) {
                return Ok(());
            }
            let mut p = self.shared.pictures();
            if !self.serves(&p, generation) {
                return Err(Halt::Stale);
            }
            p.done = true;
            p.awaits_index = Some(len);
            self.shared.pushed.notify_all();
            let mut p = self
                .shared
                .picture_order
                .wait_while(p, |p| self.serves(p, generation) && p.index_len <= len)
                .expect("the picture queue's lock is not poisoned");
            if !self.serves(&p, generation) {
                return Err(Halt::Stale);
            }
            p.done = false;
            p.awaits_index = None;
        }
    }

    /// Where the playhead is in the index, for a reader that fell behind it.
    fn playhead_ordinal(&self) -> Option<u64> {
        self.index.ordinal_at(self.shared.playhead())
    }

    /// Keyframes only, about one per `stride` frames, never behind the playhead.
    fn keyframes<V: VideoRead>(&self, video: &mut V, generation: u64, from: Tick, reverse: bool, stride: u64) -> Result<(), Halt> {
        let search = self.settings.keyframe_search_frames_max;
        let Some(first) = self.index.ordinal_at(from) else { return Ok(()) };
        let mut last: Option<u64> = None;
        loop {
            let next = match last {
                None => Some(keyframe_at_or_before(&*self.index, first, search)),
                Some(l) if reverse => {
                    let target = l.saturating_sub(stride);
                    let target = self.playhead_ordinal().map_or(target, |p| target.min(p));
                    let k = keyframe_at_or_before(&*self.index, target, search);
                    if k < l {
                        Some(k)
                    } else if l == 0 {
                        None
                    } else {
                        Some(keyframe_at_or_before(&*self.index, l - 1, search))
                    }
                }
                Some(l) => {
                    let target = l.saturating_add(stride);
                    let target = self.playhead_ordinal().map_or(target, |p| target.max(p));
                    let k = keyframe_at_or_before(&*self.index, target, search);
                    if k > l {
                        Some(k)
                    } else {
                        keyframe_at_or_after(&*self.index, l + 1, search)
                    }
                }
            };
            let Some(k) = next.filter(|k| Some(*k) != last) else {
                return Ok(());
            };
            if let Some(f) = self.decode_at(video, k)? {
                self.push(generation, f)?;
            }
            last = Some(k);
        }
    }

    /// Every frame backward from `from`, a group of pictures at a time: each group decoded forward from its keyframe,
    /// kept, and queued last frame first.
    fn backward<V: VideoRead>(&self, video: &mut V, generation: u64, from: Tick) -> Result<(), Halt> {
        let s = &self.settings;
        let Some(mut o) = self.index.ordinal_at(from) else { return Ok(()) };
        loop {
            o = self.playhead_ordinal().map_or(o, |p| o.min(p));
            let target = o.saturating_sub(s.reverse_group_frames_min.saturating_sub(1));
            let mut g0 = keyframe_at_or_before(&*self.index, target, s.keyframe_search_frames_max);
            if o - g0 >= s.reverse_group_frames_max {
                g0 = o + 1 - s.reverse_group_frames_max;
            }
            let (Some(first), Some(last)) = (self.index.frame(g0), self.index.frame(o)) else {
                return Ok(());
            };
            // to the tick before the next frame: the span holds frame `o`, never `o + 1`
            let end = Tick(last.span.end().0.saturating_sub(1)).max(last.span.start());
            let span = TickSpan::new(first.span.start(), end).unwrap_or(TickSpan::instant(first.span.start()));
            let mut group = Vec::new();
            for f in video.frames(span, FrameShape::Planes, Step::Every).map_err(cause)? {
                if let Some((_, f)) = self.place(f.map_err(cause)?).filter(|(own, _)| (g0..=o).contains(own)) {
                    group.push(f);
                }
                if group.len() as u64 >= s.reverse_group_frames_max {
                    break;
                }
            }
            for f in group.into_iter().rev() {
                self.push(generation, f)?;
            }
            if g0 == 0 {
                return Ok(());
            }
            o = g0 - 1;
        }
    }
}

/// The sound reader: fills the feed from each order's tick until the sound ends or a newer order comes.
pub(crate) fn sound_thread<S: SoundRead>(mut sound: S, shared: &Shared, shape: SoundShape, settings: PlayerSettings) {
    let Some(feed) = &shared.feed else { return };
    let channels = usize::from(shape.channels.get());
    let mut buf = vec![0.0; settings.sound_chunk_samples.max(1) * channels];
    let mut out = Vec::new();
    let mut done = None;
    loop {
        let (generation, from, times) = {
            let s = shared.sound();
            let s = shared
                .sound_order
                .wait_while(s, |s| !s.stopped && Some(s.generation) == done)
                .expect("the sound order's lock is not poisoned");
            if s.stopped {
                return;
            }
            (s.generation, s.from, s.times)
        };
        done = Some(generation);
        let Some(from) = from else { continue };
        // above real time the sound is made shorter at its own pitch; at real time it plays as read
        let mut stretch = (times > 1).then(|| {
            let hop = samples_of(shape, Millis::new(settings.stretch_frame.get() / 2)).max(1);
            Stretch::new(channels, times, hop, samples_of(shape, settings.stretch_seek))
        });
        let ran = (|| {
            // to the sound's end, or a live extent's end: the clock stops at the extent
            let Some(span) = TickSpan::new(from, OPEN_END.max(from)) else {
                return Ok(());
            };
            let mut stream = sound.sound(span, shape).map_err(cause)?;
            // samples of the source read from `from`
            let mut read = 0u64;
            loop {
                let room = room_before_edge(shared, feed, generation, (shape, from, read))?;
                let room = room.map_or(usize::MAX, |r| usize::try_from(r).unwrap_or(usize::MAX).saturating_mul(channels));
                let room = room.min(buf.len());
                let (ask, _) = buf.split_at_mut(room);
                let n = stream.read(ask).map_err(cause)?;
                read += (n / channels) as u64;
                let Some(values) = buf.get(..n).filter(|v| !v.is_empty()) else {
                    if let Some(s) = &mut stretch {
                        out.clear();
                        s.finish(&mut out);
                        if !feed.push(generation, &out) {
                            return Err(Halt::Stale);
                        }
                    }
                    return Ok(());
                };
                let values = match &mut stretch {
                    Some(s) => {
                        out.clear();
                        s.push(values, &mut out);
                        &out[..]
                    }
                    None => values,
                };
                if !values.is_empty() && !feed.push(generation, values) {
                    return Err(Halt::Stale);
                }
            }
        })();
        match ran {
            Ok(()) => feed.end(generation),
            Err(Halt::Stale) => {}
            Err(Halt::Failed(cause)) => {
                feed.end(generation);
                shared.fault(ReaderFault { reader: ReaderKind::Sound, cause });
            }
        }
    }
}

/// Samples the reader may read before a live extent's end, more than 0, once there are some: it waits at the end
/// until the end moves on. None while the extent is not live. `at` is the sound's shape, its sample 0's tick and the
/// samples read.
fn room_before_edge(shared: &Shared, feed: &SoundFeed, generation: u64, at: (SoundShape, Tick, u64)) -> Result<Option<u64>, Halt> {
    let (shape, from, read) = at;
    let mut s = shared.sound();
    loop {
        if s.stopped || s.generation != generation {
            return Err(Halt::Stale);
        }
        let Some(edge) = s.edge else { return Ok(None) };
        let room = samples_before(shape, from, edge).saturating_sub(read);
        if room > 0 {
            return Ok(Some(room));
        }
        // marked under the order's lock: a new end clears the mark before the next look at it
        feed.wait_at_edge(generation);
        s = shared.sound_order.wait(s).expect("the sound order's lock is not poisoned");
    }
}

/// Samples of sound whose sample 0 is at `from` that start before `edge`: those at `from + k / rate < edge`.
fn samples_before(shape: SoundShape, from: Tick, edge: Tick) -> u64 {
    let ticks = i128::from(edge.0) - i128::from(from.0);
    if ticks <= 0 {
        return 0;
    }
    let n = (ticks * i128::from(shape.rate.get())).div_euclid(i128::from(crate::TICKS_PER_SECOND));
    let whole = n * i128::from(crate::TICKS_PER_SECOND) == ticks * i128::from(shape.rate.get());
    u64::try_from(if whole { n } else { n + 1 }).unwrap_or(u64::MAX)
}

/// Samples of `d` at `shape`'s rate.
fn samples_of(shape: SoundShape, d: Millis<u32>) -> usize {
    usize::try_from(u64::from(shape.rate.get()) * u64::from(d.get()) / 1000).unwrap_or(usize::MAX)
}

/// The thumbnail reader: decodes the newest request while the picture reader is not short of frames, with the other
/// requests of its group, the frames from its keyframe to the next, in one read from one seek. A keyframe asked alone
/// decodes alone.
pub(crate) fn thumbs_thread<V: VideoRead>(mut video: V, job: &PictureJob, size: [u32; 2]) {
    loop {
        let batch = {
            let t = job.shared.thumbs();
            let mut t = job
                .shared
                .thumb_asked
                .wait_while(t, |t| !t.stopped && t.requests.is_empty())
                .expect("the thumbnails' lock is not poisoned");
            if t.stopped {
                return;
            }
            let Some(r) = t.requests.pop_front() else { continue };
            if t.kept.contains_key(&r) {
                continue;
            }
            let mut batch = vec![r];
            if let Some((lo, hi)) = group_of(&*job.index, r.0) {
                t.requests.retain(|q| {
                    let same = q.1 == r.1 && (lo..hi).contains(&q.0);
                    if same {
                        batch.push(*q);
                    }
                    !same
                });
            }
            batch.retain(|q| !t.kept.contains_key(q));
            batch.sort_unstable();
            batch.dedup();
            batch
        };
        // low priority: wait while playing with the picture queue under half full
        let p = job.shared.pictures();
        let half = job.settings.pictures_ahead / 2;
        let p = job
            .shared
            .pushed
            .wait_while(p, |p| !p.stopped && !p.done && matches!(p.order, PictureOrder::Play { .. }) && p.queue.len() < half)
            .expect("the picture queue's lock is not poisoned");
        if p.stopped {
            return;
        }
        drop(p);
        let Some(&(_, height)) = batch.first() else { continue };
        let frames: Vec<FrameRef> = batch.iter().filter_map(|(o, _)| job.index.frame(*o)).collect();
        let shape = thumb_shape(size, height);
        let read = match frames.as_slice() {
            [] => continue,
            [one] if one.keyframe => video.keyframe_at(one.span.start(), shape).map(|f| vec![f]),
            _ => {
                let ticks: Vec<Tick> = frames.iter().map(|f| f.span.start()).collect();
                video.frames_at(&ticks, shape)
            }
        };
        match read {
            Ok(got) => {
                for (frame, got) in frames.iter().zip(got) {
                    if let Some(got) = got {
                        keep_thumb(job, (frame.ordinal, height), got.picture);
                    }
                }
                job.shared.repaint();
            }
            Err(e) => job.shared.fault(ReaderFault { reader: ReaderKind::Thumbs, cause: Arc::new(e) }),
        }
    }
}

/// The ordinals of the group frame `ordinal` is in, from the index's memory: from its key to the next; none while the
/// index reads them.
fn group_of(index: &dyn FrameIndex, ordinal: u64) -> Option<(u64, u64)> {
    let Poll::Ready(Some(frame)) = index.poll_frame(ordinal) else {
        return None;
    };
    let Poll::Ready(Some(key)) = index.poll_key_at(frame.span.start()) else {
        return None;
    };
    let next = match index.poll_key(key.index.checked_add(1)?) {
        Poll::Ready(Some(next)) => next.ordinal,
        Poll::Ready(None) => u64::MAX,
        Poll::Pending => return None,
    };
    Some((key.ordinal, next))
}

fn keep_thumb(job: &PictureJob, key: (u64, u32), picture: Arc<eventfull_picture::Picture>) {
    let mut t = job.shared.thumbs();
    if t.kept.insert(key, picture).is_none() {
        t.order.push_back(key);
    }
    while t.order.len() > job.settings.thumbs_kept_max {
        if let Some(old) = t.order.pop_front() {
            t.kept.remove(&old);
        }
    }
}

/// A thumbnail `height` pixels high (even, at most the frame's), its width by the frame's aspect, even: I420.
pub(crate) fn thumb_shape(size: [u32; 2], height: u32) -> FrameShape {
    let [w, h] = [size[0].max(2), size[1].max(2)];
    let even = |v: u32| (v & !1).max(2);
    let height = even(height.clamp(2, h));
    let width = even(((u64::from(w) * u64::from(height)).div_ceil(u64::from(h))) as u32);
    let nz = |v: u32| NonZeroU32::new(v).expect("at least 2");
    FrameShape::Scaled { width: nz(width), height: nz(height), format: PixelFormat::I420 }
}

/// The end of a read that runs to the end of the file.
const OPEN_END: Tick = Tick(i64::MAX / 2);

/// The tick after the last frame the index holds now; an index that grows moves it on.
fn end_of(index: &dyn FrameIndex) -> Tick {
    extent_of(index).map_or(Tick(i64::MIN), |e| e.end())
}
