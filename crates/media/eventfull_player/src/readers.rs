//! The reader threads: the picture reader decodes ahead of the playhead, the fast video's reader does too while fast
//! play shows it, the sound reader fills the device's feed, the thumbnail reader decodes the picture lane's tiles while
//! the picture reader is not short of frames.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::task::Poll;

use eventfull_picture::{FrameIndex, FrameRef, FrameShape, PixelFormat, Step, VideoFrame, VideoRead};
use eventfull_sound::{SoundRead, SoundShape, SoundStream};
use eventfull_store::ReadWait;
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

use crate::audio::SoundFeed;
use crate::away::{RETRY_AFTER, has_missed, read_in};
use crate::index::{keyframe_at_or_after, keyframe_at_or_before};
use crate::renew::Reading;
use crate::settings::PlayerSettings;
use crate::shared::{OnScreen, Pace, PictureOrder, Pictures, ReaderFault, ReaderKind, Shared, SoundOrder};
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
    /// What the picture reader's or the fast video's reader's reads wait in, over files of another PC.
    pub(crate) wait: Option<ReadWait>,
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

/// Runs `read` under a picture decode span, its field the number of frames it gave.
fn decode<T>(read: impl FnOnce() -> T, frames: impl FnOnce(&T) -> u64) -> T {
    let span = logweaver_marks::span!(Level::Debug, "player.decode.picture", frames: u64 = _);
    let got = read();
    logweaver_marks::end_span!(span, frames = frames(&got));
    got
}

/// The next frame of `frames`, under a picture decode span.
fn decode_next<E>(frames: &mut impl Iterator<Item = Result<VideoFrame, E>>) -> Option<Result<VideoFrame, E>> {
    decode(|| frames.next(), |f| u64::from(matches!(f, Some(Ok(_)))))
}

/// The frame of `video` at `t`, full size, under a picture decode span.
fn decode_frame<V: VideoRead>(video: &mut V, t: Tick) -> Result<Option<VideoFrame>, Halt> {
    decode(|| video.frame_at(t, FrameShape::Planes), |f| u64::from(matches!(f, Ok(Some(_))))).map_err(cause)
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
            // under the lock a newer order ends the waits in
            job.wait.iter().for_each(ReadWait::again);
            (p.generation, p.order)
        };
        if order.is_fast() != job.fast.is_some() {
            done = Some(generation);
            continue;
        }
        let ran = job.serve(&mut video, generation, order);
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
            p.stalled = false;
            p.end_seek();
        }
        drop(p);
        job.shared.pushed.notify_all();
        done = Some(generation);
    }
}

impl PictureJob {
    /// Decodes `order` to its end. Where bytes of another PC ended a read, it reads on after the last frame queued once
    /// some came.
    fn serve<V: VideoRead>(&self, video: &mut V, generation: u64, order: PictureOrder) -> Result<(), Halt> {
        let wait = self.wait.as_ref();
        // what an earlier order missed is not this one's
        has_missed(wait);
        let mut after = None;
        loop {
            let ran = read_in(wait, || self.run(video, generation, order, after));
            if matches!(ran, Err(Halt::Stale)) || !has_missed(wait) {
                return ran;
            }
            after = self.stall(generation)?;
        }
    }

    /// Decodes `order`, or what is left of it after the frame that starts at `after`.
    fn run<V: VideoRead>(&self, video: &mut V, generation: u64, order: PictureOrder, after: Option<Tick>) -> Result<(), Halt> {
        match order {
            PictureOrder::Idle => Ok(()),
            PictureOrder::Exact { at } => self.exact(video, generation, at),
            PictureOrder::Preview { at, fast: _ } => self.preview(video, generation, at),
            PictureOrder::Play { from, reverse: false, pace: Pace::Every | Pace::Fast } => self.forward(video, generation, (from, after)),
            PictureOrder::Play { from, reverse: true, pace: Pace::Every | Pace::Fast } => {
                let from = after.map_or(from, |t| Tick(t.0.saturating_sub(1)));
                self.backward(video, generation, from)
            }
            PictureOrder::Play { from, reverse, pace: Pace::Keyframes { stride } } => {
                self.keyframes(video, generation, (from, after), reverse, stride)
            }
        }
    }

