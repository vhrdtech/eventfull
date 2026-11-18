//! A second clock's comb (frame 12): round device times placed through its map under the host ruler, a segment
//! boundary as a jump; or, for a clock without a map, its own comb on its lane group (TL-23).

use eventfull_time::{Clock, ClockMap, MapSegment};

use super::{
    Instant, LabelFit, LabelSpec, RULER_LEN_PX_MAX, Room, RulerLabel, RulerTick, Run, Rung, Scale, Slots, Steps, comb, fmt_off,
    fmt_seconds, label_level, ladder, levels, place,
};
use crate::axis::TimeAxis;
use crate::exact::Grid;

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
    /// The ruler size it was fitted at, [LabelFit::scale]; the painter draws across at it.
    pub scale: f64,
}

/// Lays out the comb of `g` over `runs`, its labels clear of `slots`.
fn comb_on(runs: &[Run], g: &Grid, s_per_px: f64, len: f64, fit: &LabelFit, slots: &mut Slots, out: &mut ClockComb) {
    let lad = ladder(g, false);
    let lv = levels(&lad, s_per_px);
    let st = Steps {
        grid: g,
        ladder: &lad,
        levels: &lv,
        origin: Instant { sec: 0, sub: 0 },
    };
    comb(runs, &st, DEVICE_TICK_SCALE, Scale::Wall, &mut out.ticks);
    let text = |t: Instant, r: Rung| Some(fmt_seconds(t, g, r.digits()));
    let spec = LabelSpec {
        text: &text,
        wall: None,
        lines: 1,
        room_v: fit.px(DEVICE_LABEL_ROOM_V),
    };
    if let Some(l) = label_level(runs, &st, &spec, fit) {
        let hard = slots.len();
        let mut room = Room {
            len,
            room_v: fit.px(DEVICE_LABEL_ROOM_V),
            lines: 1,
            slots,
            hard,
            fade_px: fit.fade_px,
        };
        place(&l, Scale::Wall, fit, &mut room, &mut out.labels);
    }
}

/// The comb of `device`, mapped to the axis' clock `host` by `map` (device to host), over `axis`.
pub fn mapped_comb(axis: &TimeAxis, host: &Clock, device: &Clock, map: &ClockMap, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb { scale: fit.scale, ..ClockComb::default() };
    let Some(gd) = Grid::of(device) else { return out };
    let (dn, dd) = gd.rate();
    let max = axis.len_px().min(RULER_LEN_PX_MAX);
    let mut slots = Slots::default();
    let segs = map.segments();
    out.jumps = jumps(axis, host, segs, &gd);
    // labels keep clear of each jump's line and its pill after it
    for j in &out.jumps {
        slots.take(j.along - 2.0, j.along + 4.0 + fit.size(&j.text, true) + 8.0);
    }
    for seg in segs {
        let Some(aff) = axis.anchor().affine(host, seg) else { return out };
        // host seconds per device second
        let k = aff.per_tick * dn as f64 / dd as f64;
        if !(k.is_finite() && k > 0.0) {
            continue;
        }
        let i0 = gd.tick(seg.a0());
        let s_at = |t: Instant| aff.x0 + gd.seconds(t, i0) * k;
        let i_at = |s: f64, up: bool| gd.offset(i0, (s - aff.x0) / k, up);
        let seg_last = match seg.a1() {
            Some(a1) => match gd.units(gd.tick(a1)) {
                Some(u) => Some(gd.from_units(u - 1)),
                None => continue,
            },
            None => None,
        };
        let dev_s_per_px = axis.s_per_px() / k;
        let mut runs = Vec::new();
        for p in axis.pieces().iter().filter(|p| p.along0 < max) {
            let t1 = if p.along1 > max { p.seconds(max) } else { p.t1_s };
            let lo = i_at(p.t0_s, true).max(i0);
            let hi = seg_last.map_or(i_at(t1, false), |e| i_at(t1, false).min(e));
            if hi < lo {
                continue;
            }
            runs.push(Run {
                lo,
                hi,
                base: lo,
                base_along: p.along(s_at(lo)),
                px_per_s: 1.0 / dev_s_per_px,
                fade: 1.0,
            });
        }
        comb_on(&runs, &gd, dev_s_per_px, max, fit, &mut slots, &mut out);
    }
    out
}

/// The map's segment boundaries on the axis, each with how far the device clock reads on there, exactly: with the
/// slope `sn / sd` host ticks per device tick, the device reads on by `(Δa·sn − Δb·sd) / sn` ticks.
fn jumps(axis: &TimeAxis, host: &Clock, segs: &[MapSegment], gd: &Grid) -> Vec<Jump> {
    let (dn, dd) = gd.rate();
    let mut out = Vec::new();
    for (seg, next) in segs.iter().zip(segs.iter().skip(1)) {
        let Some(next_aff) = axis.anchor().affine(host, next) else {
            continue;
        };
        let Some(along) = axis.along_at(next_aff.x(next.a0())) else {
            continue;
        };
        let (sn, sd) = seg.slope().parts();
        let (sn, sd) = (i128::from(sn), i128::from(sd));
        let da = i128::from(next.a0().0) - i128::from(seg.a0().0);
        let db = i128::from(next.b0().0) - i128::from(seg.b0().0);
        let units = da.checked_mul(sn).zip(db.checked_mul(sd)).and_then(|(a, b)| a.checked_sub(b)?.checked_mul(dd));
        let (Some(units), Some(per_s)) = (units, sn.checked_mul(dn)) else {
            continue;
        };
        out.push(Jump { along, text: format!("{} jump", fmt_off(units, per_s)) });
    }
    out
}

/// The comb of a clock without a map on its own axis: `axis` counts `clock` itself.
pub fn own_comb(axis: &TimeAxis, clock: &Clock, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb { scale: fit.scale, ..ClockComb::default() };
    if Grid::of(clock).as_ref() != Some(axis.grid()) {
        return out;
    }
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    comb_on(&super::runs(axis), axis.grid(), axis.s_per_px(), len, fit, &mut Slots::default(), &mut out);
    out
}
