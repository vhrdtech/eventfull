//! Angles that wrap (TL-20): a series whose values come back at one end of a range past the other, such as a heading or
//! a rotor's angle. [Wrap] says how its lane draws and how its columns are folded from summaries.

use super::scale::{Round, ValueAxis, ValueRange};
use super::{TracePoint, WrapEnd};

/// The range a series of angles wraps in: a value past one end comes back at the other.
///
/// A host says a track wraps by its look ([SeriesLook::wrap](super::SeriesLook::wrap)), which the timeline passes to
/// the lane ([SeriesLaneInput::wrap](super::SeriesLaneInput::wrap)). Its lane draws on the wrap's range, never on one
/// fitted to the data, and never draws a line across the lane where a value wraps. A line between two samples goes the
/// short way round. Where that way passes an end of the range, the line is drawn to that edge of the lane and goes on
/// from the other edge ([Self::crossing]).
///
/// Zoomed out, a column's samples are an arc of the circle, not an interval of numbers. The lane unwraps them as it
/// folds them: each sample, and each summary node, moves by whole turns to lie next to the one before it in its
/// channel. A column then holds an interval of unwrapped values. A column whose interval passes an end of the range
/// draws as two pieces, one up to that edge and one on from the other, and its envelope goes on from the other edge. A
/// column that holds a whole turn draws across the whole lane, as its samples sweep it.
///
/// The store keeps the minimum, maximum and sum of the wrapped values per summary node. Those cannot say on which side
/// of the wrap a node's samples lie, nor whether they swept round. So a node, or a column of the store's, whose values
/// span at most half a turn ([Self::span_max]) is taken as the arc from its minimum to its maximum. A wider one is read
/// from the level below, down to the samples. Unwrapping assumes that two samples in a row lie less than half a turn
/// apart; under that assumption the columns are exact, whatever level answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrap {
    /// Radians from −π to π.
    PlusMinusPi,
    /// Radians from 0 to 2π.
    ZeroToTwoPi,
    /// Degrees from −180 to 180.
    PlusMinus180Deg,
    /// Degrees from 0 to 360.
    ZeroTo360Deg,
}

/// π to the 16 digits that parse to [std::f64::consts::PI].
const PI: Round = Round { mantissa: 3_141_592_653_589_793, exp10: -15 };
/// 2π to the 16 digits that parse to [std::f64::consts::TAU].
const TAU: Round = Round { mantissa: 6_283_185_307_179_586, exp10: -15 };

/// A column's piece within one turn: the values it draws, back in the range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Piece {
    /// The turn its unwrapped values lie in, counted from the range: 0 for values in it.
    pub turn: i64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

impl Wrap {
    /// Every range, in declaration order.
    pub const ALL: [Self; 4] = [Self::PlusMinusPi, Self::ZeroToTwoPi, Self::PlusMinus180Deg, Self::ZeroTo360Deg];

    /// The range's bounds, exact.
    fn rounds(self) -> (Round, Round) {
        let deg = |m: i64| Round { mantissa: m, exp10: 0 };
        match self {
            Self::PlusMinusPi => (PI.negated(), PI),
            Self::ZeroToTwoPi => (Round::ZERO, TAU),
            Self::PlusMinus180Deg => (deg(-180), deg(180)),
            Self::ZeroTo360Deg => (Round::ZERO, deg(360)),
        }
    }

    /// The lowest value: a value at the highest is written as this one.
    pub fn lo(self) -> f64 {
        match self {
            Self::PlusMinusPi => -std::f64::consts::PI,
            Self::ZeroToTwoPi | Self::ZeroTo360Deg => 0.0,
            Self::PlusMinus180Deg => -180.0,
        }
    }

    /// The highest value, the lowest one turn up; outside the range.
    pub fn hi(self) -> f64 {
        match self {
            Self::PlusMinusPi => std::f64::consts::PI,
            Self::ZeroToTwoPi => std::f64::consts::TAU,
            Self::PlusMinus180Deg => 180.0,
            Self::ZeroTo360Deg => 360.0,
        }
    }

