//! A second clock's comb (frame 12): round device times placed through its map under the host ruler, a segment
//! boundary as a jump; or, for a clock without a map, its own comb on its lane group (TL-23).

use eventfull_time::{Clock, ClockMap, FloatSecs, MapSegment};

use super::{
    Instant, LabelFit, LabelSpec, RULER_LEN_PX_MAX, Room, RulerLabel, RulerTick, Run, Rung, Scale, Slots, Steps, comb, fmt_seconds,
    label_level, ladder, levels, place,
};
use crate::axis::TimeAxis;
use crate::exact::Grid;
use crate::time_text::duration_of;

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

/// One map segment's stretch of the axis and how fast the device runs there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapRate {
    /// Points along the axis where the segment starts, held to the axis.
    pub along0: f64,
    /// Points along the axis where it ends, held to the axis.
    pub along1: f64,
    /// How much faster than the host the device runs there, in parts per million: positive when it reads on more
    /// than the host. A drawing value, from the segment's exact slope.
    pub ppm: f64,
    /// The device clock jumps at the segment's start.
    pub jump: bool,
}

/// The ticks, labels and jumps of a second clock's comb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClockComb {
    /// Ticks at round device times, [Scale::Wall]. One level choice holds along the whole comb, at the most
    /// compressed segment's scale, so ticks never crowd where the device runs fast and labels read in one step.
    pub ticks: Vec<RulerTick>,
    /// Device seconds since its origin, "1234.560 s".
    pub labels: Vec<RulerLabel>,
    /// Segment boundaries where the device clock jumps; a boundary where the map is continuous is not one.
    pub jumps: Vec<Jump>,
    /// The map's segments in view, in order: their rates and where the device jumps.
    pub rates: Vec<MapRate>,
    /// The ruler size it was fitted at, [LabelFit::scale]; the painter draws across at it.
    pub scale: f64,
    /// [TimeAxis::pan_anchor] of the axis it was laid out on: the painter rounds ticks relative to it.
    pub pan_anchor: f64,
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
        longest: None,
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

/// Points from the anchor past which a segment's start is too far for `f64`: an error of about a thousandth of a point.
const FAR_PX: f64 = 1e12;

/// The device instant, rounded down to a unit of `gd`, at the anchor's tick on the line of `seg`, exactly; `None` past
/// `i128` or for a host clock without a grid.
fn at_anchor(axis: &TimeAxis, host: &Clock, seg: &MapSegment, gd: &Grid) -> Option<Instant> {
    if axis.anchor().clock != host.key() {
        return None;
    }
    let (sn, sd) = seg.slope().parts();
    let (dn, dd) = gd.rate();
    let ticks = i128::from(axis.anchor().tick.0) - i128::from(seg.b0().0);
    let ticks = ticks.checked_mul(i128::from(sd))?;
    let (whole, rest) = (ticks.div_euclid(i128::from(sn)), ticks.rem_euclid(i128::from(sn)));
    let per_tick = dd.checked_mul(gd.per_s() / dn)?;
    let part = rest.checked_mul(per_tick)? / i128::from(sn);
    let units = whole.checked_mul(per_tick)?.checked_add(part)?;
    Some(gd.add(gd.tick(seg.a0()), gd.from_units(units)))
}

/// The segments of `segs` that reach into `axis`, found by bisection: the map may hold any number.
fn in_view<'a>(axis: &TimeAxis, host: &Clock, segs: &'a [MapSegment]) -> &'a [MapSegment] {
    let x = |s: &MapSegment| axis.anchor().affine(host, s).map_or(f64::NAN, |a| a.x0);
    let first = segs.partition_point(|s| x(s) <= axis.start().get()).saturating_sub(1);
    let end = segs.partition_point(|s| x(s) < axis.end().get());
    segs.get(first..end.max(first)).unwrap_or_default()
}