    /// Waits until bytes of another PC came, or [RETRY_AFTER], the order said to be short of them meanwhile: where the
    /// last frame queued starts.
    fn stall(&self, generation: u64) -> Result<Option<Tick>, Halt> {
        let Some(away) = &self.shared.away else { return Ok(None) };
        let seen = away.files().arrivals();
        let mut p = self.shared.pictures();
        if !self.serves(&p, generation) {
            return Err(Halt::Stale);
        }
        p.stalled = true;
        drop(p);
        self.shared.repaint();
        let (p, _) = self
            .shared
            .picture_order
            .wait_timeout_while(self.shared.pictures(), RETRY_AFTER, |p| {
                self.serves(p, generation) && away.files().arrivals() == seen
            })
            .expect("the picture queue's lock is not poisoned");
        if self.serves(&p, generation) {
            Ok(p.pushed_at)
        } else {
            Err(Halt::Stale)
        }
    }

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
        let first = video.frame(video.first())?;
        let ordinal = match video.ordinal_at(span.start()) {
            Some(o) => o,
            None if first.span.start() < span.end() => first.ordinal,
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
        p.pushed_at = Some(frame.start);
        p.stalled = false;
        p.queue.push_back(frame);
        p.end_seek();
        drop(p);
        self.shared.pushed.notify_all();
        self.shared.repaint();
        Ok(())
    }

    fn decode_at<V: VideoRead>(&self, video: &mut V, ordinal: u64) -> Result<Option<OnScreen>, Halt> {
        let Some(f) = self.index.frame(ordinal) else { return Ok(None) };
        Ok(decode_frame(video, f.span.start())?.and_then(|f| self.on_screen(f)))
    }

