//! The phosphor's light (TL-329): how much light the beam of a CRT display leaves along a path, how it decays, and how
//! brightly to show it.
//!
//! - The beam spends the time between two samples on the way between them, so a slow stretch gets more light a point
//!   than a fast one, and a crossing gets the light of both strokes ([segments](Beam::segments)).
//! - Light falls to a tenth in the persistence, or stays for ever. Light that fades is lit only as far back as it still
//!   shows, light that stays is lit from the whole path, every stroke of it (TL-374).
//! - An update lights a bounded number of samples, the newest first: a long path takes several, [Beam::todo] says how
//!   much is left. Strokes are handed to the renderer once and not kept, so a beam's memory does not grow with its path.
//! - Every weight is relative to an epoch, a multiple of [EPOCH_DECAYS] decay times. A new epoch scales the light there
//!   is ([Beam::faded]), and one factor fades all of it between two.
//! - The exposure puts the path's median light at one place of the tone curve, so a path reads the same at any zoom,
//!   sample rate and length.
//!
//! Once nothing is left to do, all of it follows from the path, the view, the persistence and the time shown, never from
//! the frames drawn.

use std::ops::Range;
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
/// The samples lit in one go, boxes of the path's hierarchy whole.
const CHUNK_SAMPLES: usize = 4096;
/// What a stretch costs beside its samples looked at, in samples: one outside the view looks at next to none.
const CHUNK_COST: usize = 64;
/// Light under this counts as none: its logarithm stays a number.
const LIGHT_MIN: f32 = 1e-30;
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

/// What [Beam::update] lights.
#[derive(Debug, Clone, Copy)]
pub struct BeamInput<'a> {
    /// The path; since the last update it only grew.
    pub path: &'a XyPath,
    /// The first of its samples to light, 0 for all.
    pub from: usize,
    /// One past the last to light, at most the path's length.
    pub to: usize,
    /// Where it is drawn: strokes are joined while they stay within its step, however many points that makes.
    pub view: &'a TraceView,
    /// How fast light fades.
    pub decay: Decay,
    /// The time shown, as the playhead's; none is the path's last sample. Light that fades shows as at this time, the
    /// path after it dark; light that stays for ever shows the whole path.
    pub now: Option<Tick>,
    /// The renderer still has the light of this beam; false begins it again.
    pub kept: bool,
    /// About the most samples this update looks at; what is left is lit by the next ones.
    pub samples_max: usize,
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

/// The light a path leaves on the screen: segments to add as it grows and as time goes on, begun again when what is
/// shown changes. Kept from frame to frame.
#[derive(Debug)]
pub struct Beam {
    id: u64,
    version: u64,
    /// The segments of the last update.
    segments: Vec<BeamSegment>,
    /// The segments since the version began, those of the last update included.
    added: u64,
    meter: Meter,
    decay: Decay,
    epoch: Option<Epoch>,
    /// The epochs passed since the version began, in decay times.
    faded: f64,
    /// The view the light is for; none before the first update.
    view: Option<TraceView>,
    from: usize,
    /// The samples lit: every stroke between them.
    lit: Range<usize>,
    /// The samples that show and are not lit yet, and all that show.
    todo: usize,
    shown: usize,
    /// The path's last sample was a piece of its own when it was lit: it gets its light once another follows.
    alone: Option<usize>,
    /// The trace of a stretch, kept for its room.
    trace: Trace,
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
            added: 0,
            meter: Meter::default(),
            decay: Decay::NEVER,
            epoch: None,
            faded: 0.0,
            view: None,
            from: 0,
            lit: 0..0,
            todo: 0,
            shown: 0,
            alone: None,
            trace: Trace::default(),
            fade: 1.0,
        }
    }
}

impl Beam {
    /// Names this beam among all of the process: a renderer keeps its light by it.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Counts the times its light was begun again. While it stays, segments are only added and faded.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The segments the last update added: a renderer adds them to the light it has, in any order.
    pub fn segments(&self) -> &[BeamSegment] {
        &self.segments
    }

    /// The segments added since the version began, [Self::segments] included: a renderer that has fewer missed some.
    pub fn added(&self) -> u64 {
        self.added
    }

    /// How far light has faded since the version began, in decay times, by the epochs passed. A renderer that saw less
    /// multiplies the light it has by e to the minus difference before it adds [Self::segments].
    pub fn faded(&self) -> f64 {
        self.faded
    }

    /// The samples whose light shows and is not added yet, 0 once the light is complete.
    pub fn todo(&self) -> usize {
        self.todo
    }

