//! The frame index by a packet scan: each frame's start, keyframe flag and byte offset, no frame decoded.

use core::task::Poll;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard};

use eventfull_picture::{FrameIndex, FrameList, FrameRef, IndexedFrame, KeyRef};
use eventfull_time::{Tick, Ticks};
use ffmpeg_next::{Packet, Rational};

use crate::error::FfmpegError;
use crate::source::{Clock, Follow, Input, NS_PER_S, seek_target};

/// Frames held back for their presentation order where packets carry no decode time: past this many, the earliest
/// is taken as final. H.264 and HEVC reorder at most 16 frames.
pub const REORDER_FRAMES_MAX: usize = 32;

/// Packets [`scan`] reads per step of a [`FrameScan`].
const SCAN_PACKETS_STEP: usize = 4096;

/// The duration of a last frame whose packet and stream give none: a thirtieth of a second.
const DEFAULT_PERIOD: Ticks = Ticks((NS_PER_S / 30) as i64);

/// A frame index a scan of a file fills: frames in presentation order, growing while the file is being written.
///
/// It answers [`FrameIndex`] for any variable-rate video. Readers and the scan share it: the scan adds frames as it
/// knows their order is final; a reader sees each frame once it is there, never one that moves later.
#[derive(Debug, Default)]
pub struct ScannedIndex {
    list: RwLock<FrameList>,
    complete: AtomicBool,
}

impl ScannedIndex {
    fn list(&self) -> RwLockReadGuard<'_, FrameList> {
        self.list.read().expect("the frame index's lock is not poisoned")
    }

    /// Whether the scan read the file to its end and took every frame: the index grows no more.
    pub fn is_complete(&self) -> bool {
        self.complete.load(Ordering::Acquire)
    }

    /// A copy of the frames indexed so far: what a frame index track is written from.
    pub fn to_list(&self) -> FrameList {
        self.list().clone()
    }
}

impl FrameIndex for ScannedIndex {
    fn len(&self) -> u64 {
        self.list().len()
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.list().frame(ordinal)
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.list().ordinal_at(t)
    }

    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        self.list().poll_keys_len()
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        self.list().poll_key(index)
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        self.list().poll_key_at(t)
    }
}

/// What a scan has met so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanCounts {
    /// Video packets read, the ones read again after a reopen included.
    pub packets: u64,
    /// Video packets without a presentation time: not indexed.
    pub without_time: u64,
    /// Video packets that came after a frame starting later was final, or at a start already indexed: not indexed.
    pub late: u64,
}

/// What one step of a scan did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanStep {
    /// Frames added to the index.
    pub added: u64,
    /// Whether the step met the file's end as it is now: the next step opens the file again and reads what was
    /// written since.
    pub at_end: bool,
}

/// A frame held until its presentation order is final.
#[derive(Debug, Clone, Copy)]
struct Pending {
    keyframe: bool,
    offset: Option<u64>,
    duration: Ticks,
}

/// A packet scan of a file's video: its frames' starts, keyframe flags and offsets, without decoding.
///
/// Packets come in decode order; a frame is final in the index once a packet decoded after it can no longer start
/// before it: when a later packet's decode time is past the frame's start, as decode times only grow and no frame
/// starts before it decodes. A file still being written is read on with [`FrameScan::read_on`] as it grows: at its
/// end the scan opens it again, seeks back to the last packet read, and goes on from there.
pub struct FrameScan {
    path: PathBuf,
    index: Arc<ScannedIndex>,
    input: Option<Input>,
    stream: usize,
    tb: Rational,
    clock: Clock,
    period: Ticks,
    pending: BTreeMap<i64, Pending>,
    /// The latest decode time read, ns of the media clock.
    last_dts: Option<i64>,
    /// After a reopen: packets decoding at or before this were read before.
    rereading_until: Option<i64>,
    packet: Packet,
    counts: ScanCounts,
}

impl FrameScan {
    /// Open `path` for a scan of its best video stream.
    pub fn open(path: &Path) -> Result<Self, FfmpegError> {
        let input = Input::open(path)?;
        let stream = input.video.ok_or_else(|| FfmpegError::NoVideo { input: input.name.clone() })?;
        let tb = input.time_base(stream);
        let rate = input.frame_rate(stream);
        let period = match (rate.numerator(), rate.denominator()) {
            (n, d) if n > 0 && d > 0 => i64::try_from(i128::from(d) * NS_PER_S / i128::from(n)).map_or(DEFAULT_PERIOD, Ticks),
            _ => DEFAULT_PERIOD,
        };
        Ok(Self {
            path: path.to_owned(),
            index: Arc::new(ScannedIndex::default()),
            clock: input.clock,
            input: Some(input),
            stream,
            tb,
            period,
            pending: BTreeMap::new(),
            last_dts: None,
            rereading_until: None,
            packet: Packet::empty(),
            counts: ScanCounts::default(),
        })
    }

    /// The index the scan fills; it can be read while the scan goes on.
    pub fn index(&self) -> Arc<ScannedIndex> {
        Arc::clone(&self.index)
    }

