//! [LiveTape]: a stream that comes in segments, kept in memory for its last minutes and played while it comes.

mod frames;
mod join;

use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError, RwLock};

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_ffmpeg as ff;
use eventfull_picture::FrameIndex;
use eventfull_store::{MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan, Ticks};
use exact_units::{Bytes, Magnitude};
use ww_tape::{Segment, SyncPolicy};

pub use frames::LiveFrames;

use crate::defs::{PacketTrackDefs, PacketTrackSpec};
use crate::error::PacketTrackError;
use crate::place::{FrameIn, Placed, Placement, frame_duration};
use crate::source::{TapePackets, TrackIds};
use crate::write::{PacketIn, PacketWriter, ticks_of};
use join::{Joined, Joint};

/// Default of [LiveOptions::kept]: 10 minutes.
pub const LIVE_KEPT: Ticks = Ticks(600_000_000_000);

/// Default of [LiveOptions::bytes_max]: 512 MiB, 10 minutes of 1080p50 at 7 Mbit/s.
///
/// Under glibc the process takes nearly twice that after some minutes, unless its large blocks are mapped each on its own
/// (`M_MMAP_THRESHOLD` at 1 MiB).
pub const LIVE_BYTES_MAX: Bytes<u64> = Bytes::new(512 << 20);

/// Default of [LiveOptions::hole_max]: 2 seconds.
pub const LIVE_HOLE_MAX: Ticks = Ticks(2_000_000_000);

/// How far one stream may end before the other before play no longer waits for it: a stream that lost its sound plays on.
const LAG_MAX: i64 = 2_000_000_000;

/// The number of the run's one clock.
const CLOCK_NUMBER: u32 = 1;

/// What a [LiveTape] keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveOptions {
    /// How much of the stream is kept, back from its end: a little more where a piece of the store reaches further back.
    pub kept: Ticks,
    /// The most bytes kept, whatever [Self::kept] says: at least [MEMORY_BYTES_MIN](eventfull_store::MEMORY_BYTES_MIN).
    pub bytes_max: Bytes<u64>,
    /// The longest stretch without packets that stays a hole of the timeline: play goes through it, without sound and on the
    /// last picture. What comes after a longer one goes right after what is held.
    pub hole_max: Ticks,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            kept: LIVE_KEPT,
            bytes_max: LIVE_BYTES_MAX,
            hole_max: LIVE_HOLE_MAX,
        }
    }
}

/// Where a segment went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Arrived {
    /// Where its first timestamp lies on the timeline: what ties a segment's date to it. None for a segment without packets.
    pub at: Option<Tick>,
    /// Packets kept.
    pub packets: u64,
    /// Packets left out: held already, sent again, or before the stream's first keyframe.
    pub left_out: u64,
}

/// What is held of the stream now, from the first tick play can start at to where every stream of it has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveReach {
    /// The ticks held. Its start moves on as the oldest part is dropped, its end as segments come.
    pub span: TickSpan,
    /// Whether more may come: until [LiveTape::finish].
    pub live: bool,
}

/// One stream of the tape: the video or the sound.
struct Lane {
    writer: PacketWriter,
    /// Its parameters as the demuxer gave them last, and as written: one index and one bit rate from segment to segment, so
    /// that a decoder is not opened anew at each.
    seen: ff::StreamParams,
    params: ff::StreamParams,
    /// What its timestamps are shifted by, nanoseconds
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    shift: i128,
    /// The decode tick of its last packet
    last: Option<Tick>,
    /// Past its last packet
    end: Tick,
    /// Packets of the segment under way were seen
    begun: bool,
}

/// The video's frames on their way into the index.
#[derive(Default)]
struct Video {
    placement: Placement,
    /// Frames placed since the last seal
    placed: Vec<Placed>,
    /// The keyframes held: their items and where they show
    keys: VecDeque<(u64, Tick)>,
}

/// What a [LiveTape] and its [LiveReader]s share.
struct Shared {
    store: Arc<Store>,
    run: RunId,
    clock: ClockKey,
    frames: Arc<LiveFrames>,
    state: RwLock<State>,
}

#[derive(Debug, Clone, Copy, Default)]
struct State {
    has_video: bool,
    has_sound: bool,
    reach: Option<LiveReach>,
}

/// A stream of video and sound that comes in segments, kept in memory for its last minutes.
///
/// Each segment is a whole piece of a container, as a playlist lists them: a slice of a transport stream, an initialisation
/// segment followed by its fragment. [Self::segment] takes its packets apart from their container and puts them on one timeline
/// that never goes back: where the stream's clock starts anew, jumps or wraps, the segment goes right after what is held, and a
/// packet sent again is left out. They can be read as soon as it returns. Then the oldest part past [LiveOptions::kept] or
/// [LiveOptions::bytes_max] is dropped.
///
/// A [LiveReader] gives what a player reads: the packets, the frame index and the ticks held.
pub struct LiveTape {
    shared: Arc<Shared>,
    writer: StoreWriter,
    options: LiveOptions,
    lanes: [Option<Lane>; 2],
    video: Video,
    joint: Joint,
    /// Past the last packet of any stream
    end: Option<Tick>,
}

