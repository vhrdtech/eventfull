//! The phosphor's light (TL-329): how much light the beam of a CRT display leaves along a traced path, how it decays,
//! and how brightly to show it.
//!
//! - The beam spends the time between two samples on the way between them, so a slow stretch gets more light a point
//!   than a fast one, and a crossing gets the light of both strokes ([segments](Beam::segments)).
//! - Light falls to a tenth in the persistence, or stays for ever. Every weight is relative to an epoch, a multiple of
//!   [EPOCH_DECAYS] decay times: until the next epoch light is only ever added, and one factor fades all of it.
//! - The exposure puts the path's median light at one place of the tone curve, so a path reads the same at any zoom,
//!   sample rate and length.
//!
//! All of it follows from the path, the view, the persistence and the time shown alone, never from the frames drawn.

use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_time::Tick;
use exact_units::Nanos;

use super::path::{Trace, TraceView, XyPath};

/// The spread of the beam's core, the standard deviation of its gaussian spot, in points.
pub const SPOT_SIGMA_PX: f32 = 0.7;
/// How far beyond the view's edge a segment still lights it, in points: the reach of the halo.
pub const LIGHT_MARGIN_PX: f64 = 16.0;
/// Decay times an epoch lasts.
pub const EPOCH_DECAYS: f64 = 4.0;
/// Decay times before an epoch's start after which light counts as gone: a ten-thousandth of it is left.
const DARK_DECAYS: f64 = 9.0;
/// The shortest decay time, in ticks: a light that fades within a tick keeps its weights finite.
const DECAY_TICKS_MIN: f64 = 0.25;
/// The side of a cell of the light meter, in points.
const CELL_PX: f64 = 6.0;
/// The most cells of the light meter one segment is measured in.
const CELLS_PER_SEGMENT_MAX: usize = 16;
/// The most cells of the light meter each way: 24 000 points.
const CELLS_ACROSS_MAX: usize = 4000;
/// How much brighter than an even spread the last hop to a drawn point may be before it gets a segment of its own.
const UNEVEN_MAX: f64 = 2.0;
/// Powers of two the light's unit moves by.
const UNIT_STEP_LOG2: f32 = 8.0;

/// A stretch of the beam's way and the light it leaves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamSegment {
    /// Its start, in points from the view's centre, x to the right and y down.
    pub from: [f32; 2],
    /// Its end.
    pub to: [f32; 2],
    /// The light left on the whole segment were all of it as bright as at its start, and as at its end: the time spent
    /// on it times the decay there. Even between the two.
    pub light: [f32; 2],
}

impl BeamSegment {
    /// Its length in points.
    pub fn length_px(&self) -> f32 {
        (self.to[0] - self.from[0]).hypot(self.to[1] - self.from[1])
    }

    /// The light on the whole segment.
    pub fn total(&self) -> f32 {
        f32::midpoint(self.light[0], self.light[1])
    }
}

/// How a trace differs from the one [Beam::update] saw before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceChange {
    /// Not at all.
    Kept,
    /// Points were added at its end.
    Grown,
    /// It is another trace, or drawn in another view.
    Whole,
}

/// What [Beam::update] lights.
#[derive(Debug, Clone, Copy)]
pub struct BeamInput<'a> {
    /// The path.
    pub path: &'a XyPath,
    /// Its trace in [Self::view].
    pub trace: &'a Trace,
    /// How the trace differs from the last one.
    pub change: TraceChange,
    /// Where it is drawn.
    pub view: &'a TraceView,
    /// How fast light fades.
    pub decay: Decay,
    /// The time shown, as the playhead's; none is the path's last sample. Light that fades shows as at this time, the
    /// path after it dark; light that stays for ever shows the whole path.
    pub now: Option<Tick>,
}

/// How fast light fades, in ticks of the path's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decay {
    /// The time in which light falls to 1/e; none keeps it for ever.
    ticks: Option<f64>,
}

impl Decay {
    /// Light that stays.
    pub const NEVER: Self = Self { ticks: None };

    /// Light that falls to a tenth in `persistence`, on a clock of `ticks_per_s` ticks a second; none stays for ever.
    pub fn new(persistence: Option<Nanos<u64>>, ticks_per_s: f64) -> Self {
        let ticks = persistence.map(|p| p.get() as f64 * 1e-9 * ticks_per_s / core::f64::consts::LN_10);
        Self {
            ticks: ticks.map(|t| if t.is_finite() { t.max(DECAY_TICKS_MIN) } else { DECAY_TICKS_MIN }),
        }
    }