    /// The part of the light added, 0 to 1.
    pub fn done(&self) -> f32 {
        if self.shown == 0 {
            return 1.0;
        }
        1.0 - self.todo as f32 / self.shown as f32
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

    /// Brings the light up to `input`: adds segments not yet lit, or begins again.
    ///
    /// The path's samples up to the time shown come first, then those before them, back to where the light is dark.
    pub fn update(&mut self, input: &BeamInput<'_>) {
        self.segments.clear();
        let ticks = input.path.ticks();
        let now = input.now.map(|t| t.0).or_else(|| ticks.last().copied()).unwrap_or(i64::MIN);
        let epoch = Epoch::at(input.decay, now);
        let shows = Self::shows(input, (epoch, now));
        self.begin_or_go_on(input, epoch, &shows);
        let before = self.added;
        self.light_alone(input);
        let mut left = input.samples_max;
        while self.lit.end < shows.end && left > 0 {
            let end = (self.lit.end + CHUNK_SAMPLES).min(shows.end);
            // the stroke that leaves the last sample lit, if any is
            let start = if self.lit.is_empty() { self.lit.end } else { self.lit.end - 1 };
            left = left.saturating_sub(self.stretch(input, start..end));
            self.lit.end = end;
        }
        while self.lit.start > shows.start && left > 0 {
            let start = (self.lit.start - 1) / CHUNK_SAMPLES * CHUNK_SAMPLES;
            let start = start.max(shows.start);
            left = left.saturating_sub(self.stretch(input, start..self.lit.start + 1));
            self.lit.start = start;
        }
        self.shown = shows.len();
        self.todo = (shows.end - self.lit.end.min(shows.end)) + self.lit.start.saturating_sub(shows.start);
        if self.added != before {
            self.meter.expose();
        }
        self.fade = match epoch {
            // the exposure is measured at the light's last touch of the view: from there on it fades
            Some(e) => (f64::from(self.meter.touched) - e.decays(now as f64)).exp() as f32,
            None => 1.0,
        };
    }

    /// The samples whose light shows at `now`: those up to it, back to the last one before light is dark.
    fn shows(input: &BeamInput<'_>, (epoch, now): (Option<Epoch>, i64)) -> Range<usize> {
        let ticks = input.path.ticks();
        let to = input.to.min(ticks.len());
        let from = input.from.min(to);
        let Some(e) = epoch else { return from..to };
        let end = ticks.partition_point(|t| *t <= now).clamp(from, to);
        let dark = now as f64 - DARK_DECAYS * e.decay_ticks;
        let start = ticks.partition_point(|t| (*t as f64) <= dark).saturating_sub(1);
        start.clamp(from, end)..end
    }

    /// Begins the light again where `input` shows other light than there is, else fades it into `epoch`.
    fn begin_or_go_on(&mut self, input: &BeamInput<'_>, epoch: Option<Epoch>, shows: &Range<usize>) {
        let same = input.kept && self.view.as_ref() == Some(input.view) && self.decay == input.decay && self.from == input.from;
        // light only adds up: none of it can be taken away for a time before
        let back = shows.end < self.lit.end;
        // light that fades shows its newest part first, so what a frame cannot reach is not waited for
        let far = epoch.is_some()
            && !shows.is_empty()
            && (self.lit.end <= shows.start || shows.end - self.lit.end.min(shows.end) > input.samples_max);
        if !same || back || far {
            self.version += 1;
            self.meter.clear(input.view.size_px);
            self.meter.expose();
            (self.view, self.decay, self.from) = (Some(*input.view), input.decay, input.from);
            (self.epoch, self.faded, self.added, self.alone) = (epoch, 0.0, 0, None);
            self.lit = shows.end.saturating_sub(1).max(shows.start)..shows.end;
            return;
        }
        if let (Some(was), Some(is)) = (self.epoch, epoch)
            && was.start != is.start
        {
            let decays = is.decays(is.start as f64) - is.decays(was.start as f64);
            self.faded += decays;
            self.meter.fade(decays as f32);
            self.meter.expose();
        }
        self.epoch = epoch;
    }

    /// Adds the strokes between samples `range`; what it cost, in samples.
    fn stretch(&mut self, input: &BeamInput<'_>, range: Range<usize>) -> usize {
        let mut trace = std::mem::take(&mut self.trace);
        let cost = input.path.trace_strokes((input.view, LIGHT_MARGIN_PX), range, &mut trace);
        self.take(input, &trace);
        self.trace = trace;
        cost + CHUNK_COST
    }

    /// Adds the segments of `trace`, a stretch of the path.
    fn take(&mut self, input: &BeamInput<'_>, trace: &Trace) {
        let ticks = input.path.ticks();
        let size_px = input.view.size_px;
        let mut starts = trace.starts().iter().copied().peekable();
        let mut last: Option<([f32; 2], usize, i64)> = None;
        for (i, (&to, &s1)) in trace.points().iter().zip(trace.samples()).enumerate() {
            let Some(&t1) = ticks.get(s1) else { return };
            let begins = starts.next_if_eq(&i).is_some();
            let before = last.replace((to, s1, t1));
            // the first sample is the last of the stretch before: that one lit it
            if begins && (i > 0 || s1 == 0) && input.path.is_alone(s1) {
                self.rest(input, s1);
            }
            let Some((from, s0, t0)) = before.filter(|_| !begins) else {
                continue;
            };
            // samples left out between the two lie at the first: a rest there, then a hop, is not an even stroke
            let hop = (s1 > s0 + 1).then(|| (input.path.point(s1 - 1), ticks.get(s1 - 1)));
            if let Some((Some(world), Some(&t))) = hop {
                let [x, y] = input.view.transform.to_screen(world);
                let mid = [x as f32, y as f32];
                let part = |of: f64, whole: f64| if whole > 0.0 { of / whole } else { 0.0 };
                let way = part(distance(mid, to), distance(from, to));
                let time = part(t1 as f64 - t as f64, t1 as f64 - t0 as f64);
                if way > UNEVEN_MAX * time {
                    self.light((from, mid), (t0, t), size_px);
                    self.light((mid, to), (t, t1), size_px);
                    continue;
                }
            }
            self.light((from, to), (t0, t1), size_px);
        }
    }

    /// Lights sample `i`, which no stroke comes to or leaves, as long as the path's samples are apart in the mean. The
    /// path's last sample waits: a stroke may still leave it.
    fn rest(&mut self, input: &BeamInput<'_>, i: usize) {
        if i + 1 == input.path.len() {
            self.alone = Some(i);
            return;
        }
        let ticks = input.path.ticks();
        let (Some(first), Some(last), Some(&t)) = (ticks.first(), ticks.last(), ticks.get(i)) else {
            return;
        };
        let Some(p) = input.path.point(i) else { return };
        let apart = last.saturating_sub(*first) / i64::try_from(ticks.len() - 1).unwrap_or(i64::MAX).max(1);
        let at = input.view.transform.to_screen(p).map(|v| v as f32);
        self.light((at, at), (t, t.saturating_add(apart.max(1))), input.view.size_px);
    }

    /// Lights the sample that waited for another to follow it, unless a stroke now leaves it.
    fn light_alone(&mut self, input: &BeamInput<'_>) {
        let Some(i) = self.alone.filter(|i| i + 1 < input.path.len()) else {
            return;
        };
        self.alone = None;
        if input.path.is_alone(i) {
            self.rest(input, i);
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
        self.added += 1;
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

    /// Fades what was measured by `decays` decay times, into the epoch they lead to.
    fn fade(&mut self, decays: f32) {
        let left = (-decays).exp();
        for &i in &self.lit {
            if let (Some(cell), Some(time)) = (self.cells.get_mut(i), self.times.get_mut(i)) {
                *cell *= left;
                *time -= decays;
            }
        }
        if !self.lit.is_empty() {
            self.touched -= decays;
        }
    }

    /// Sets the exposure from the cells lit within a decay time of the last.
    fn expose(&mut self) {
        let recent = self.touched - 1.0;
        self.sorted.clear();
        let cells = self.lit.iter().filter(|i| self.times.get(**i).is_some_and(|t| *t >= recent));
        self.sorted.extend(cells.filter_map(|i| self.cells.get(*i)));
        let mid = self.sorted.len() / 2;
        (self.unit, self.gain) = (1.0, 0.0);
        if mid >= self.sorted.len() {
            return;
        }
        let median = *self.sorted.select_nth_unstable_by(mid, f32::total_cmp).1;
        if median < LIGHT_MIN {
            return;
        }
        // a line of `median / CELL_PX` light a point is this bright in its middle
        let peak = median / CELL_PX as f32 / (SPOT_SIGMA_PX * core::f32::consts::TAU.sqrt());
        self.unit = ((peak.log2() / UNIT_STEP_LOG2).round() * UNIT_STEP_LOG2).exp2();
        self.gain = self.unit / peak;
    }
}

#[cfg(test)]
mod tests;