impl core::fmt::Debug for LiveTape {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveTape")
            .field("run", &self.shared.run)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

/// The video's place in [LiveTape::lanes], and its stream's index.
const VIDEO: usize = 0;
/// The sound's.
const SOUND: usize = 1;

/// The definitions of lane `lane`'s track.
fn defs(lane: usize) -> PacketTrackDefs {
    let (number, name) = if lane == VIDEO { (1, "video") } else { (2, "sound") };
    PacketTrackDefs::new(&PacketTrackSpec {
        number,
        keys_number: None,
        clock: CLOCK_NUMBER,
        key: ww_tape::track_key(ww_tape::api_root_id("eventfull_packets"), &[Segment::Name("live"), Segment::Name(name)]),
        label: format!("live.{name}"),
        dimensions: Vec::new(),
    })
}

impl LiveTape {
    /// A tape with nothing on it, in a store in memory of its own: its run is `record`, its timeline counts nanoseconds on the
    /// clock `clock`.
    ///
    /// # Errors
    ///
    /// The store refused, for one a [LiveOptions::bytes_max] under its least.
    ///
    /// # Panics
    ///
    /// Never: the clock of nanoseconds it makes is a valid one.
    pub fn new(record: &RunRecordOwned, clock: ClockKey, options: LiveOptions) -> Result<Self, PacketTrackError> {
        let bound = MemoryBound::dropping(options.bytes_max.get());
        let store = Arc::new(Store::memory(StoreOptions::deterministic(), bound)?);
        let mut o = RunOptions::live();
        // nothing outlasts the process, and no input is read: no log, no sync, no lineage
        (o.live_log, o.lineage, o.sync) = (None, None, SyncPolicy::None);
        let mut writer = store.begin_run(record, o)?;
        let media = Clock::with_tick_resolution(clock, ClockOrigin::MediaStart, Rate::new(Magnitude::pow10(9)), "media".into())
            .expect("a clock of nanoseconds is one");
        writer.add_clock(&media)?;
        let shared = Shared {
            run: writer.id(),
            store,
            clock,
            frames: Arc::default(),
            state: RwLock::default(),
        };
        Ok(Self {
            shared: Arc::new(shared),
            writer,
            options,
            lanes: [None, None],
            video: Video::default(),
            joint: Joint::default(),
            end: None,
        })
    }

    /// What reads the tape while it is written, on any thread.
    pub fn reader(&self) -> LiveReader {
        LiveReader { shared: Arc::clone(&self.shared) }
    }

    /// Take the segment `source` in, read to its end on this thread. `at` is where its host has it on the timeline, by its date
    /// for instance: it tells a segment sent again from a clock that started anew, and how long a hole before it is. Its first
    /// video and its first sound are kept.
    ///
    /// # Errors
    ///
    /// The segment does not read, the store refused, or `cancel` was set. The packets before the error are kept, and the next
    /// segment goes on after them.
    pub fn segment(&mut self, source: ff::MediaSource, at: Option<Tick>, cancel: &AtomicBool) -> Result<Arrived, ff::FfmpegError> {
        for lane in self.lanes.iter_mut().flatten() {
            lane.begun = false;
        }
        let mut sink = Sink { tape: self, at, joined: None, arrived: Arrived::default() };
        let pump = ff::Pump::open_source(source, ff::PumpOptions { video: None, sound: false });
        let read = pump.and_then(|p| p.run(&mut [&mut sink], &mut [], cancel));
        let arrived = sink.arrived;
        self.publish(true)?;
        read?;
        Ok(arrived)
    }

    /// No more comes: play pauses at the end of what is held instead of waiting there.
    pub fn finish(&mut self) -> Result<(), PacketTrackError> {
        let placed = &mut self.video.placed;
        self.video.placement.finish(&mut |p| placed.push(p));
        self.publish(false)
    }

