//! Synthetic video packet streams and the whole-track frame scan, for tests and benches (feature `synth`).
//!
//! [Stream] makes a stream's packets in decode order, B-frames reordered, with the faults a frame index must place as
//! a scan does: packets without a frame, late frames, a tick given twice, frames held far past their packet, frames
//! that decode before a keyframe and show after it, leading frames. [scan] is the frame index as a player built it
//! before [TapeFrames](crate::TapeFrames): every packet of the track read and placed, kept here to check against.

use std::collections::BTreeMap;

use eventfull_ffmpeg as ff;
use eventfull_picture::{FrameList, IndexedFrame};
use eventfull_time::{Tick, Ticks};

use crate::error::PacketTrackError;
use crate::read::TrackFile;
use crate::write::{PacketIn, PacketWriter};

/// The time base of a synthetic stream at a whole number of frames a second: 90 kHz.
pub const TIME_BASE: ff::Ratio = ff::Ratio { num: 1, den: 90_000 };

/// A video stream's parameters: H.264 at `rate` frames a second, its timestamps in `time_base`.
pub fn video_params(rate: ff::Ratio, time_base: ff::Ratio) -> ff::StreamParams {
    ff::StreamParams {
        index: 0,
        kind: ff::PacketKind::Video,
        codec: "h264".to_owned(),
        codec_tag: 0,
        time_base,
        extradata: Vec::new(),
        bit_rate: 0,
        bits_per_coded_sample: 0,
        bits_per_raw_sample: 0,
        profile: -1,
        level: -1,
        side_data: Vec::new(),
        media: ff::MediaParams::Video(ff::VideoParams {
            width: 320,
            height: 180,
            format: Some("yuv420p".to_owned()),
            sample_aspect: ff::Ratio { num: 1, den: 1 },
            frame_rate: Some(rate),
            field_order: 1,
            color_range: 1,
            color_primaries: 2,
            color_trc: 2,
            color_space: 2,
            chroma_location: 0,
            video_delay: 2,
        }),
    }
}

/// How often each fault comes, in packets per 1000.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Faults {
    /// A packet without a pts.
    pub frameless: u32,
    /// A frame that shows before frames already shown.
    pub late: u32,
    /// A frame at the tick of the packet before.
    pub twice: u32,
    /// A frame that shows 40 frames after its place: held past the reorder bound.
    pub far: u32,
    /// The last frame before a keyframe shows after it.
    pub crossing: u32,
    /// A frame after a keyframe that shows before it.
    pub leading: u32,
    /// A packet whose duration is not given.
    pub no_duration: u32,
}

/// A synthetic video stream: `frames` frames at `rate` frames a second, timestamps in `time_base`, an IDR picture
/// every `gop`, `b_frames` B-frames between references, `faults` from the seed `seed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stream {
    pub frames: u64,
    pub rate: ff::Ratio,
    /// The time base, in which a frame lasts a whole number of units: [TIME_BASE] for a whole number of frames a
    /// second, `1/60000` for 60000/1001.
    pub time_base: ff::Ratio,
    pub gop: u64,
    pub b_frames: u64,
    pub faults: Faults,
    pub seed: u64,
}

/// A packet of a [Stream], in time base units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SynthPacket {
    pub pts: Option<i64>,
    pub dts: i64,
    pub duration: i64,
    pub keyframe: bool,
}

/// A small seeded generator: splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Whether an event of `per_mille` in 1000 comes.
    fn chance(&mut self, per_mille: u32) -> bool {
        per_mille > 0 && self.next() % 1000 < u64::from(per_mille)
    }
}

impl Stream {
    /// A stream of `frames` frames at `fps` frames a second on [TIME_BASE], an IDR picture every `gop`, no B-frames,
    /// no faults.
    pub fn at_fps(frames: u64, fps: i32, gop: u64) -> Self {
        Self {
            frames,
            rate: ff::Ratio { num: fps, den: 1 },
            time_base: TIME_BASE,
            gop,
            b_frames: 0,
            faults: Faults::default(),
            seed: 0,
        }
    }

    /// One frame's length in time base units, rounded down; at least 1.
    pub fn period(&self) -> i64 {
        let (r, tb) = (self.rate, self.time_base);
        let units = i128::from(tb.den) * i128::from(r.den);
        let per = i128::from(tb.num) * i128::from(r.num);
        i64::try_from(units / per.max(1)).unwrap_or(i64::MAX).max(1)
    }