    /// The part of the light left after `ticks` ticks; more than 1 for light not yet left.
    pub fn left_after(self, ticks: f64) -> f64 {
        self.ticks.map_or(1.0, |d| (-ticks / d).exp())
    }
}

/// The part of time a [Beam]'s weights are relative to.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Epoch {
    /// The decay time in ticks.
    decay_ticks: f64,
    start: i64,
}

impl Epoch {
    fn at(decay: Decay, now: i64) -> Option<Self> {
        let decay_ticks = decay.ticks?;
        #[expect(clippy::cast_possible_truncation, reason = "a float cast saturates: an epoch of all time")]
        let len = ((decay_ticks * EPOCH_DECAYS) as i64).max(1);
        let start = now.div_euclid(len).saturating_mul(len);
        Some(Self { decay_ticks, start })
    }

    /// Decay times from its start to `tick`.
    fn decays(&self, tick: f64) -> f64 {
        (tick - self.start as f64) / self.decay_ticks
    }
}

/// The light a path leaves on the screen: segments added as it grows and as time goes on, begun again when what they
/// are relative to changes. Kept from frame to frame.
#[derive(Debug)]
pub struct Beam {
    id: u64,
    version: u64,
    segments: Vec<BeamSegment>,
    meter: Meter,
    decay: Decay,
    epoch: Option<Epoch>,
    /// The trace's points whose segments are taken: the next segment starts at the last of them.
    taken: usize,
    /// The polylines begun up to there.
    starts: usize,
    /// The end of the last segment taken.
    lit_until: i64,
    /// What fades all light since the epoch's start.
    fade: f32,
}

impl Default for Beam {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            version: 0,
            segments: Vec::new(),
            meter: Meter::default(),
            decay: Decay::NEVER,
            epoch: None,
            taken: 0,
            starts: 0,
            lit_until: i64::MIN,
            fade: 1.0,
        }
    }
}

impl Beam {
    /// Names this beam among all of the process: a renderer keeps its light by it.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Counts the times its segments were begun again. While it stays, segments are only added.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The segments of light since the last beginning, in the order of time.
    pub fn segments(&self) -> &[BeamSegment] {
        &self.segments
    }

    /// The unit to keep light in, a power of two near the median: light over it stays within a half float's range.
    pub fn light_unit(&self) -> f32 {
        self.meter.unit
    }

    /// What to multiply light in [Self::light_unit]s by, as light per square point: the median of the path's light, not
    /// yet faded, comes to 1 at the middle of the beam.
    pub fn gain(&self) -> f32 {
        self.meter.gain * self.fade
    }

    /// Brings the light up to `input`: adds the segments not yet lit, or begins again.
    pub fn update(&mut self, input: &BeamInput<'_>) {
        let now = input.now.map(|t| t.0).or_else(|| input.path.ticks().last().copied()).unwrap_or(i64::MIN);
        let epoch = Epoch::at(input.decay, now);
        let back = epoch.is_some() && now < self.lit_until;
        if input.change == TraceChange::Whole || input.decay != self.decay || epoch != self.epoch || back {
            self.version += 1;
            self.segments.clear();
            self.meter.clear(input.view.size_px);
            (self.decay, self.epoch) = (input.decay, epoch);
            (self.taken, self.starts, self.lit_until) = (0, 0, i64::MIN);
        }
        let before = self.taken;
        self.take(input, now);
        if self.taken != before || self.taken == 0 {
            self.meter.expose();
        }
        self.fade = match epoch {
            // the exposure is measured at the light's last touch of the view: from there on it fades
            Some(e) => (f64::from(self.meter.touched) - e.decays(now as f64)).exp() as f32,
            None => 1.0,
        };
    }