    /// Seal what came, drop the oldest past the limits, and show both to the readers.
    fn publish(&mut self, live: bool) -> Result<(), PacketTrackError> {
        for lane in self.lanes.iter_mut().flatten() {
            lane.writer.seal()?;
        }
        if let Some(end) = self.end {
            self.shared.store.drop_before(self.writer.id(), Tick(end.0.saturating_sub(self.options.kept.0)))?;
        }
        let video = &mut self.video;
        if let Some(lane) = &self.lanes[VIDEO] {
            let first = lane.writer.first_held();
            let gone = video.keys.partition_point(|(item, _)| *item < first);
            video.keys.drain(..gone);
            self.shared.frames.go_on(&video.placed, video.keys.front().map(|(_, at)| *at));
            video.placed.clear();
        }
        let ends = [
            self.shared.frames.span().map(TickSpan::end),
            self.lanes[SOUND].as_ref().map(|l| l.end),
        ];
        let latest = ends.iter().flatten().max().copied();
        let end = ends.iter().flatten().filter(|e| latest.is_some_and(|l| l.0 - e.0 <= LAG_MAX)).min().copied();
        let start = match (&self.lanes[VIDEO], &self.lanes[SOUND]) {
            (Some(_), _) => self.shared.frames.span().map(TickSpan::start),
            (None, Some(lane)) => lane.writer.first_tick_held(),
            (None, None) => None,
        };
        let mut state = self.shared.state.write().unwrap_or_else(PoisonError::into_inner);
        state.has_video = self.lanes[VIDEO].is_some();
        state.has_sound = self.lanes[SOUND].is_some();
        let span = start.zip(end).and_then(|(start, end)| TickSpan::new(start.min(end), end));
        state.reach = span.or(state.reach.map(|r| r.span)).map(|span| LiveReach { span, live });
        Ok(())
    }

    /// Lane `at`, its parameters as `seen` by the demuxer: opened by its first packet.
    fn lane(&mut self, at: usize, seen: &ff::StreamParams) -> Result<&mut Lane, PacketTrackError> {
        let slot = self.lanes.get_mut(at).expect("a lane is the video or the sound");
        let known = slot.is_some();
        if !known {
            let defs = defs(at);
            let track = self.writer.add_events_track_with(&defs.packets, crate::PACKETS)?;
            *slot = Some(Lane {
                writer: PacketWriter::new(self.writer.id(), track, None).repeat_setup(),
                seen: seen.clone(),
                params: ff::StreamParams { index: at, ..seen.clone() },
                shift: 0,
                last: None,
                end: Tick(0),
                begun: false,
            });
        }
        let lane = slot.as_mut().expect("a lane opened above");
        if lane.seen != *seen {
            lane.seen = seen.clone();
            // a container that does not say a bit rate has it guessed from each segment
            let params = ff::StreamParams { index: at, bit_rate: lane.params.bit_rate, ..seen.clone() };
            if params != lane.params {
                lane.params = ff::StreamParams { bit_rate: seen.bit_rate, ..params };
            }
        }
        Ok(lane)
    }
}

/// A segment's packets on their way onto the tape.
struct Sink<'a> {
    tape: &'a mut LiveTape,
    at: Option<Tick>,
    /// How the segment follows the one before it, once its first packet came
    joined: Option<(i128, Joined)>,
    arrived: Arrived,
}

/// `ts` of time base `tb` in nanoseconds.
fn ns_of(ts: i64, tb: ff::Ratio) -> i128 {
    i128::from(ts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den.max(1))
}

/// `ns` nanoseconds in units of `tb`, to the nearest.
// spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
fn units_of(ns: i128, tb: ff::Ratio) -> Option<i64> {
    let unit = i128::from(tb.num.max(1)) * 1_000_000_000;
    i64::try_from((ns * i128::from(tb.den) + unit / 2).div_euclid(unit)).ok()
}