    /// The packets in decode order.
    pub fn packets(&self) -> Vec<SynthPacket> {
        let period = self.period();
        let mut rng = Rng(self.seed);
        // presentation numbers in decode order: each group's IDR, then each reference before the B-frames it ends
        let mut order = Vec::with_capacity(usize::try_from(self.frames).unwrap_or(0));
        let gop = self.gop.max(1);
        let mut start = 0;
        while start < self.frames {
            let end = (start + gop).min(self.frames);
            order.push((start, true));
            let mut prev = start;
            while prev + 1 < end {
                let reference = (prev + self.b_frames + 1).min(end - 1);
                order.push((reference, false));
                order.extend((prev + 1..reference).map(|b| (b, false)));
                prev = reference;
            }
            start = end;
        }
        let delay = i64::from(self.b_frames > 0);
        let f = self.faults;
        let mut out: Vec<SynthPacket> = Vec::with_capacity(order.len());
        for (i, &(n, keyframe)) in order.iter().enumerate() {
            let n = i64::try_from(n).unwrap_or(i64::MAX / 4);
            let dts = (i64::try_from(i).unwrap_or(i64::MAX / 4) - delay) * period;
            let mut pts = Some(n * period);
            let next_is_key = order.get(i + 1).is_some_and(|(_, k)| *k);
            if !keyframe {
                if rng.chance(f.frameless) {
                    pts = None;
                } else if rng.chance(f.late) {
                    pts = Some((n - 5) * period + 7);
                } else if rng.chance(f.twice) {
                    pts = out.last().and_then(|p| p.pts).or(pts);
                } else if rng.chance(f.far) {
                    pts = Some((n + 40) * period + 3);
                } else if next_is_key && rng.chance(f.crossing) {
                    pts = Some((n + 2) * period + 5);
                } else if let Some((key, true)) = i.checked_sub(1).and_then(|j| order.get(j))
                    && rng.chance(f.leading)
                {
                    pts = Some(i64::try_from(*key).unwrap_or(0) * period - period / 2);
                }
            }
            let duration = if rng.chance(f.no_duration) { 0 } else { period };
            out.push(SynthPacket { pts, dts, duration, keyframe });
        }
        out
    }

    /// Write the stream's packets to `writer`, each `payload` bytes, its ticks the nanoseconds of its timestamps from
    /// tick 0.
    pub fn write(&self, writer: &mut PacketWriter, payload: usize) -> Result<(), PacketTrackError> {
        let params = self.params();
        let data = vec![0x5a_u8; payload];
        for p in self.packets() {
            writer.push(&packet_in(&params, &p, &data))?;
        }
        Ok(())
    }

    /// The stream's parameters.
    pub fn params(&self) -> ff::StreamParams {
        video_params(self.rate, self.time_base)
    }
}

/// The nanoseconds of `ts` units of time base `tb`, rounded down.
fn tick(ts: i64, tb: ff::Ratio) -> Tick {
    let ns = (i128::from(ts) * i128::from(tb.num) * 1_000_000_000).div_euclid(i128::from(tb.den).max(1));
    Tick(i64::try_from(ns).unwrap_or(i64::MAX))
}

/// `p` as a writer takes it, its bytes `data`.
pub fn packet_in<'a>(params: &'a ff::StreamParams, p: &SynthPacket, data: &'a [u8]) -> PacketIn<'a> {
    PacketIn {
        params,
        origin_ns: 0,
        pts: p.pts,
        dts: Some(p.dts),
        duration: p.duration,
        decode_at: Some(tick(p.dts, params.time_base)),
        frame: p.pts.map(|ts| tick(ts, params.time_base)),
        keyframe: p.keyframe,
        frame_type: if p.keyframe { ff::FrameType::Idr } else { ff::FrameType::Unknown },
        side_data: Vec::new(),
        data,
    }
}

/// The duration of a frame whose packet gives none: a thirtieth of a second.
const DEFAULT_PERIOD_NS: i64 = 1_000_000_000 / 30;
/// Frames held back for their presentation order: past this many, the earliest is taken as final.
const REORDER_FRAMES_MAX: usize = 32;

/// The frame index of the sealed packets of `file` by a scan of every one of them.
///
/// Each packet's frame is held by its presentation tick until a later packet decodes after it or more than 32 are
/// held; a frame that does not show after the last one is left out. `ended`: the track is whole, every frame held is
/// final. A frame's duration is its packet's, in the time base of the setup in force, else a thirtieth of a second.
///
/// # Panics
///
/// Never: more frames are held than the limit where the first is taken.
pub fn scan(file: &mut TrackFile, ended: bool) -> Result<FrameList, PacketTrackError> {
    let mut list = FrameList::new();
    let mut held: BTreeMap<i64, (bool, i64)> = BTreeMap::new();
    let release = |held: &mut BTreeMap<i64, (bool, i64)>, list: &mut FrameList, final_: &dyn Fn(i64) -> bool| {
        while let Some(entry) = held.first_entry() {
            if !final_(*entry.key()) {
                break;
            }
            let (start, (keyframe, duration_ns)) = entry.remove_entry();
            let frame = IndexedFrame { start: Tick(start), keyframe, offset: None };
            // a late frame is left out
            list.push(frame, Ticks(duration_ns.max(0))).ok();
        }
    };
    let mut item = file.first_item();
    while let Some(p) = file.item(item)? {
        item += 1;
        let packet = p.packet()?;
        release(&mut held, &mut list, &|start| start < p.start);
        let Some(frame) = packet.frame else { continue };
        let setup_item = packet.setup_item;
        let tb = match file.item(setup_item)? {
            Some(s) => s.packet()?.setup.map(|s| (i64::from(s.params.time_base.num), i64::from(s.params.time_base.den))),
            None => None,
        };
        let duration_ns = match tb {
            Some((num, den)) if packet.duration > 0 && den > 0 => {
                i64::try_from(i128::from(packet.duration) * i128::from(num) * 1_000_000_000 / i128::from(den)).unwrap_or(i64::MAX)
            }
            _ => DEFAULT_PERIOD_NS,
        };
        held.insert(frame.0, (packet.keyframe, duration_ns));
        while held.len() > REORDER_FRAMES_MAX {
            let first = *held.keys().next().expect("more frames held than the limit");
            release(&mut held, &mut list, &|start| start <= first);
        }
    }
    if ended {
        release(&mut held, &mut list, &|_| true);
    }
    Ok(list)
}