    /// Adds the segments from the last point taken to `now`.
    fn take(&mut self, input: &BeamInput<'_>, now: i64) {
        let (points, samples) = (input.trace.points(), input.trace.samples());
        let ticks = input.path.ticks();
        while let (Some(&to), Some(&s1)) = (points.get(self.taken), samples.get(self.taken)) {
            let Some(&t1) = ticks.get(s1) else { return };
            if self.epoch.is_some() && t1 > now {
                return;
            }
            let i = self.taken;
            self.taken += 1;
            self.lit_until = t1;
            if input.trace.starts().get(self.starts) == Some(&i) {
                self.starts += 1;
                continue;
            }
            let Some(p) = i.checked_sub(1) else { continue };
            let (Some(&from), Some(&s0)) = (points.get(p), samples.get(p)) else {
                return;
            };
            let Some(&t0) = ticks.get(s0) else { return };
            // samples left out between the two lie at the first: a rest there, then a hop, is not an even stroke
            let hop = (s1 > s0 + 1).then(|| (input.path.point(s1 - 1), ticks.get(s1 - 1)));
            if let Some((Some(world), Some(&t))) = hop {
                let [x, y] = input.view.transform.to_screen(world);
                let mid = [x as f32, y as f32];
                let part = |of: f64, whole: f64| if whole > 0.0 { of / whole } else { 0.0 };
                let way = part(distance(mid, to), distance(from, to));
                let time = part(t1 as f64 - t as f64, t1 as f64 - t0 as f64);
                if way > UNEVEN_MAX * time {
                    self.light((from, mid), (t0, t), input.view.size_px);
                    self.light((mid, to), (t, t1), input.view.size_px);
                    continue;
                }
            }
            self.light((from, to), (t0, t1), input.view.size_px);
        }
    }

    /// Adds the light of a stroke from tick `t0` to `t1`, in pieces short enough for its decay to be even along each.
    fn light(&mut self, (from, to): ([f32; 2], [f32; 2]), (t0, t1): (i64, i64), size_px: [f64; 2]) {
        let (a, b) = (t0 as f64, t1 as f64);
        let Some(e) = self.epoch else {
            let dwell = (b - a) as f32;
            self.push(BeamSegment { from, to, light: [dwell, dwell] }, 0.0, size_px);
            return;
        };
        let dark = e.start as f64 - DARK_DECAYS * e.decay_ticks;
        if b <= dark || b <= a {
            return;
        }
        let begin = a.max(dark);
        let n = ((b - begin) / e.decay_ticks).ceil().clamp(1.0, DARK_DECAYS + EPOCH_DECAYS + 1.0);
        let at = |t: f64| {
            let k = ((t - a) / (b - a)) as f32;
            [from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k]
        };
        let mut start = begin;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count from 1")]
        for k in 1..=n as u32 {
            let end = begin + (b - begin) * f64::from(k) / n;
            let (d0, d1) = (e.decays(start), e.decays(end));
            let (w0, w1) = (d0.exp(), d1.exp());
            // the light left is the decay's integral; its two ends keep their ratio
            let total = e.decay_ticks * w0 * (d1 - d0).exp_m1();
            let scale = total / f64::midpoint(w0, w1);
            let light = [(w0 * scale) as f32, (w1 * scale) as f32];
            self.push(BeamSegment { from: at(start), to: at(end), light }, d1 as f32, size_px);
            start = end;
        }
    }

    /// Adds the part of `s` that lights the view, its light left `touched` decay times into the epoch.
    fn push(&mut self, s: BeamSegment, touched: f32, size_px: [f64; 2]) {
        let half = [size_px[0] / 2.0 + LIGHT_MARGIN_PX, size_px[1] / 2.0 + LIGHT_MARGIN_PX];
        let Some(s) = clipped(&s, half).filter(|s| s.total() > 0.0) else {
            return;
        };
        self.segments.push(s);
        self.meter.add(&s, touched);
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f64 {
    f64::from(b[0] - a[0]).hypot(f64::from(b[1] - a[1]))
}

/// The part of `s` within `half` of the centre each way, with its part of the light (Liang and Barsky's clipping).
fn clipped(s: &BeamSegment, half: [f64; 2]) -> Option<BeamSegment> {
    let (mut k0, mut k1) = (0.0_f64, 1.0_f64);
    for ((&a, &b), h) in s.from.iter().zip(&s.to).zip(half) {
        let (a, d) = (f64::from(a), f64::from(b) - f64::from(a));
        if d == 0.0 {
            if a.abs() > h {
                return None;
            }
            continue;
        }
        let (near, far) = ((-h * d.signum() - a) / d, (h * d.signum() - a) / d);
        (k0, k1) = (k0.max(near), k1.min(far));
    }
    if k0 > k1 {
        return None;
    }
    if k0 == 0.0 && k1 == 1.0 {
        return Some(*s);
    }
    let mix = |v: [f32; 2], k: f64| f64::from(v[0]) + (f64::from(v[1]) - f64::from(v[0])) * k;
    let at = |k: f64| [mix([s.from[0], s.to[0]], k) as f32, mix([s.from[1], s.to[1]], k) as f32];
    let light = |k: f64| (mix(s.light, k) * (k1 - k0)) as f32;
    Some(BeamSegment { from: at(k0), to: at(k1), light: [light(k0), light(k1)] })
}

/// The light meter: the light along the path in cells of the view, and the exposure that shows its median.
#[derive(Debug)]
struct Meter {
    size: [usize; 2],
    /// Light in each cell.
    cells: Vec<f32>,
    /// When each cell was last lit, decay times into the epoch.
    times: Vec<f32>,
    /// The cells lit, by index.
    lit: Vec<usize>,
    /// Room for the median.
    sorted: Vec<f32>,
    /// The latest of [Self::times]; 0 while nothing is lit.
    touched: f32,
    unit: f32,
    gain: f32,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            size: [0; 2],
            cells: Vec::new(),
            times: Vec::new(),
            lit: Vec::new(),
            sorted: Vec::new(),
            touched: 0.0,
            unit: 1.0,
            gain: 0.0,
        }
    }
}