    /// A turn: the range's width.
    // spirit-level: allow(C0033) an angle's turn in the range's own unit, radians or degrees, not a time
    pub fn period(self) -> f64 {
        match self {
            Self::PlusMinusPi | Self::ZeroToTwoPi => std::f64::consts::TAU,
            Self::PlusMinus180Deg | Self::ZeroTo360Deg => 360.0,
        }
    }

    /// The widest span of values a summary node or column may have to be drawn as the arc between its minimum and
    /// maximum: half a turn.
    pub fn span_max(self) -> f64 {
        self.period() / 2.0
    }

    /// The axis a lane of the series draws on: the range, exactly.
    pub fn axis(self) -> ValueAxis {
        let (lo, hi) = self.rounds();
        ValueAxis::linear(ValueRange { lo, hi })
    }

    /// The texts of the range's lower and upper bounds, without a unit: "−π" and "π", "0" and "360".
    pub fn bound_texts(self) -> (&'static str, &'static str) {
        match self {
            Self::PlusMinusPi => ("\u{2212}\u{3c0}", "\u{3c0}"),
            Self::ZeroToTwoPi => ("0", "2\u{3c0}"),
            Self::PlusMinus180Deg => ("\u{2212}180", "180"),
            Self::ZeroTo360Deg => ("0", "360"),
        }
    }

    /// `v` moved by whole turns into the range, from [Self::lo] up to [Self::hi] and short of it; a value that is not
    /// finite as it is.
    pub fn wrap(self, v: f64) -> f64 {
        if !v.is_finite() {
            return v;
        }
        let (lo, p) = (self.lo(), self.period());
        let w = lo + (v - lo).rem_euclid(p);
        // the remainder of a value a hair under a whole turn rounds up to the turn
        if w >= self.hi() { lo } else { w }
    }

    /// The turn unwrapped value `u` lies in, counted from the range: 0 inside it, 1 a turn above.
    pub(super) fn turn_of(self, u: f64) -> i64 {
        ((u - self.lo()) / self.period()).floor() as i64
    }

    /// The whole turns to move values from `a` to `b` by so their middle lies nearest the middle of the values `before`
    /// of the piece before them.
    pub(super) fn shift(self, (a, b): (f64, f64), (b0, b1): (f64, f64)) -> f64 {
        let p = self.period();
        ((f64::midpoint(b0, b1) - f64::midpoint(a, b)) / p).round() * p
    }

    /// Where a line from a sample at `v0`, `along0` along the lane, to one at `v1`, `along1` along, crosses an end of
    /// the range the short way round: along the lane, the value of the edge it leaves the lane at, and of the edge it
    /// comes back at. None where it stays inside. Both values lie in the range ([Self::wrap]); two half a turn apart
    /// go down.
    pub fn crossing(self, (along0, v0): (f64, f64), (along1, v1): (f64, f64)) -> Option<(f64, f64, f64)> {
        let (lo, hi, p) = (self.lo(), self.hi(), self.period());
        let d = (v1 - v0 + p / 2.0).rem_euclid(p) - p / 2.0;
        let u = v0 + d;
        let (edge, back) = if u >= hi {
            (hi, lo)
        } else if u < lo {
            (lo, hi)
        } else {
            return None;
        };
        let t = if d == 0.0 { 0.0 } else { ((edge - v0) / d).clamp(0.0, 1.0) };
        Some((along0 + t * (along1 - along0), edge, back))
    }

