//! Rung 12: a device clock that drifts against the host, through a real [ClockMap] of many segments whose rate
//! wanders around 1, and the strip that shows the map between the host ruler and the device comb.

use egui::{Painter, Rect, Shape, Stroke, pos2};
use eventfull_time::{
    Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapError, MapSegment, Rate, Ratio64, Rounding, Tick, TickSpan, Ticks,
};
use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;
use eventfull_view::ruler::{APPROX, ClockComb, fmt_dur_exact};
use exact_units::Magnitude;

use super::BASE;

/// The device's reading at host [BASE]: 5000 s since boot.
pub const DEV0: i64 = 5_000_000_000_000;
/// Device ticks per map segment: 250 ms.
const SEG: Ticks = Ticks(250_000_000);
/// The map covers device time from this many ns before [DEV0] ...
const FROM: Ticks = Ticks(20_000_000_000);
/// ... to this many after.
const TO: Ticks = Ticks(100_000_000_000);
/// Where the device clock jumps, in device ns past [DEV0], and by how much.
const JUMP_AT: Ticks = Ticks(30_000_000_000);
const JUMP: Ticks = Ticks(1_800_000);
/// The stretch that runs fast, then slow, at twice the sine's amplitude: device ns past [DEV0].
const FAST: (Ticks, Ticks) = (Ticks(40_000_000_000), Ticks(45_000_000_000));
const SLOW: (Ticks, Ticks) = (Ticks(45_000_000_000), Ticks(50_000_000_000));
/// Exaggerated rates stay within this share of 1, so the map keeps increasing; the status says when one is held.
pub const DEVIATION_MAX: f64 = 0.5;
/// The rate line's width on the map strip.
const RATE_LINE_PX: f32 = 1.5;
/// Slopes are host ticks per device tick over this denominator: rates to the ppm, so continuous boundaries stay
/// exact.
const SLOPE_DEN: u64 = 1_000_000;

/// How much the drift is magnified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exaggeration {
    /// As a real oscillator drifts.
    X1,
    /// A hundred times.
    X100,
    /// Ten thousand times: the comb squeezes and stretches visibly.
    X10000,
}

impl Exaggeration {
    /// Every value, in switch order.
    pub const ALL: [Self; 3] = [Self::X1, Self::X100, Self::X10000];

    /// The factor.
    pub fn factor(self) -> f64 {
        match self {
            Self::X1 => 1.0,
            Self::X100 => 100.0,
            Self::X10000 => 10_000.0,
        }
    }

    /// Its label on the switch.
    pub fn label(self) -> &'static str {
        match self {
            Self::X1 => "1x",
            Self::X100 => "100x",
            Self::X10000 => "10 000x",
        }
    }
}

/// The drift's knobs.
#[derive(Debug, Clone, Copy)]
pub struct DriftKnobs {
    /// The sine's amplitude in ppm.
    pub amplitude_ppm: f64,
    /// The sine's period.
    pub period: FloatSecs,
    /// How much it is magnified.
    pub exaggeration: Exaggeration,
    /// The device clock jumps by 1.8 ms at 30 s.
    pub jump: bool,
}

impl Default for DriftKnobs {
    fn default() -> Self {
        Self {
            amplitude_ppm: 200.0,
            period: FloatSecs::of(20.0),
            exaggeration: Exaggeration::X10000,
            jump: true,
        }
    }
}

impl PartialEq for DriftKnobs {
    fn eq(&self, other: &Self) -> bool {
        self.amplitude_ppm == other.amplitude_ppm
            && self.period.get() == other.period.get()
            && self.exaggeration == other.exaggeration
            && self.jump == other.jump
    }
}

/// The drifting device clock, its map to the host and the map's inverse.
pub struct Drift {
    /// dev1, a 1 GHz clock since boot.
    pub device: Clock,
    /// From dev1 to the host.
    pub map: ClockMap,
    inverse: ClockMap,
    /// The largest rate deviation in the map, in ppm: the strip's full scale.
    pub ppm_max: f64,
    /// An exaggerated rate was held to [DEVIATION_MAX].
    pub capped: bool,
}

/// How much faster than the host the device runs `t` past [DEV0], magnified, and whether it was held.
fn deviation(k: &DriftKnobs, t: Ticks) -> (f64, bool) {
    let t_s = t.0 as f64 * 1e-9;
    let a = k.amplitude_ppm * 1e-6;
    let mut d = a * (std::f64::consts::TAU * t_s / k.period.get().max(1e-3)).sin();
    if (FAST.0.0..FAST.1.0).contains(&t.0) {
        d += 2.0 * a;
    } else if (SLOW.0.0..SLOW.1.0).contains(&t.0) {
        d -= 2.0 * a;
    }
    let d = d * k.exaggeration.factor();
    (d.clamp(-DEVIATION_MAX, DEVIATION_MAX), d.abs() > DEVIATION_MAX)
}