    /// What the scan has met so far.
    pub fn counts(&self) -> ScanCounts {
        self.counts
    }

    /// Reads at most `packets_max` packets on from where the scan stopped, opening the file again where the last
    /// step met its end.
    ///
    /// A failed read drops the file; the next step opens it again.
    pub fn read_on(&mut self, packets_max: usize) -> Result<ScanStep, FfmpegError> {
        let before = self.index.len();
        let span = logweaver_marks::span!("ffmpeg.index.scan", frames: u64 = _);
        let step = self.read_packets(packets_max);
        logweaver_marks::end_span!(span, frames = self.index.len() - before);
        if step.is_err() {
            self.input = None;
        }
        let at_end = step?;
        Ok(ScanStep { added: self.index.len() - before, at_end })
    }

    /// The file is complete: the frames held for their order are final. The index is complete.
    pub fn finish(mut self) -> Arc<ScannedIndex> {
        let rest = std::mem::take(&mut self.pending);
        self.commit(rest);
        self.index.complete.store(true, Ordering::Release);
        self.index
    }

    /// Reads packets into the index; whether the file's end came first.
    fn read_packets(&mut self, packets_max: usize) -> Result<bool, FfmpegError> {
        let mut input = match self.input.take() {
            Some(input) => input,
            None => self.reopen()?,
        };
        for _ in 0..packets_max {
            if !input.read(&mut self.packet, Follow::No)? {
                return Ok(true);
            }
            if self.packet.stream() == self.stream {
                self.take();
            }
        }
        self.input = Some(input);
        Ok(false)
    }

    /// The file opened again, positioned at or before the last packet read; from its start where it cannot seek.
    fn reopen(&mut self) -> Result<Input, FfmpegError> {
        let mut input = Input::open(&self.path)?;
        input.clock = self.clock;
        let Some(from) = self.last_dts else {
            return Ok(input);
        };
        self.rereading_until = Some(from);
        for tries in 0.. {
            let target = seek_target(from, 0, tries);
            if input.seek(target).is_err() {
                let mut input = Input::open(&self.path)?;
                input.clock = self.clock;
                return Ok(input);
            }
            let first = loop {
                if !input.read(&mut self.packet, Follow::No)? {
                    break false;
                }
                if self.packet.stream() == self.stream {
                    break true;
                }
            };
            let decodes = self.packet.dts().or_else(|| self.packet.pts()).map(|d| self.clock.at(d, self.tb));
            let past = !first || decodes.is_none_or(|d| d > from);
            if past && target > 0 {
                continue;
            }
            if first {
                self.take();
            }
            break;
        }
        Ok(input)
    }

    /// Takes the packet read: held until its order is final, then into the index.
    fn take(&mut self) {
        self.counts.packets += 1;
        let p = &self.packet;
        let Some(pts) = p.pts() else {
            self.counts.without_time += 1;
            return;
        };
        let t = self.clock.at(pts, self.tb);
        let dts = p.dts().map(|d| self.clock.at(d, self.tb));
        let rereading = match (self.rereading_until, dts) {
            (Some(until), Some(d)) => d <= until,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !rereading {
            self.rereading_until = None;
        }
        if let Some(d) = dts {
            self.last_dts = Some(self.last_dts.map_or(d, |l| l.max(d)));
        }
        let duration = match p.duration() {
            d if d > 0 => Ticks(self.clock.at(pts.saturating_add(d), self.tb).saturating_sub(t).max(0)),
            _ => self.period,
        };
        let pending = Pending {
            keyframe: p.is_key(),
            offset: u64::try_from(p.position()).ok(),
            duration,
        };
        let indexed = self.index.list().last_start().is_some_and(|l| t <= l.0);
        if indexed || self.pending.contains_key(&t) {
            if !rereading {
                self.counts.late += 1;
            }
            return;
        }
        self.pending.insert(t, pending);
        let mut ready = match dts {
            Some(d) => {
                let later = self.pending.split_off(&d);
                std::mem::replace(&mut self.pending, later)
            }
            None => BTreeMap::new(),
        };
        while self.pending.len() > REORDER_FRAMES_MAX {
            if let Some((t, f)) = self.pending.pop_first() {
                ready.insert(t, f);
            }
        }
        self.commit(ready);
    }

    /// Adds frames whose order is final to the index, in one write.
    fn commit(&mut self, ready: BTreeMap<i64, Pending>) {
        if ready.is_empty() {
            return;
        }
        let mut list = self.index.list.write().expect("the frame index's lock is not poisoned");
        for (t, f) in ready {
            let frame = IndexedFrame { start: Tick(t), keyframe: f.keyframe, offset: f.offset };
            if list.push(frame, f.duration).is_err() {
                self.counts.late += 1;
            }
        }
    }
}

/// The frame index of a complete file: a packet scan to its end, no frame decoded.
pub fn scan(path: &Path) -> Result<Arc<ScannedIndex>, FfmpegError> {
    let mut scan = FrameScan::open(path)?;
    while !scan.read_on(SCAN_PACKETS_STEP)?.at_end {}
    Ok(scan.finish())
}