    /// The frame at `at`.
    fn exact<V: VideoRead>(&self, video: &mut V, generation: u64, at: Tick) -> Result<(), Halt> {
        match decode_frame(video, at)?.and_then(|f| self.on_screen(f)) {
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
    /// plays is followed. A file that is still written reads on from the frame after its end once the index has it. With
    /// `after`, only the frames that start after it.
    fn forward<V: VideoRead>(&self, video: &mut V, generation: u64, (from, after): (Tick, Option<Tick>)) -> Result<(), Halt> {
        let mut from = after.unwrap_or(from);
        loop {
            let Some(span) = TickSpan::new(from, OPEN_END.max(from)) else {
                return Ok(());
            };
            let mut last = None;
            let mut frames = video.frames(span, FrameShape::Planes, Step::Every).map_err(cause)?;
            while let Some(f) = decode_next(&mut frames) {
                let f = f.map_err(cause)?;
                let start = f.start;
                self.await_index(generation, |index| end_of(index) > start)?;
                last = Some(start);
                if after.is_some_and(|a| start <= a) {
                    continue;
                }
                if let Some(f) = self.on_screen(f) {
                    self.push(generation, f)?;
                }
            }
            // the file's end as read: the frame after it, once the index holds one; its first where it dropped that since
            let next = match last {
                Some(t) => self.index.ordinal_at(t).map_or_else(|| self.index.first(), |o| o + 1),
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

    /// Keyframes only, about one per `stride` frames, never behind the playhead: on from the one that starts at `after`,
    /// where it is given.
    fn keyframes<V: VideoRead>(
        &self,
        video: &mut V,
        generation: u64,
        (from, after): (Tick, Option<Tick>),
        reverse: bool,
        stride: u64,
    ) -> Result<(), Halt> {
        let search = self.settings.keyframe_search_frames_max;
        let Some(first) = self.index.ordinal_at(from) else { return Ok(()) };
        let mut last = after.and_then(|t| self.index.ordinal_at(t));
        loop {
            let next = match last {
                None => Some(keyframe_at_or_before(&*self.index, first, search)),
                Some(l) if reverse => {
                    let target = l.saturating_sub(stride);
                    let target = self.playhead_ordinal().map_or(target, |p| target.min(p));
                    let k = keyframe_at_or_before(&*self.index, target, search);
                    if k < l {
                        Some(k)
                    } else if l <= self.index.first() {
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
            let mut frames = video.frames(span, FrameShape::Planes, Step::Every).map_err(cause)?;
            while let Some(f) = decode_next(&mut frames) {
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
            if g0 <= self.index.first() {
                return Ok(());
            }
            o = g0 - 1;
        }
    }
}

/// The sound reader: fills the feed from each order's tick until the sound ends or a newer order comes.
///
/// A renewal of the order's sound opens the source anew at the next sample the device takes.
pub(crate) fn sound_thread<S: SoundRead>(mut sound: S, shared: &Shared, settings: PlayerSettings) {
    let mut buf = Vec::new();
    let wait = shared.sound().wait.clone();
    let mut done = None;
    loop {
        let (reading, given, times, gated) = {
            let s = shared.sound();
            let s = shared
                .sound_order
                .wait_while(s, |s| !s.stopped && Some(s.reading()) == done)
                .expect("the sound order's lock is not poisoned");
            if s.stopped {
                return;
            }
            // under the lock a newer order ends the wait in
            wait.iter().for_each(ReadWait::again);
            let reading = s.reading();
            let given = s.from.zip(s.feed.clone()).map(|(from, feed)| (from, feed.begin(reading), feed));
            (reading, given, s.times, s.gated)
        };
        done = Some(reading);
        // no sound, or no device to play it on
        let Some((from, first, feed)) = given else { continue };
        let (feed, shape) = (&feed, feed.shape());
        let channels = usize::from(shape.channels.get());
        buf.resize(settings.sound_chunk_samples.max(1) * channels, 0.0);
        // above real time the sound is made shorter at its own pitch; at real time it plays as read
        let stretch = (times > 1).then(|| {
            let hop = samples_of(shape, Millis::new(settings.stretch_frame.get() / 2)).max(1);
            Stretch::new(channels, times, hop, samples_of(shape, settings.stretch_seek))
        });
        let read = first.saturating_mul(u64::from(times));
        let told = wait.is_none() && !gated && reading.renewal == 0;
        let at = SoundDone { read, stretch, out: Vec::new(), works: false, told };
        let job = SoundJob { shared, feed, wait: wait.as_ref(), reading, shape, from };
        match job.serve(&mut sound, &mut buf, at) {
            Ok(()) => feed.end(reading),
            Err(Halt::Stale) => {}
            Err(Halt::Failed(cause)) => {
                // said before the renewal is over, so who waits for its end reads it
                shared.fault(ReaderFault { reader: ReaderKind::Sound, cause });
                feed.fail(reading);
            }
        }
        if reading.renewal > 0 {
            // it is over: what the host says of it goes
            shared.repaint();
        }
    }
}

/// One order of the sound reader.
struct SoundJob<'a> {
    shared: &'a Shared,
    feed: &'a SoundFeed,
    /// What its reads wait in, over files of another PC.
    wait: Option<&'a ReadWait>,
    reading: Reading,
    shape: SoundShape,
    /// The tick of its generation's first sample.
    from: Tick,
}

/// How far a [SoundJob] is.
struct SoundDone {
    /// Samples of the source from [SoundJob::from] to the next one read; a renewal starts past those played.
    read: u64,
    stretch: Option<Stretch>,
    /// What the stretch gave last.
    out: Vec<f32>,
    /// The source gave sound, or its end.
    works: bool,
    /// The host was told that the feed holds enough: for play that stands to go on, for a renewal that is over.
    told: bool,
}

/// How an opening of the source ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SoundRan {
    /// At the sound's end.
    Ended,
    /// Bytes of another PC are away.
    Away,
    /// At what a live extent's source held when it was opened: it holds more by now, or gets it.
    Short,
}

/// Chunks of silence given where a live extent's source has no sound, before it is opened again.
const SILENT_CHUNKS: u32 = 8;

impl SoundJob<'_> {
    /// Feeds the sound to its end. Where bytes of another PC ended a read, it reads on from the sample after the last one
    /// once some came; where a live extent's source ended, once the extent went on.
    fn serve<S: SoundRead>(&self, sound: &mut S, buf: &mut [f32], mut at: SoundDone) -> Result<(), Halt> {
        // what an earlier order missed is not this one's
        has_missed(self.wait);
        loop {
            match read_in(self.wait, || self.run(sound, buf, &mut at))? {
                SoundRan::Ended => break,
                SoundRan::Away => self.stall()?,
                SoundRan::Short => {}
            }
        }
        if let Some(s) = &mut at.stretch {
            at.out.clear();
            s.finish(&mut at.out);
            if !self.feed.push(self.reading, &at.out) {
                return Err(Halt::Stale);
            }
        }
        Ok(())
    }

    /// Reads on from where `at` is until the source ends or lacks bytes.
    fn run<S: SoundRead>(&self, sound: &mut S, buf: &mut [f32], at: &mut SoundDone) -> Result<SoundRan, Halt> {
        let Self { shared, feed, reading, shape, .. } = *self;
        let channels = usize::from(shape.channels.get());
        let start = i64::try_from(at.read).ok().and_then(|read| shape.tick_of(self.from, read));
        let Some(span) = start.and_then(|start| TickSpan::new(start, OPEN_END.max(start))) else {
            return Ok(SoundRan::Ended);
        };
        // opened once there is something to read: a source of a stream sees what it held when it was opened
        room_before_edge(shared, feed, reading, (shape, self.from, at.read))?;
        let mut stream = match sound.sound(span, shape).map_err(cause) {
            Err(_) if has_missed(self.wait) => return Ok(SoundRan::Away),
            opened => opened?,
        };
        let mut gave = false;
        loop {
            let room = room_before_edge(shared, feed, reading, (shape, self.from, at.read))?;
            let room = room.map_or(usize::MAX, |r| usize::try_from(r).unwrap_or(usize::MAX).saturating_mul(channels));
            let room = room.min(buf.len());
            let (ask, _) = buf.split_at_mut(room);
            let span = logweaver_marks::span!(Level::Debug, "player.decode.sound", samples: u64 = _);
            let got = stream.read(ask).map_err(cause);
            logweaver_marks::end_span!(span, samples = got.as_ref().map_or(0, |n| (n / channels) as u64));
            // also a read that went on without the bytes: its samples are read again
            if has_missed(self.wait) {
                return Ok(SoundRan::Away);
            }
            let n = got?;
            if !at.works {
                at.works = true;
                shared.sound_works();
            }
            let Some(values) = buf.get(..n).filter(|v| !v.is_empty()) else {
                if !shared.sound().live {
                    return Ok(SoundRan::Ended);
                }
                if !gave {
                    self.silence(buf, at)?;
                }
                return Ok(SoundRan::Short);
            };
            gave = true;
            self.give(values, at)?;
        }
    }

    /// Gives [SILENT_CHUNKS] of silence for a stretch a live extent's source has no sound for, up to the extent's end.
    fn silence(&self, buf: &mut [f32], at: &mut SoundDone) -> Result<(), Halt> {
        let channels = usize::from(self.shape.channels.get());
        buf.fill(0.0);
        for _ in 0..SILENT_CHUNKS {
            let room = room_before_edge(self.shared, self.feed, self.reading, (self.shape, self.from, at.read))?;
            let room = room.map_or(usize::MAX, |r| usize::try_from(r).unwrap_or(usize::MAX).saturating_mul(channels));
            let (silent, _) = buf.split_at(room.min(buf.len()));
            self.give(silent, at)?;
        }
        Ok(())
    }

    /// Feeds `values`, the samples of the source after those read so far.
    fn give(&self, values: &[f32], at: &mut SoundDone) -> Result<(), Halt> {
        let Self { shared, feed, reading, shape, .. } = *self;
        at.read += (values.len() / usize::from(shape.channels.get())) as u64;
        let values = match &mut at.stretch {
            Some(s) => {
                at.out.clear();
                s.push(values, &mut at.out);
                &at.out[..]
            }
            None => values,
        };
        if !values.is_empty() && !feed.push(reading, values) {
            return Err(Halt::Stale);
        }
        if self.wait.is_some() {
            shared.sound().stalled = false;
        }
        // play that stands for the sound goes on at the host's next frame
        if !at.told && feed.is_half_full(reading.generation) {
            at.told = true;
            shared.repaint();
        }
        Ok(())
    }

    /// Waits until bytes of another PC came, or [RETRY_AFTER], the order said to be short of them meanwhile.
    fn stall(&self) -> Result<(), Halt> {
        let Some(away) = &self.shared.away else { return Ok(()) };
        let seen = away.files().arrivals();
        let serves = |s: &SoundOrder| serves(s, self.feed, self.reading);
        let mut s = self.shared.sound();
        if !serves(&s) {
            return Err(Halt::Stale);
        }
        s.stalled = true;
        drop(s);
        self.shared.repaint();
        let (s, _) = self
            .shared
            .sound_order
            .wait_timeout_while(self.shared.sound(), RETRY_AFTER, |s| serves(s) && away.files().arrivals() == seen)
            .expect("the sound order's lock is not poisoned");
        if serves(&s) { Ok(()) } else { Err(Halt::Stale) }
    }
}

/// Whether the sound reader goes on with `reading` under the order `order`.
fn serves(order: &SoundOrder, feed: &SoundFeed, reading: Reading) -> bool {
    !order.stopped && order.generation == reading.generation && feed.serves(reading)
}

/// Samples the reader may read before a live extent's end, more than 0, once there are some: it waits at the end
/// until the end moves on. None while the extent is not live. `at` is the sound's shape, its sample 0's tick and the
/// samples read.
fn room_before_edge(shared: &Shared, feed: &SoundFeed, reading: Reading, at: (SoundShape, Tick, u64)) -> Result<Option<u64>, Halt> {
    let (shape, from, read) = at;
    let mut s = shared.sound();
    loop {
        if !serves(&s, feed, reading) {
            return Err(Halt::Stale);
        }
        let Some(edge) = s.edge else { return Ok(None) };
        let room = samples_before(shape, from, edge).saturating_sub(read);
        if room > 0 {
            return Ok(Some(room));
        }
        // marked under the order's lock: a new end clears the mark before the next look at it
        feed.wait_at_edge(reading);
        // a renewal that took over with this may have a later one behind it, asked before the wait began
        if !serves(&s, feed, reading) {
            return Err(Halt::Stale);
        }
        s = shared.sound_order.wait(s).expect("the sound order's lock is not poisoned");
    }
}

/// Samples of sound whose sample 0 is at `from` that start before `edge`: those at `from + k / rate < edge`.
pub(crate) fn samples_before(shape: SoundShape, from: Tick, edge: Tick) -> u64 {
    let ticks = i128::from(edge.0) - i128::from(from.0);
    if ticks <= 0 {
        return 0;
    }
    let n = (ticks * i128::from(shape.rate.get())).div_euclid(i128::from(crate::TICKS_PER_SECOND));
    let whole = n * i128::from(crate::TICKS_PER_SECOND) == ticks * i128::from(shape.rate.get());
    u64::try_from(if whole { n } else { n + 1 }).unwrap_or(u64::MAX)
}

/// Whole samples from `from` to `to`: 0 where `to` is before it.
pub(crate) fn samples_within(shape: SoundShape, from: Tick, to: Tick) -> u64 {
    let ticks = (i128::from(to.0) - i128::from(from.0)).max(0);
    u64::try_from(ticks * i128::from(shape.rate.get()) / i128::from(crate::TICKS_PER_SECOND)).unwrap_or(u64::MAX)
}

/// Samples of `d` at `shape`'s rate.
fn samples_of(shape: SoundShape, d: Millis<u32>) -> usize {
    usize::try_from(u64::from(shape.rate.get()) * u64::from(d.get()) / 1000).unwrap_or(usize::MAX)
}

/// The thumbnail reader: decodes the newest request while the picture reader is not short of frames, with the other
/// requests of its group, the frames from its keyframe to the next, in one read from one seek. A keyframe asked alone
/// decodes alone.
///
/// Thumbnails whose bytes are on another PC are asked for again, behind the others, once some bytes came.
pub(crate) fn thumbs_thread<V: VideoRead>(mut video: V, job: &PictureJob, size: [u32; 2]) {
    let wait = job.shared.thumbs().wait.clone();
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
        let shape = thumb_shape(size, height);
        let (frames, read) = read_in(wait.as_ref(), || {
            let frames: Vec<FrameRef> = batch.iter().filter_map(|(o, _)| job.index.frame(*o)).collect();
            let read = match frames.as_slice() {
                [] => Ok(Vec::new()),
                [one] if one.keyframe => decode_thumbs(|| video.keyframe_at(one.span.start(), shape).map(|f| vec![f])),
                _ => {
                    let ticks: Vec<Tick> = frames.iter().map(|f| f.span.start()).collect();
                    decode_thumbs(|| video.frames_at(&ticks, shape))
                }
            };
            (frames, read)
        });
        if has_missed(wait.as_ref()) {
            ask_later(job, batch);
            continue;
        }
        if frames.is_empty() {
            continue;
        }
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

/// Runs `read` under a thumbnail decode span, its field the number of thumbnails it gave.
fn decode_thumbs<E>(read: impl FnOnce() -> Result<Vec<Option<VideoFrame>>, E>) -> Result<Vec<Option<VideoFrame>>, E> {
    let span = logweaver_marks::span!(Level::Debug, "player.decode.thumb", frames: u64 = _);
    let got = read();
    logweaver_marks::end_span!(span, frames = got.as_ref().map_or(0, |g| g.iter().flatten().count() as u64));
    got
}

/// Puts the requests `batch`, whose bytes are away, behind the others and waits until some bytes came, or [RETRY_AFTER].
fn ask_later(job: &PictureJob, batch: Vec<(u64, u32)>) {
    let Some(away) = &job.shared.away else { return };
    let seen = away.files().arrivals();
    let mut t = job.shared.thumbs();
    for r in batch {
        if t.requests.len() < job.settings.thumb_requests_max && !t.requests.contains(&r) {
            t.requests.push_back(r);
        }
    }
    let waited = job
        .shared
        .thumb_asked
        .wait_timeout_while(t, RETRY_AFTER, |t| !t.stopped && away.files().arrivals() == seen)
        .expect("the thumbnails' lock is not poisoned");
    drop(waited);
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
    let last = index.len().checked_sub(1).and_then(|last| index.frame(last));
    last.map_or(Tick(i64::MIN), |f| f.span.end())
}