impl Drift {
    /// The map of `k`: segments of 250 ms of device time, each at the rate of its middle, continuous except the jump.
    pub fn new(host: ClockKey, k: &DriftKnobs) -> Result<Self, MapError> {
        let device = Clock::with_tick_resolution(ClockKey(6), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev1".to_owned())
            .expect("a 1 GHz boot clock is valid");
        let (mut a, mut b) = (DEV0 - FROM.0, BASE - FROM.0);
        let (mut segs, mut ppm_max, mut capped) = (Vec::new(), 0.0f64, false);
        while a < DEV0 + TO.0 {
            let t = a - DEV0;
            if k.jump && t <= JUMP_AT.0 && JUMP_AT.0 < t + SEG.0 {
                a += JUMP.0;
            }
            let (d, held) = deviation(k, Ticks(t + SEG.0 / 2));
            capped |= held;
            // host ticks per device tick, to the ppm
            let n = (SLOPE_DEN as f64 / (1.0 + d)).round() as u64;
            ppm_max = ppm_max.max(((SLOPE_DEN as f64 / n as f64 - 1.0) * 1e6).abs());
            let slope = Ratio64::new(n, SLOPE_DEN).expect("a positive slope");
            segs.extend(MapSegment::new(Tick(a), Some(Tick(a + SEG.0)), Tick(b), slope, 0));
            a += SEG.0;
            b += SEG.0 / SLOPE_DEN.cast_signed() * n.cast_signed();
        }
        let map = ClockMap::new(device.key(), host, segs)?;
        let inverse = map.inverse()?;
        Ok(Self { device, map, inverse, ppm_max, capped })
    }

    /// The device's reading at host tick `t`, and whether it is exact.
    fn device_at(&self, t: Tick) -> Option<(i64, bool)> {
        let s = self.inverse.segment_at(t)?;
        match s.map_exact(t) {
            Some(d) => Some((d.0, true)),
            None => s.map(t, Rounding::NearestEven).map(|d| (d.0, false)),
        }
    }

    /// How far the device has drifted from the host between host [BASE] and host tick `t`, in ns, and whether
    /// exactly.
    fn offset_ns(&self, t: Tick) -> Option<(i128, bool)> {
        if t == Tick(BASE) {
            return Some((0, true));
        }
        let (d0, e0) = self.device_at(Tick(BASE))?;
        let (d, e) = self.device_at(t)?;
        Some((i128::from(d) - i128::from(d0) - (i128::from(t.0) - i128::from(BASE)), e0 && e))
    }

    /// [Drift::offset_ns] as text: "+1.234 567 ms".
    pub fn offset_at(&self, t: Tick) -> Option<String> {
        self.offset_ns(t).map(|(units, exact)| signed(units, exact))
    }

    /// `span` read on both clocks: "host 2.750 s · device 2.750 550 s".
    pub fn both(&self, span: TickSpan) -> Option<String> {
        let (a, ea) = self.device_at(span.start())?;
        let (b, eb) = self.device_at(span.end())?;
        let host = fmt_dur_exact(i128::from(span.end().0) - i128::from(span.start().0), 1_000_000_000);
        let lead = if ea && eb { "" } else { "~" };
        Some(format!(
            "host {host} · device {lead}{}",
            fmt_dur_exact(i128::from(b) - i128::from(a), 1_000_000_000)
        ))
    }
}

/// `units` ns with its sign, "~" ahead when the device's reading was rounded.
fn signed(units: i128, exact: bool) -> String {
    let lead = if exact { String::new() } else { APPROX.to_string() };
    match units {
        0 => format!("{lead}0 s"),
        u if u < 0 => format!("{lead}{}", fmt_dur_exact(u, 1_000_000_000)),
        u => format!("{lead}+{}", fmt_dur_exact(u, 1_000_000_000)),
    }
}

/// Paints the map strip over `body`: the rate deviation of each segment as a line about zero, a tick at each
/// boundary wide enough apart to read, and the jump as a break.
pub fn paint_strip(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, comb: &ClockComb, ppm_max: f64) {
    let c = &theme.colors;
    painter.rect_filled(body, 0.0, c.surface);
    let (len, thick) = match o {
        Orientation::Horizontal => (body.width(), body.height()),
        Orientation::Vertical => (body.height(), body.width()),
    };
    let pt = |along: f64, across: f32| match o {
        Orientation::Horizontal => pos2(body.left() + along as f32, body.top() + across),
        Orientation::Vertical => pos2(body.left() + across, body.top() + along as f32),
    };
    let mid = (thick / 2.0).round() + 0.5;
    let half = thick / 2.0 - 3.0;
    let hair = theme.sizes.hairline_px;
    painter.line_segment([pt(0.0, mid), pt(f64::from(len), mid)], Stroke::new(hair, c.ink4));
    // deviation up (horizontal) or right (vertical), as a device running fast reads on
    let at = |ppm: f64| {
        let k = if ppm_max > 0.0 { (ppm / ppm_max) as f32 } else { 0.0 };
        match o {
            Orientation::Horizontal => mid - k * half,
            Orientation::Vertical => mid + k * half,
        }
    };
    let ink = Stroke::new(RATE_LINE_PX, c.accent);
    let mut line: Vec<egui::Pos2> = Vec::new();
    let mut last_tick = f64::NEG_INFINITY;
    for r in &comb.rates {
        if r.jump {
            painter.add(Shape::line(std::mem::take(&mut line), ink));
            let cut = [pt(r.along0.round() + 0.5, 0.0), pt(r.along0.round() + 0.5, thick)];
            painter.extend(Shape::dashed_line(&cut, Stroke::new(hair, c.ink2), 2.0, 2.0));
        } else if r.along0 - last_tick >= 4.0 && r.along0 > 0.0 {
            let x = r.along0.round() + 0.5;
            painter.line_segment([pt(x, thick - 4.0), pt(x, thick)], Stroke::new(hair, c.ink3));
            last_tick = r.along0;
        }
        let y = at(r.ppm);
        line.push(pt(r.along0, y));
        line.push(pt(r.along1, y));
    }
    painter.add(Shape::line(line, ink));
}

/// The strip's full scale: "±200 ppm", "~" ahead when the largest rate is not a whole ppm.
pub fn scale_text(ppm_max: f64) -> String {
    let lead = if (ppm_max - ppm_max.round()).abs() < 1e-6 { "" } else { "~" };
    format!("{lead}±{:.0} ppm", ppm_max.round())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn knobs(exaggeration: Exaggeration, jump: bool) -> DriftKnobs {
        DriftKnobs { exaggeration, jump, ..DriftKnobs::default() }
    }

    #[test]
    fn the_map_is_continuous_but_for_the_jump() {
        for jump in [false, true] {
            let d = Drift::new(ClockKey(1), &knobs(Exaggeration::X1, jump)).expect("an increasing map");
            let breaks = d.map.segments().windows(2).filter(|w| matches!(w, [a, b] if a.a1() != Some(b.a0()))).count();
            assert_eq!(breaks, usize::from(jump));
            // the fast stretch adds twice the amplitude to the sine
            assert!(d.ppm_max > 400.0 && d.ppm_max <= 600.5, "{}", d.ppm_max);
            assert!(!d.capped);
        }
    }

    #[test]
    fn the_offset_grows_with_the_drift_and_jumps() {
        let d = Drift::new(ClockKey(1), &knobs(Exaggeration::X1, true)).expect("map");
        assert_eq!(d.offset_at(Tick(BASE)).as_deref(), Some("0 s"));
        // across the jump the device reads 1.8 ms more, give or take a tick of drift
        let at = d.map.segments().windows(2).find_map(|w| match w {
            [a, b] if a.a1() != Some(b.a0()) => Some(b.b0()),
            _ => None,
        });
        let at = at.expect("a jump");
        let (before, _) = d.offset_ns(Tick(at.0 - 1)).expect("mapped");
        let (after, _) = d.offset_ns(at).expect("mapped");
        assert!((after - before - 1_800_000).abs() <= 2, "{before} to {after}");
        let span = TickSpan::new(Tick(BASE + 41_000_000_000), Tick(BASE + 42_000_000_000)).expect("span");
        let both = d.both(span).expect("mapped");
        assert!(both.starts_with("host 1 s · device "), "{both}");
        assert_ne!(both, "host 1 s · device 1 s", "the fast stretch reads more on the device");
    }

    #[test]
    fn an_exaggerated_rate_is_held() {
        let d = Drift::new(ClockKey(1), &knobs(Exaggeration::X10000, true)).expect("map");
        assert!(d.capped);
        assert!(d.ppm_max <= 1e6 * (1.0 / (1.0 - DEVIATION_MAX) - 1.0) + 1.0, "{}", d.ppm_max);
        assert_eq!(scale_text(200.0), "±200 ppm");
        assert_eq!(scale_text(200.4), "~±200 ppm");
    }
}