    /// Splits a line through `points`, their values in the range, where it crosses an end of the range: `f` gets each
    /// piece's points, the edge it comes in from before its first and the edge it goes out to after its last.
    pub(super) fn split_line(self, points: &[TracePoint], mut f: impl FnMut(std::ops::Range<usize>, Option<WrapEnd>, Option<WrapEnd>)) {
        let mut from = (0, None);
        for (k, pair) in points.windows(2).enumerate() {
            let [p, q] = pair else { continue };
            if let Some((along, edge, back)) = self.crossing((p.along, p.value), (q.along, q.value)) {
                f(from.0..k + 1, from.1, Some(WrapEnd { along, value: edge }));
                from = (k + 1, Some(WrapEnd { along, value: back }));
            }
        }
        if from.0 < points.len() {
            f(from.0..points.len(), from.1, None);
        }
    }

    /// The pieces a column of unwrapped values from `lo_u` to `hi_u`, their mean `mean_u`, draws as, in drawing order:
    /// the turn its first value `first_u` lies in first.
    ///
    /// A column within one turn is one piece; one across an end of the range is two, the first up to that edge and the
    /// second on from the other; one that holds a whole turn is the whole range, in the turn of its first value. A
    /// piece's mean is the column's, held to the piece.
    pub(super) fn split(self, (lo_u, hi_u): (f64, f64), mean_u: f64, first_u: f64) -> [Option<Piece>; 2] {
        let (lo, hi, p) = (self.lo(), self.hi(), self.period());
        let first = self.turn_of(first_u);
        if hi_u - lo_u >= p {
            let mean = self.wrap(mean_u);
            return [Some(Piece { turn: first, min: lo, max: hi, mean }), None];
        }
        let (kl, kh) = (self.turn_of(lo_u), self.turn_of(hi_u));
        let at = |k: i64| k as f64 * p;
        let piece = |k: i64, min: f64, max: f64| Piece { turn: k, min, max, mean: (mean_u - at(k)).clamp(min, max) };
        if kl >= kh {
            return [Some(piece(kl, lo_u - at(kl), hi_u - at(kl))), None];
        }
        let (low, high) = (piece(kl, lo_u - at(kl), hi), piece(kh, lo, hi_u - at(kh)));
        if first == kh {
            [Some(high), Some(low)]
        } else {
            [Some(low), Some(high)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Piece, Wrap};
    use crate::series::{TracePoint, WrapEnd};
    use std::f64::consts::PI;

    fn points(values: &[f64]) -> Vec<TracePoint> {
        (0..)
            .zip(values)
            .map(|(i, &value)| TracePoint { along: 10.0 * i as f64, value, index: i, tick: i.cast_signed() })
            .collect()
    }

    /// The pieces [Wrap::split_line] makes of `values`: their points' values and their ends.
    fn split(w: Wrap, values: &[f64]) -> Vec<(Vec<f64>, Option<WrapEnd>, Option<WrapEnd>)> {
        let p = points(values);
        let mut out = Vec::new();
        w.split_line(&p, |r, a, b| out.push((p.get(r).unwrap_or_default().iter().map(|t| t.value).collect(), a, b)));
        out
    }

    #[test]
    fn the_bounds_are_the_ranges_exactly() {
        for w in Wrap::ALL {
            let (lo, hi) = (w.axis().range.lo.value(), w.axis().range.hi.value());
            assert_eq!((lo, hi), (w.lo(), w.hi()), "{w:?}");
            assert_eq!(w.hi() - w.lo(), w.period(), "{w:?}");
        }
        // the degrees' texts are their bounds as an axis writes them, with a true minus
        for w in [Wrap::PlusMinus180Deg, Wrap::ZeroTo360Deg] {
            let (lo, hi) = (w.axis().range.lo.text(), w.axis().range.hi.text());
            assert_eq!(w.bound_texts(), (lo.as_str(), hi.as_str()), "{w:?}");
        }
        assert_eq!(Wrap::PlusMinusPi.bound_texts(), ("\u{2212}\u{3c0}", "\u{3c0}"));
    }

    #[test]
    fn a_value_wraps_into_the_range() {
        let w = Wrap::PlusMinus180Deg;
        assert_eq!(w.wrap(190.0), -170.0);
        assert_eq!(w.wrap(-190.0), 170.0);
        assert_eq!(w.wrap(180.0), -180.0);
        assert_eq!(w.wrap(-180.0), -180.0);
        assert_eq!(w.wrap(725.0), 5.0);
        assert!(w.wrap(f64::NAN).is_nan());
        assert_eq!(w.wrap(f64::INFINITY), f64::INFINITY);
        let r = Wrap::ZeroToTwoPi;
        assert_eq!(r.wrap(-0.5), std::f64::consts::TAU - 0.5);
        // a hair under a turn below zero: the remainder rounds up to the turn, which is the range's start
        assert_eq!(r.wrap(-1e-300), 0.0);
        let mut rng = eventfull_datagen::Rng::new(5);
        for _ in 0..1000 {
            for w in Wrap::ALL {
                let v = (rng.unit() - 0.5) * 20.0 * w.period();
                let x = w.wrap(v);
                assert!(x >= w.lo() && x < w.hi(), "{w:?} {v} -> {x}");
                let turns = (v - x) / w.period();
                assert!((turns - turns.round()).abs() < 1e-9, "{w:?} {v} -> {x}: whole turns");
            }
        }
    }

    #[test]
    fn a_line_crosses_the_short_way_round() {
        let w = Wrap::PlusMinus180Deg;
        // up through 180: from 170 to -170 is 20 degrees up, half way at the edge
        assert_eq!(w.crossing((0.0, 170.0), (10.0, -170.0)), Some((5.0, 180.0, -180.0)));
        // down through -180
        assert_eq!(w.crossing((0.0, -175.0), (10.0, 165.0)), Some((2.5, -180.0, 180.0)));
        // the short way from -170 to 170 is down through -180; from -80 to 80 up through 0
        assert_eq!(w.crossing((0.0, -170.0), (10.0, 170.0)), Some((5.0, -180.0, 180.0)));
        assert_eq!(w.crossing((0.0, -80.0), (10.0, 80.0)), None);
        assert_eq!(w.crossing((0.0, 10.0), (10.0, 10.0)), None);
        // half a turn apart goes down
        assert_eq!(w.crossing((0.0, 0.0), (10.0, -180.0)), None);
        assert_eq!(w.crossing((0.0, -90.0), (10.0, 90.0)), Some((5.0, -180.0, 180.0)));
        // to the end exactly: the next sample is the start of the range
        assert_eq!(w.crossing((0.0, 170.0), (10.0, -180.0)), Some((10.0, 180.0, -180.0)));
    }

    #[test]
    fn a_line_splits_at_each_wrap() {
        let w = Wrap::PlusMinusPi;
        let s = split(w, &[2.8, 3.0, -3.0, -2.8]);
        let [(a, a_in, a_out), (b, b_in, b_out)] = s.as_slice() else {
            panic!("two pieces: {s:?}");
        };
        assert_eq!((a.as_slice(), *a_in), ([2.8, 3.0].as_slice(), None));
        assert_eq!((b.as_slice(), *b_out), ([-3.0, -2.8].as_slice(), None));
        let (out, back) = (a_out.expect("leaves at the edge"), b_in.expect("comes back at the other"));
        assert_eq!((out.value, back.value), (PI, -PI));
        assert_eq!(out.along, back.along);
        assert!(out.along > 10.0 && out.along < 20.0, "{out:?}");
        // a line that never wraps is one piece
        assert_eq!(split(w, &[-1.0, 0.0, 1.0, 0.5]).len(), 1);
        // a spin: a piece per wrap
        let spin: Vec<f64> = (0..40).map(|i| w.wrap(f64::from(i) * 1.1)).collect();
        let s = split(w, &spin);
        let wraps = spin.windows(2).filter(|p| matches!(p, [a, b] if b < a)).count();
        assert_eq!(s.len(), wraps + 1, "{s:?}");
        // every point drawn once, in order
        let drawn: Vec<f64> = s.iter().flat_map(|p| p.0.clone()).collect();
        assert_eq!(drawn, spin);
        assert!(s.iter().skip(1).all(|p| p.1.is_some_and(|e| e.value == -PI)));
        // never a segment longer than half a turn across
        for (v, a, b) in &s {
            let all: Vec<f64> = a.iter().map(|e| e.value).chain(v.iter().copied()).chain(b.iter().map(|e| e.value)).collect();
            assert!(all.windows(2).all(|p| matches!(p, [a, b] if (b - a).abs() <= PI)), "{all:?}");
        }
    }

    #[test]
    fn a_piece_moves_by_whole_turns_next_to_the_one_before() {
        let w = Wrap::PlusMinus180Deg;
        assert_eq!(w.shift((-175.0, -170.0), (170.0, 178.0)), 360.0);
        assert_eq!(w.shift((170.0, 175.0), (-178.0, -175.0)), -360.0);
        assert_eq!(w.shift((10.0, 20.0), (0.0, 5.0)), 0.0);
        // many turns up, as a spin unwraps
        assert_eq!(w.shift((-175.0, -170.0), (1980.0, 1985.0)), 2160.0);
    }

    #[test]
    fn a_column_within_a_turn_is_one_piece() {
        let w = Wrap::PlusMinus180Deg;
        let p = |turn, min, max, mean| Some(Piece { turn, min, max, mean });
        assert_eq!(w.split((10.0, 20.0), 15.0, 10.0), [p(0, 10.0, 20.0, 15.0), None]);
        assert_eq!(w.split((370.0, 380.0), 375.0, 380.0), [p(1, 10.0, 20.0, 15.0), None]);
        assert_eq!(w.split((-370.0, -360.0), -365.0, -370.0), [p(-1, -10.0, 0.0, -5.0), None]);
    }

    #[test]
    fn a_column_across_the_wrap_is_two_pieces_never_the_whole_range() {
        let w = Wrap::PlusMinus180Deg;
        let p = |turn, min, max, mean| Some(Piece { turn, min, max, mean });
        // going up: to 180 first, then on from -180
        assert_eq!(w.split((170.0, 190.0), 175.0, 170.0), [p(0, 170.0, 180.0, 175.0), p(1, -180.0, -170.0, -180.0)]);
        // going down: from the turn above to -180 first, then on from 180
        assert_eq!(w.split((170.0, 190.0), 185.0, 190.0), [p(1, -180.0, -170.0, -175.0), p(0, 170.0, 180.0, 180.0)]);
        // neither piece is the whole range
        let mut rng = eventfull_datagen::Rng::new(6);
        for _ in 0..1000 {
            let lo = (rng.unit() - 0.5) * 3000.0;
            let hi = lo + rng.unit() * 359.0;
            let mean = lo + (hi - lo) * rng.unit();
            let first = if rng.unit() < 0.5 { lo } else { hi };
            let pieces = w.split((lo, hi), mean, first);
            let mut width = 0.0;
            for q in pieces.iter().flatten() {
                assert!(q.min >= w.lo() && q.max <= w.hi() && q.min <= q.max, "{lo} {hi}: {q:?}");
                assert!(q.mean >= q.min && q.mean <= q.max, "{lo} {hi}: {q:?}");
                width += q.max - q.min;
            }
            assert!((width - (hi - lo)).abs() < 1e-9, "{lo} {hi}: {pieces:?} cover the column");
            let first_turn = pieces.first().copied().flatten().map(|q| q.turn);
            assert_eq!(first_turn, Some(w.turn_of(first)), "{lo} {hi}: the entry's turn first");
        }
    }

    #[test]
    fn a_column_of_a_whole_turn_is_the_whole_range() {
        let w = Wrap::ZeroToTwoPi;
        let tau = std::f64::consts::TAU;
        let [a, b] = w.split((1.0, 1.0 + tau + 0.5), 4.0, 1.0);
        assert_eq!(a, Some(Piece { turn: 0, min: 0.0, max: tau, mean: 4.0 }));
        assert_eq!(b, None);
    }
}