impl Meter {
    fn clear(&mut self, size_px: [f64; 2]) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a view's size in cells, held to a limit"
        )]
        let cells = |px: f64| ((px / CELL_PX).ceil() as usize).clamp(1, CELLS_ACROSS_MAX);
        self.size = size_px.map(cells);
        let n = self.size[0] * self.size[1];
        self.cells.clear();
        self.cells.resize(n, 0.0);
        self.times.clear();
        self.times.resize(n, f32::NEG_INFINITY);
        self.lit.clear();
        self.touched = 0.0;
    }

    fn add(&mut self, s: &BeamSegment, touched: f32) {
        let len = f64::from(s.length_px());
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a length held to a limit")]
        let n = ((len / CELL_PX).ceil() as usize).clamp(1, CELLS_PER_SEGMENT_MAX);
        // the light a cell's width of the segment has; all of it in one cell when it is shorter
        let part = (CELL_PX / len).min(1.0) as f32;
        for k in 0..n {
            let m = (k as f32 + 0.5) / n as f32;
            let at = |axis: usize| -> Option<usize> {
                let (a, b) = (*s.from.get(axis)?, *s.to.get(axis)?);
                let size = *self.size.get(axis)?;
                let c = (f64::from(a + (b - a) * m) / CELL_PX + size as f64 / 2.0).floor();
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "within the meter by the check")]
                (c >= 0.0 && c < size as f64).then_some(c as usize)
            };
            let (Some(x), Some(y)) = (at(0), at(1)) else { continue };
            let i = y * self.size[0] + x;
            let (Some(cell), Some(time)) = (self.cells.get_mut(i), self.times.get_mut(i)) else {
                continue;
            };
            self.touched = if self.lit.is_empty() { touched } else { self.touched.max(touched) };
            if *time == f32::NEG_INFINITY {
                self.lit.push(i);
            }
            *cell += (s.light[0] + (s.light[1] - s.light[0]) * m) * part;
            *time = time.max(touched);
        }
    }

    /// Sets the exposure from the cells lit within a decay time of the last.
    fn expose(&mut self) {
        let recent = self.touched - 1.0;
        self.sorted.clear();
        let cells = self.lit.iter().filter(|i| self.times.get(**i).is_some_and(|t| *t >= recent));
        self.sorted.extend(cells.filter_map(|i| self.cells.get(*i)));
        let mid = self.sorted.len() / 2;
        if mid >= self.sorted.len() {
            (self.unit, self.gain) = (1.0, 0.0);
            return;
        }
        let median = *self.sorted.select_nth_unstable_by(mid, f32::total_cmp).1;
        // a line of `median / CELL_PX` light a point is this bright in its middle
        let peak = median / CELL_PX as f32 / (SPOT_SIGMA_PX * core::f32::consts::TAU.sqrt());
        self.unit = ((peak.log2() / UNIT_STEP_LOG2).round() * UNIT_STEP_LOG2).exp2();
        self.gain = self.unit / peak;
    }
}

#[cfg(test)]
mod tests;