impl Sink<'_> {
    fn take(&mut self, p: &ff::SourcePacket<'_>) -> Result<(), PacketTrackError> {
        let at = match p.kind() {
            ff::PacketKind::Video => VIDEO,
            ff::PacketKind::Sound => SOUND,
            ff::PacketKind::Other(_) => return Ok(()),
        };
        let tb = p.time_base();
        let Some(decode) = p.dts().or(p.pts()) else {
            self.arrived.left_out += 1;
            return Ok(());
        };
        let tape = &mut *self.tape;
        let hole_max = tape.options.hole_max.0;
        let (shift, joined) = if let Some(joined) = self.joined {
            joined
        } else {
            let joined = tape.joint.segment(p.origin_ns(), tape.end, self.at, hole_max);
            self.arrived.at = i64::try_from(p.origin_ns() + joined.0).ok().map(Tick);
            *self.joined.insert(joined)
        };
        let (mut joint, end) = (tape.joint.clone(), tape.end);
        let lane = tape.lane(at, p.params())?;
        if !core::mem::replace(&mut lane.begun, true) {
            lane.shift = shift;
        } else if let Some(last) = lane.last {
            lane.shift = joint.packet(ns_of(decode, tb), lane.shift, last, end.unwrap_or(last));
        }
        let by = units_of(lane.shift, tb).ok_or(PacketTrackError::Range)?;
        let moved = |ts: i64| ts.checked_add(by).ok_or(PacketTrackError::Range);
        let tick = |ts: i64| ticks_of(ts, tb).map(|t| Tick(t.0)).ok_or(PacketTrackError::Range);
        let (pts, dts) = (p.pts().map(moved).transpose()?, p.dts().map(moved).transpose()?);
        let (decode, frame) = (tick(moved(decode)?)?, pts.map(tick).transpose()?);
        let sent_again = joined == Joined::Clock && lane.last.is_some_and(|l| decode <= l);
        // a decode starts at a keyframe: nothing before the first one shows
        let too_early = at == VIDEO && lane.last.is_none() && !p.keyframe();
        if sent_again || too_early {
            tape.joint = joint;
            self.arrived.left_out += 1;
            return Ok(());
        }
        // the first pictures of a stream placed anew may decode before the last ones of the stream before it
        let decode = lane.last.map_or(decode, |l| decode.max(l));
        if lane.last.is_some() && decode.0.saturating_sub(lane.end.0) > hole_max.min(LAG_MAX) {
            lane.writer.gap();
        }
        let item = lane.writer.items();
        lane.writer.push(&PacketIn {
            params: &lane.params,
            origin_ns: 0,
            pts,
            dts,
            duration: p.duration(),
            decode_at: Some(decode),
            frame,
            keyframe: p.keyframe(),
            frame_type: p.frame_type(),
            side_data: p.side_data().collect(),
            data: p.data(),
        })?;
        let duration = frame_duration(p.duration(), i64::from(tb.num), i64::from(tb.den));
        let shown = frame.unwrap_or(decode);
        lane.last = Some(decode);
        lane.end = lane.end.max(Tick(shown.0.saturating_add(duration.0)));
        tape.end = Some(end.map_or(lane.end, |e| e.max(lane.end)));
        tape.joint = joint;
        if at == VIDEO {
            let video = &mut tape.video;
            if p.keyframe() {
                video.keys.push_back((item, shown));
            }
            let placed = &mut video.placed;
            let frame = frame.map(|f| FrameIn { start: f.0, keyframe: p.keyframe(), duration });
            video.placement.packet(decode.0, frame, &mut |p| placed.push(p));
        }
        self.arrived.packets += 1;
        Ok(())
    }
}

impl ff::PacketSink for Sink<'_> {
    fn stream(&mut self, _params: &ff::StreamParams) -> Result<(), ff::FfmpegError> {
        Ok(())
    }

    fn packet(&mut self, packet: &ff::SourcePacket<'_>) -> Result<(), ff::FfmpegError> {
        Ok(self.take(packet)?)
    }

    fn finish(&mut self) -> Result<(), ff::FfmpegError> {
        Ok(())
    }
}

/// A [LiveTape] as its readers see it, while it is written and after.
#[derive(Clone)]
pub struct LiveReader {
    shared: Arc<Shared>,
}

impl core::fmt::Debug for LiveReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveReader")
            .field("run", &self.shared.run)
            .field("reach", &self.reach())
            .finish_non_exhaustive()
    }
}

impl LiveReader {
    fn state(&self) -> State {
        *self.shared.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is held now; None until a segment with a picture came, or with sound for a stream without video.
    pub fn reach(&self) -> Option<LiveReach> {
        self.state().reach
    }

    /// The video's packets, for a [`VideoReader`](ff::VideoReader); None while no video came.
    pub fn video(&self) -> Result<Option<ff::MediaSource>, PacketTrackError> {
        self.state().has_video.then(|| self.packets(VIDEO)).transpose()
    }

    /// The sound's packets, for a [`SoundReader`](ff::SoundReader); None while no sound came.
    pub fn sound(&self) -> Result<Option<ff::MediaSource>, PacketTrackError> {
        self.state().has_sound.then(|| self.packets(SOUND)).transpose()
    }

    fn packets(&self, lane: usize) -> Result<ff::MediaSource, PacketTrackError> {
        let ids = TrackIds { packets: defs(lane).packets_id(), keys: None };
        let packets = TapePackets::open(Arc::clone(&self.shared.store), self.shared.run, &[ids])?;
        Ok(ff::MediaSource::Packets(Box::new(packets)))
    }

    /// The video's frame index: empty without video.
    pub fn frames(&self) -> Arc<dyn FrameIndex> {
        let frames: Arc<dyn FrameIndex> = Arc::<LiveFrames>::clone(&self.shared.frames);
        frames
    }

    /// The clock the timeline counts on.
    pub fn clock(&self) -> ClockKey {
        self.shared.clock
    }

    /// The store that holds the tape, for what else it gives: a subscription to its changes, the bytes held, a spill into a
    /// file ([Store::spill]).
    pub fn store(&self) -> &Arc<Store> {
        &self.shared.store
    }

    /// The run the stream is written to.
    pub fn run(&self) -> RunId {
        self.shared.run
    }
}
