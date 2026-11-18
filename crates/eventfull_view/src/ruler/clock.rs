//! A second clock's comb (frame 12): round device times placed through its map under the host ruler, a segment
//! boundary as a jump; or, for a clock without a map, its own comb on its lane group (TL-23).

use eventfull_time::{Clock, ClockMap, MapSegment, Tick};

use super::{LabelFit, LabelSpec, RulerLabel, RulerTick, Run, Scale, Slots, comb, fmt_off, fmt_seconds, label_level, levels, place};
use crate::axis::{TimeAxis, tick_ns};

/// A device comb's ticks are this share of the host's.
pub const DEVICE_TICK_SCALE: f64 = 0.7;
/// Room across a vertical device comb for its labels, in points.
pub const DEVICE_LABEL_ROOM_V: f64 = 70.0;

/// A map segment boundary on the comb.
#[derive(Debug, Clone, PartialEq)]
pub struct Jump {
    /// Points along the axis.
    pub along: f64,
    /// "+1.8 ms jump": how far the device clock reads on at the boundary.
    pub text: String,
}

/// The ticks, labels and jumps of a second clock's comb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClockComb {
    /// Ticks at round device times, [Scale::Wall].
    pub ticks: Vec<RulerTick>,
    /// Device seconds since its origin, "1234.560 s".
    pub labels: Vec<RulerLabel>,
    /// Map segment boundaries.
    pub jumps: Vec<Jump>,
}

fn seconds_text(n: i128, step: i64) -> String {
    fmt_seconds(n, step)
}

fn label_spec() -> LabelSpec<'static> {
    LabelSpec {
        origin: 0,
        text: &seconds_text,
        prefix: false,
        lines: 1,
        room_v: DEVICE_LABEL_ROOM_V,
    }
}

/// The comb of `device`, mapped to the axis' clock `host` by `map` (device to host), over `axis`.
pub fn mapped_comb(axis: &TimeAxis, host: &Clock, device: &Clock, map: &ClockMap, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb::default();
    let (num, den) = device.ticks_per_second().parts();
    let dev_ns_per_tick = den as f64 * 1e9 / num as f64;
    let mut slots = Slots::default();
    let segs = map.segments();
    out.jumps = jumps(axis, host, segs, dev_ns_per_tick);
    // labels keep clear of each jump's line and its pill after it
    for j in &out.jumps {
        slots.take(j.along - 2.0, j.along + 4.0 + fit.size(&j.text, true) + 8.0);
    }
    for seg in segs {
        let Some(aff) = axis.anchor().affine(host, seg) else { return out };
        let Some((n0, frac0)) = tick_ns(device, seg.a0()) else { continue };
        // device nanoseconds from n0 to host seconds from the anchor, and back
        let s_at = |n: i128| aff.x0 + ((n - n0) as f64 - frac0 * 1e9) / dev_ns_per_tick * aff.per_tick;
        let n_at = |s: f64| n0 + (((s - aff.x0) / aff.per_tick) * dev_ns_per_tick + frac0 * 1e9) as i128;
        let seg_end = seg.a1().and_then(|a1| tick_ns(device, a1)).map(|(n, _)| n);
        let dev_s_per_px = axis.s_per_px() * dev_ns_per_tick * 1e-9 / aff.per_tick;
        let lv = levels(dev_s_per_px);
        let mut runs = Vec::new();
        for p in axis.pieces() {
            let lo = n_at(p.t0_s).max(n0);
            let hi = seg_end.map_or(n_at(p.t1_s), |e| n_at(p.t1_s).min(e - 1));
            if hi < lo {
                continue;
            }
            runs.push(Run {
                lo_ns: lo,
                hi_ns: hi,
                base_ns: lo,
                base_along: p.along(s_at(lo)),
                px_per_ns: 1.0 / dev_s_per_px * 1e-9,
            });
        }
        comb(&runs, &lv, 0, DEVICE_TICK_SCALE, Scale::Wall, &mut out.ticks);
        if let Some(l) = label_level(&runs, &lv, &label_spec(), fit) {
            place(&l, Scale::Wall, axis.len_px(), fit, &mut slots, 1, &mut out.labels);
        }
    }
    out
}

/// The map's segment boundaries on the axis, each with how far the device clock reads on there.
fn jumps(axis: &TimeAxis, host: &Clock, segs: &[MapSegment], dev_ns_per_tick: f64) -> Vec<Jump> {
    let mut out = Vec::new();
    for (seg, next) in segs.iter().zip(segs.iter().skip(1)) {
        let (Some(aff), Some(next_aff)) = (axis.anchor().affine(host, seg), axis.anchor().affine(host, next)) else {
            continue;
        };
        let x = next_aff.x(next.a0());
        if let Some(along) = axis.along_at(x) {
            let before = seg.a0().0 as f64 + (x - aff.x0) / aff.per_tick;
            let jump_ns = (next.a0().0 as f64 - before) * dev_ns_per_tick;
            out.push(Jump {
                along,
                text: format!("{} jump", fmt_off(jump_ns.round() as i128)),
            });
        }
    }
    out
}

/// The comb of a clock without a map on its own axis: `axis` counts `clock` itself.
pub fn own_comb(axis: &TimeAxis, clock: &Clock, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb::default();
    let Some(_) = tick_ns(clock, Tick(0)) else { return out };
    let lv = levels(axis.s_per_px());
    let runs = super::runs(axis);
    comb(&runs, &lv, 0, DEVICE_TICK_SCALE, Scale::Wall, &mut out.ticks);
    if let Some(l) = label_level(&runs, &lv, &label_spec(), fit) {
        place(&l, Scale::Wall, axis.len_px(), fit, &mut Slots::default(), 1, &mut out.labels);
    }
    out
}
