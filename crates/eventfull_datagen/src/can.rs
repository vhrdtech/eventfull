//! CAN bus traffic: frames in bursts with ids, data, warnings and error frames, on a 1 ns clock.
//!
//! [traffic] is the run of frame 2 of the UI design: 120 s of `can0.frames` with two busy stretches, a 35 s idle
//! stretch carrying a 1 Hz heartbeat, and 4 errors.

use eventfull_time::FloatSecs;

use crate::Rng;

/// The ids frames carry.
pub const IDS: [u16; 6] = [0x123, 0x0C4, 0x2A0, 0x18F, 0x301, 0x7DF];

/// The heartbeat's id.
pub const HEARTBEAT_ID: u16 = 0x7DF;

/// What went wrong with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// A good frame.
    None,
    /// A frame with a warning, such as a retransmission.
    Warning,
    /// A CRC error found at a stuff bit.
    Crc {
        /// The bit the error was found at.
        stuff_bit: u8,
    },
    /// A form error.
    Form,
}

/// One CAN frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Start tick, ns.
    pub start: i64,
    /// End tick, ns.
    pub end: i64,
    /// The 11-bit id.
    pub id: u16,
    /// The data bytes, 0 to 8.
    pub data: Vec<u8>,
    /// What went wrong, if anything.
    pub fault: Fault,
}

const NS_PER_S: f64 = 1e9;
/// A frame's length on the bus.
const FRAME_LEN: FloatSecs = FloatSecs::of(0.000_26);
/// The heartbeat frame's length.
const HEARTBEAT_FRAME_LEN: FloatSecs = FloatSecs::of(0.000_22);
/// The share of frames carrying a warning.
const WARNING_SHARE: f64 = 0.006;

/// Seconds as ns ticks, floored.
fn ticks(s: f64) -> i64 {
    (s * NS_PER_S) as i64
}

/// Bursts of frames from `t0` to `t1`: a burst every `every` on average (exponential gaps), `per_burst` frames on
/// average each, back to back with short gaps.
pub fn bursts(seed: u64, (t0, t1): (FloatSecs, FloatSecs), every: FloatSecs, per_burst: f64) -> Vec<Frame> {
    let (t0_s, t1_s, every_s, frame_s) = (t0.get(), t1.get(), every.get(), FRAME_LEN.get());
    let mut r = Rng::new(seed);
    let mut out = Vec::new();
    let mut t = t0_s + r.exponential(every_s * 0.5 * NS_PER_S) as f64 / NS_PER_S;
    while t < t1_s {
        let n = (per_burst * (0.4 + 1.2 * r.unit())) as usize + 1;
        for _ in 0..n {
            let id = IDS.get(r.range(0, 5) as usize).copied().unwrap_or(HEARTBEAT_ID);
            let dlc = r.range(1, 8) as usize;
            let data = (0..dlc).map(|_| r.range(0, 255) as u8).collect();
            let fault = if r.unit() < WARNING_SHARE { Fault::Warning } else { Fault::None };
            out.push(Frame { start: ticks(t), end: ticks(t + frame_s), id, data, fault });
            t += frame_s * (1.05 + 0.75 * r.unit());
        }
        t += r.exponential(every_s * NS_PER_S) as f64 / NS_PER_S;
    }
    out
}

/// The stretch [busy] makes at a time.
const BUSY_STRETCH: FloatSecs = FloatSecs::of(10.0);

/// A bus busy without end from 0 s: [bursts] every `every` of `per_burst` frames, made [BUSY_STRETCH] at a time; a
/// share `error_share` of frames are CRC errors.
///
/// Take as many frames as needed: memory stays one stretch.
pub fn busy(seed: u64, every: FloatSecs, per_burst: f64, error_share: f64) -> impl Iterator<Item = Frame> {
    let mut r = Rng::new(seed ^ 0xE77);
    let stretch_s = BUSY_STRETCH.get();
    let mut t0_s = 0.0;
    (0u64..).flat_map(move |k| {
        let span = (FloatSecs::of(t0_s), FloatSecs::of(t0_s + stretch_s));
        let mut v = bursts(seed.wrapping_add(k), span, every, per_burst);
        for f in &mut v {
            if r.unit() < error_share {
                f.fault = Fault::Crc { stuff_bit: 41 };
            }
        }
        // the next stretch starts after this one's last frame, so starts stay in order
        t0_s = v.last().map_or(t0_s + stretch_s, |f| (f.end as f64 / NS_PER_S).max(t0_s + stretch_s));
        v
    })
}

/// The heartbeat: one frame each second from `t0` while before `t1`.
pub fn heartbeat(t0: FloatSecs, t1: FloatSecs) -> Vec<Frame> {
    let mut out = Vec::new();
    let mut t = t0.get();
    while t < t1.get() {
        out.push(Frame {
            start: ticks(t),
            end: ticks(t + HEARTBEAT_FRAME_LEN.get()),
            id: HEARTBEAT_ID,
            data: vec![0x02, 0x01],
            fault: Fault::None,
        });
        t += 1.0;
    }
    out
}

/// Frame 2's run of `seed`.
///
/// Busy from 0 to 40 s, a heartbeat each second from 40.3 s to 75 s, busy again to 120 s; a CRC error in the 4th frame
/// after 31.45 s and form errors in the 1st, 3rd and 5th after 101.2 s.
pub fn traffic(seed: u64) -> Vec<Frame> {
    let s = FloatSecs::of;
    let mut v = bursts(seed, (s(0.0), s(40.0)), s(0.008), 7.0);
    v.extend(heartbeat(s(40.3), s(75.0)));
    v.extend(bursts(seed.wrapping_add(1), (s(75.0), s(120.0)), s(0.0041), 9.0));
    v.sort_by_key(|f| f.start);
    let after = |v: &[Frame], s: f64| v.iter().position(|f| f.start > ticks(s)).unwrap_or(0);
    let crc = after(&v, 31.45) + 3;
    if let Some(f) = v.get_mut(crc) {
        f.fault = Fault::Crc { stuff_bit: 41 };
    }
    let form = after(&v, 101.2);
    for k in [0, 2, 4] {
        if let Some(f) = v.get_mut(form + k) {
            f.fault = Fault::Form;
        }
    }
    v
}

/// Frame v02's run of `seed`: [traffic], with two frames on one tick 3 ms before its CRC error and a 64-byte CAN FD
/// frame 1.5 ms after it, frames within 0.8 ms of either taken out.
pub fn packets(seed: u64) -> Vec<Frame> {
    let mut v = traffic(seed);
    let crc = v.iter().find(|f| matches!(f.fault, Fault::Crc { .. })).map_or(0, |f| f.start);
    let (pair, fd) = (crc - ticks(0.003), crc + ticks(0.0015));
    let clear = ticks(0.0008);
    v.retain(|f| (f.start - pair).abs() > clear && (f.start - fd).abs() > clear);
    for id in [0x0C4, 0x2A0] {
        v.push(Frame {
            start: pair,
            end: pair + ticks(FRAME_LEN.get()),
            id,
            data: vec![0x10, 0x27, 0x05, 0x00],
            fault: Fault::None,
        });
    }
    let data = (0u8..64).map(|k| k.wrapping_mul(37).wrapping_add(11)).collect();
    v.push(Frame {
        start: fd,
        end: fd + ticks(0.000_12),
        id: 0x301,
        data,
        fault: Fault::None,
    });
    v.sort_by_key(|f| f.start);
    v
}