/// The comb of `device`, mapped to the axis' clock `host` by `map` (device to host), over `axis`.
///
/// Each segment draws the device's round times at its own slope, so the comb squeezes and stretches along the axis
/// where the map's rate wanders. The levels are those of the most compressed segment in view, so ticks keep
/// [APPEAR_PX](super::APPEAR_PX) apart and labels fit everywhere. The map is strictly increasing, so no device time
/// repeats. Cost: a bisection of the map, then the segments and ticks in view.
pub fn mapped_comb(axis: &TimeAxis, host: &Clock, device: &Clock, map: &ClockMap, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb {
        scale: fit.scale,
        pan_anchor: axis.pan_anchor(),
        ..ClockComb::default()
    };
    let Some(gd) = Grid::of(device).map(|g| g.for_zoom(axis.s_per_px())) else {
        return out;
    };
    if map.to() != host.key() || map.from() != device.key() {
        return out;
    }
    let (dn, dd) = gd.rate();
    let max = axis.len_px().min(RULER_LEN_PX_MAX);
    let segs = in_view(axis, host, map.segments());
    let mut slots = Slots::default();
    out.jumps = jumps(axis, host, segs, &gd);
    // labels keep clear of each jump's line and its pill after it
    for j in &out.jumps {
        slots.take(j.along - 2.0, j.along + 4.0 + fit.size(&j.text, true) + 8.0);
    }
    let mut runs = Vec::new();
    let mut dev_s_per_px_max: f64 = 0.0;
    for seg in segs {
        let Some(aff) = axis.anchor().affine(host, seg) else { return out };
        // host seconds per device second
        let k = aff.per_tick * dn as f64 / dd as f64;
        if !(k.is_finite() && k > 0.0) {
            continue;
        }
        let i0 = gd.tick(seg.a0());
        // a segment that starts far off has no femtoseconds left in `x0`: count from the anchor's place on the device
        let far = aff.x0.abs() > axis.s_per_px() * FAR_PX;
        let near = far.then(|| at_anchor(axis, host, seg, &gd)).flatten();
        let (from, x0) = near.map_or((i0, FloatSecs::of(aff.x0)), |n| (n, FloatSecs::of(0.0)));
        let s_at = |t: Instant| x0 + gd.between(t, from) * k;
        let i_at = |s: FloatSecs, up: bool| gd.offset(from, (s - x0) / k, up);
        let seg_last = match seg.a1() {
            Some(a1) => match gd.units(gd.tick(a1)) {
                Some(u) => Some(gd.from_units(u - 1)),
                None => continue,
            },
            None => None,
        };
        let along0 = axis.along_clamped(FloatSecs::of(aff.x0));
        out.rates.push(MapRate {
            along0,
            along1: seg.a1().map_or(axis.len_px(), |a1| axis.along_clamped(s_at(gd.tick(a1)))),
            ppm: (1.0 / k - 1.0) * 1e6,
            jump: out.jumps.iter().any(|j| j.along == along0),
        });
        let dev_s_per_px = axis.s_per_px() / k;
        for p in axis.pieces().iter().filter(|p| p.along0 < max) {
            let t1 = if p.along1 > max { p.offset_at(max) } else { p.t1 };
            let lo = i_at(p.t0, true).max(i0);
            let hi = seg_last.map_or(i_at(t1, false), |e| i_at(t1, false).min(e));
            if hi < lo {
                continue;
            }
            dev_s_per_px_max = dev_s_per_px_max.max(dev_s_per_px);
            runs.push(Run {
                lo,
                hi,
                base: lo,
                base_along: p.along(s_at(lo)),
                px_per_s: 1.0 / dev_s_per_px,
                fade: 1.0,
            });
        }
    }
    runs.sort_by(|a, b| a.base_along.total_cmp(&b.base_along));
    if !runs.is_empty() {
        comb_on(&runs, &gd, dev_s_per_px_max, max, fit, &mut slots, &mut out);
    }
    out
}

/// The map's segment boundaries on the axis where the device clock jumps, each with how far it reads on there,
/// exactly: with the slope `sn / sd` host ticks per device tick, the device reads on by `(Δa·sn − Δb·sd) / sn`
/// ticks. A continuous boundary, where that is 0, is no jump.
fn jumps(axis: &TimeAxis, host: &Clock, segs: &[MapSegment], gd: &Grid) -> Vec<Jump> {
    let (dn, dd) = gd.rate();
    let mut out = Vec::new();
    for (seg, next) in segs.iter().zip(segs.iter().skip(1)) {
        let Some(next_aff) = axis.anchor().affine(host, next) else {
            continue;
        };
        let Some(along) = axis.along_at(FloatSecs::of(next_aff.x(next.a0()))) else {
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
        if units != 0 {
            out.push(Jump {
                along,
                text: format!("{} jump", duration_of(units, per_s).distance()),
            });
        }
    }
    out
}

/// The comb of a clock without a map on its own axis: `axis` counts `clock` itself.
pub fn own_comb(axis: &TimeAxis, clock: &Clock, fit: &LabelFit) -> ClockComb {
    let mut out = ClockComb {
        scale: fit.scale,
        pan_anchor: axis.pan_anchor(),
        ..ClockComb::default()
    };
    if Grid::of(clock).map(|g| g.rate()) != Some(axis.grid().rate()) {
        return out;
    }
    let len = axis.len_px().min(RULER_LEN_PX_MAX);
    comb_on(&super::runs(axis), axis.grid(), axis.s_per_px(), len, fit, &mut Slots::default(), &mut out);
    out
}
