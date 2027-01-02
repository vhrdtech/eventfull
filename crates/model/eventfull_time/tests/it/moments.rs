//! Exact points between ticks: against a naive model in plain long integers, through the maps of 1 ps and 1 fs clocks, and
//! at the ends of what the numbers hold.

use std::cmp::Ordering;
use std::hash::{BuildHasher, RandomState};

use eventfull_time::{ClockKey, ClockMap, ConvertError, ExactError, ExactTicks, FractionError, MapSegment, Moment, Ratio64, Tick, Ticks};
use proptest::prelude::*;

const A: ClockKey = ClockKey(1);
const B: ClockKey = ClockKey(2);

const LIMBS: usize = 32;

/// The low 32 bits.
fn low(n: u128) -> u32 {
    u32::try_from(n & u128::from(u32::MAX)).expect("32 bits")
}

/// A signed integer of 1024 bits in two's complement: far more than any number here needs, so nothing wraps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Big([u32; LIMBS]);

impl Big {
    fn of(mut n: u128) -> Self {
        Self([(); LIMBS].map(|()| {
            let limb = low(n);
            n >>= u32::BITS;
            limb
        }))
    }

    fn signed(n: i64) -> Self {
        let size = Self::of(u128::from(n.unsigned_abs()));
        if n < 0 { Self::of(0).minus(size) } else { size }
    }

    fn plus(mut self, other: Self) -> Self {
        let mut carry = 0;
        for (limb, more) in self.0.iter_mut().zip(other.0) {
            carry += u128::from(*limb) + u128::from(more);
            *limb = low(carry);
            carry >>= u32::BITS;
        }
        self
    }

    fn minus(self, other: Self) -> Self {
        self.plus(Self(other.0.map(|limb| !limb))).plus(Self::of(1))
    }

    fn times(self, other: Self) -> Self {
        let mut sum = Self::of(0);
        for (place, by) in self.0.into_iter().enumerate() {
            let mut carry = 0;
            let mut row = other.0.map(|limb| {
                carry += u128::from(limb) * u128::from(by);
                let out = low(carry);
                carry >>= u32::BITS;
                out
            });
            row.rotate_right(place);
            row.iter_mut().take(place).for_each(|limb| *limb = 0);
            sum = sum.plus(Self(row));
        }
        sum
    }

    fn sign(self) -> Ordering {
        if self.0.last().is_some_and(|limb| limb >> 31 == 1) {
            Ordering::Less
        } else if self == Self::of(0) {
            Ordering::Equal
        } else {
            Ordering::Greater
        }
    }
}

/// A fraction of two long integers, never reduced; the denominator is above 0.
#[derive(Debug, Clone, Copy)]
struct Naive {
    num: Big,
    den: Big,
}

impl Naive {
    fn of(whole: i64, (num, den): (u128, u128)) -> Self {
        let den = Big::of(den);
        Self { num: Big::signed(whole).times(den).plus(Big::of(num)), den }
    }

    fn moment(m: Moment) -> Self {
        Self::of(m.floor().0, m.fraction())
    }

    fn amount(d: ExactTicks) -> Self {
        Self::of(d.floor().0, d.fraction())
    }

    fn minus(self, other: Self) -> Self {
        let num = self.num.times(other.den).minus(other.num.times(self.den));
        Self { num, den: self.den.times(other.den) }
    }

    fn plus(self, other: Self) -> Self {
        let num = self.num.times(other.den).plus(other.num.times(self.den));
        Self { num, den: self.den.times(other.den) }
    }

    fn times(self, slope: Ratio64) -> Self {
        let (up, down) = slope.parts();
        Self {
            num: self.num.times(Big::of(up.into())),
            den: self.den.times(Big::of(down.into())),
        }
    }

    fn against(self, other: Self) -> Ordering {
        self.minus(other).num.sign()
    }

    /// Whether it is in the ticks that an `i64` counts: from the first on, and before the one after the last.
    fn fits(self) -> bool {
        let end = Self { num: Big::of(1 << 63), den: Big::of(1) };
        self.against(Self::of(i64::MIN, (0, 1))).is_ge() && self.against(end).is_lt()
    }
}

/// Any tick, the ends and those near 0 more often.
fn tick() -> impl Strategy<Value = i64> {
    prop_oneof![
        any::<i64>(),
        -3_i64..4,
        (0_i64..3).prop_map(|n| i64::MIN + n),
        (0_i64..3).prop_map(|n| i64::MAX - n)
    ]
}

/// Any fraction below 1, plain and awkward denominators more often.
fn fraction() -> impl Strategy<Value = (u128, u128)> {
    let known = vec![
        1,
        2,
        3,
        1000,
        1_000_000,
        1 << 64,
        u128::from(u64::MAX),
        1 << 127,
        u128::MAX - 1,
        u128::MAX,
    ];
    let den = prop_oneof![4 => proptest::sample::select(known), 1 => 1..=u128::MAX, 1 => 1_u128..50];
    (den, any::<u128>(), 0_u128..3).prop_map(|(den, pick, kind)| {
        let num = match kind {
            0 => pick % den,
            1 => den - 1,
            _ => u128::from(den > 1),
        };
        (num, den)
    })
}

fn moment() -> impl Strategy<Value = Moment> {
    (tick(), fraction()).prop_map(|(t, (num, den))| Moment::new(Tick(t), num, den).expect("below 1"))
}

fn slope() -> impl Strategy<Value = Ratio64> {
    let part = || prop_oneof![1..=u64::MAX, 1_u64..100, Just(1_000_000), Just(u64::MAX), Just(u64::MAX - 1)];
    (part(), part()).prop_map(|(up, down)| Ratio64::new(up, down).expect("above 0"))
}

fn segment(a0: i64, a1: Option<i64>, b0: i64, (up, down): (u64, u64)) -> MapSegment {
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), Ratio64::new(up, down).expect("above 0"), 3).expect("not empty")
}

fn at(tick: i64) -> Moment {
    Moment::at(Tick(tick))
}

fn between(tick: i64, num: u128, den: u128) -> Moment {
    Moment::new(Tick(tick), num, den).expect("below 1")
}

proptest! {
    // the seed and failure persistence are the workspace's (BUILD-12, justfile); more cases through PROPTEST_CASES
    #![proptest_config(ProptestConfig { cases: 2048, ..ProptestConfig::default() })]

    #[test]
    fn a_tick_of_a_fine_clock_comes_back_from_nanoseconds(t in tick(), per_ns in proptest::sample::select(vec![1000_u32, 1_000_000]), start in tick(), image in -1_000_000_000_i64..1_000_000_000) {
        // over the whole range: the fine ticks start at the first there is
        let whole = segment(i64::MIN, None, i64::MIN / i64::from(per_ns), (1, per_ns.into()));
        // and from any tick on
        let later = segment(start, None, image, (1, per_ns.into()));
        for s in [whole, later] {
            if !s.contains(Tick(t)) {
                prop_assert_eq!(s.map_moment(at(t)), Err(ConvertError::Unmapped { tick: Tick(t) }));
                continue;
            }
            let there = s.map_moment(at(t)).expect("fewer ticks");
            prop_assert!(!there.rounded);
            prop_assert_eq!(there.moment.tick(), s.map_exact(Tick(t)), "on a tick only where the map is");
            let back = s.unmap_moment(there.moment).expect("it came from there");
            prop_assert!(!back.rounded);
            prop_assert_eq!(back.moment.tick(), Some(Tick(t)));
        }
    }

    #[test]
    fn order_equality_and_hash_agree_with_long_integers(a in moment(), b in moment(), scale in 1_u128..1000) {
        let naive = Naive::moment(a).against(Naive::moment(b));
        prop_assert_eq!(a.cmp(&b), naive);
        prop_assert_eq!(a == b, naive.is_eq());
        // the same value from other numbers
        let (num, den) = a.fraction();
        if let (Some(num), Some(den)) = (num.checked_mul(scale), den.checked_mul(scale)) {
            let same = Moment::new(a.floor(), num, den).expect("below 1");
            prop_assert_eq!(same, a);
            let state = RandomState::new();
            prop_assert_eq!(state.hash_one(same), state.hash_one(a));
        }
    }

    #[test]
    fn a_difference_and_a_move_agree_with_long_integers(a in moment(), b in moment()) {
        let (x, y) = (Naive::moment(a), Naive::moment(b));
        match a.checked_since(b) {
            Ok(d) => {
                prop_assert!(Naive::amount(d).against(x.minus(y)).is_eq());
                prop_assert_eq!(d.cmp(&ExactTicks::from(Ticks(0))), a.cmp(&b));
                prop_assert_eq!(b.checked_add(d), Ok(a));
                prop_assert_eq!(a.checked_sub(d), Ok(b));
            }
            Err(ExactError::Overflow) => prop_assert!(!x.minus(y).fits()),
            // of two fractions that share nothing, the lowest denominator is the product
            Err(ExactError::TooFine) => prop_assert!(a.fraction().1.checked_mul(b.fraction().1).is_none()),
        }
        let (num, den) = b.fraction();
        let d = ExactTicks::new(Ticks(b.floor().0), num, den).expect("below 1");
        match a.checked_add(d) {
            Ok(sum) => prop_assert!(Naive::moment(sum).against(x.plus(y)).is_eq()),
            Err(ExactError::Overflow) => prop_assert!(!x.plus(y).fits()),
            Err(ExactError::TooFine) => prop_assert!(den.checked_mul(a.fraction().1).is_none()),
        }
    }

    #[test]
    fn floor_and_ceil_are_the_ticks_around(a in moment()) {
        prop_assert!(Moment::at(a.floor()) <= a);
        match (a.ceil(), a.tick()) {
            (Some(ceil), Some(tick)) => prop_assert_eq!((ceil, a.floor()), (tick, tick)),
            (Some(ceil), None) => {
                prop_assert!(a < Moment::at(ceil));
                prop_assert_eq!(ceil.checked_since(a.floor()), Some(Ticks(1)));
            }
            (None, tick) => prop_assert_eq!((a.floor(), tick), (Tick(i64::MAX), None)),
        }
    }

    #[test]
    fn a_segment_maps_as_long_integers_do(a in moment(), a0 in tick(), b0 in tick(), slope in slope()) {
        let s = MapSegment::new(Tick(a0), None, Tick(b0), slope, 0).expect("not empty");
        let exact = Naive::moment(a).minus(Naive::of(a0, (0, 1))).times(slope).plus(Naive::of(b0, (0, 1)));
        let clamped = a.along_clamped(&s);
        match s.map_moment(a) {
            Ok(there) => {
                let off = exact.minus(Naive::moment(there.moment));
                if there.rounded {
                    prop_assert!(off.num.sign().is_gt(), "below the exact point");
                    prop_assert!(off.against(Naive::of(0, (1, 1 << 64))).is_lt(), "by less than 2^-64");
                } else {
                    prop_assert!(off.num.sign().is_eq());
                    // never out of the segment; its error bound is 0
                    let back = s.unmap_moment(there.moment).expect("it came from there");
                    prop_assert_eq!((back.moment, back.rounded, back.error), (a, false, 0));
                }
                // it rounds the fraction to 2^-63 before the rate
                let (up, down) = slope.parts();
                let reach = Naive { num: Big::of(u128::from(up) + u128::from(down)), den: Big::of(u128::from(down) << 62) };
                prop_assert!(exact.minus(Naive::moment(clamped)).against(reach).is_le());
                prop_assert!(Naive::moment(clamped).minus(exact).against(reach).is_le());
            }
            Err(ConvertError::Unmapped { tick }) => prop_assert!(tick == a.floor() && tick < Tick(a0)),
            Err(e) => {
                prop_assert_eq!(e, ConvertError::Overflow);
                prop_assert!(!exact.fits());
                // its own rounding may leave it just short of the end
                prop_assert_eq!(clamped.floor(), Tick(if exact.num.sign().is_lt() { i64::MIN } else { i64::MAX }));
            }
        }
    }

    #[test]
    fn a_lossy_distance_is_close_and_has_the_sign_of_the_exact_one(a in moment(), b in moment()) {
        let far = a.lossy_since(b);
        prop_assert_eq!(far, -b.lossy_since(a));
        prop_assert!(far.partial_cmp(&0.0).is_some_and(|o| o == a.cmp(&b) || o.is_eq()));
        let whole = (i128::from(a.floor().0) - i128::from(b.floor().0)) as f64;
        prop_assert!((far - whole).abs() <= 1.0 + whole.abs() * 1e-15);
    }
}

#[test]
fn a_bad_fraction_is_refused() {
    assert_eq!(Moment::new(Tick(0), 0, 0), Err(FractionError::ZeroDenominator));
    assert_eq!(Moment::new(Tick(0), 3, 3), Err(FractionError::NotBelowOne));
    assert_eq!(ExactTicks::new(Ticks(0), 1, 0), Err(FractionError::ZeroDenominator));
    assert_eq!(ExactTicks::new(Ticks(0), u128::MAX, 1), Err(FractionError::NotBelowOne));
    assert_eq!(Moment::new(Tick(5), 0, 9), Ok(at(5)), "nothing of a tick is the tick");
}

#[test]
fn floor_and_ceil_go_down_and_up_below_zero() {
    let m = between(-2, 1, 4);
    assert_eq!((m.floor(), m.ceil(), m.tick()), (Tick(-2), Some(Tick(-1)), None), "-1.75");
    assert_eq!((at(-2).floor(), at(-2).ceil(), at(-2).tick()), (Tick(-2), Some(Tick(-2)), Some(Tick(-2))));
    assert_eq!(between(i64::MAX, 1, 2).ceil(), None, "no tick after the last");
    let quarter_back = at(0).checked_since(between(0, 1, 4)).expect("fits");
    assert_eq!((quarter_back.floor(), quarter_back.fraction(), quarter_back.ticks()), (Ticks(-1), (3, 4), None));
}

#[test]
fn what_no_number_holds_is_refused_by_name() {
    assert_eq!(at(i64::MAX).checked_since(at(-1)), Err(ExactError::Overflow));
    assert_eq!(at(i64::MAX).checked_add(Ticks(1).into()), Err(ExactError::Overflow));
    let (fine, other) = (between(0, 1, u128::MAX), between(0, 1, u128::MAX - 1));
    assert_eq!(fine.checked_since(other), Err(ExactError::TooFine));
    assert!(other.lossy_since(fine) >= 0.0, "their order stays");
}

#[test]
fn a_rounded_conversion_says_so() {
    let s = segment(0, None, 0, (1, 3));
    let there = s.map_moment(between(0, 1, u128::MAX - 1)).expect("in the segment");
    assert!(there.rounded, "the exact one takes 130 bits");
    assert_eq!(there.moment, at(0));
    let there = s.map_moment(between(1, u128::MAX - 1, u128::MAX)).expect("in the segment");
    assert!(there.rounded);
    assert_eq!(there.moment, between(0, u128::from(u64::MAX / 3) * 2, 1 << 64), "two thirds, rounded down");
    // a large denominator that the rate takes away again is exact
    let back = segment(0, None, 0, (3, 1)).map_moment(between(0, 1, u128::MAX)).expect("in the segment");
    assert_eq!((back.moment, back.rounded), (between(0, 1, u128::MAX / 3), false));
}

/// Ticks 0 to 9 at 3/2, a gap, then from 20 on at 1/1000.
fn two_parts() -> ClockMap {
    ClockMap::new(A, B, vec![segment(0, Some(9), 0, (3, 2)), segment(20, None, 50, (1, 1000))]).expect("increasing")
}

fn unmapped(tick: i64) -> Result<Moment, ConvertError> {
    Err(ConvertError::Unmapped { tick: Tick(tick) })
}

#[test]
fn a_map_says_what_it_does_not_map() {
    let map = two_parts();
    let there = |m| map.convert_moment(A, m).map(|x| x.moment);
    assert_eq!(there(between(1, 1, 3)), Ok(at(2)));
    assert_eq!(there(between(8, 1, 2)), Ok(between(12, 3, 4)), "the last tick goes on to the next");
    assert_eq!(there(at(9)), unmapped(9), "in the gap");
    assert_eq!(there(between(-1, 1, 2)), unmapped(-1), "before the first segment");
    assert_eq!(there(at(25)), Ok(between(50, 1, 200)));
    assert_eq!(map.convert_moment(B, at(1)), Err(ConvertError::WrongClock { expected: A, got: B }));
}

#[test]
fn a_map_says_what_comes_from_nowhere() {
    let map = two_parts();
    let back = |m| map.convert_moment_back(B, m).map(|x| x.moment);
    assert_eq!(back(at(2)), Ok(between(1, 1, 3)));
    assert_eq!(back(between(13, 49, 100)), Ok(between(8, 149, 150)));
    assert_eq!(back(between(13, 1, 2)), unmapped(13), "the line ends at 13.5, the inverse map only at 14");
    assert_eq!(back(between(49, 1, 2)), unmapped(49), "in the gap");
    assert_eq!(back(at(-1)), unmapped(-1));
    assert_eq!(back(at(i64::MAX)), Err(ConvertError::Overflow), "past the last tick");
    assert_eq!(map.convert_moment_back(A, at(1)), Err(ConvertError::WrongClock { expected: B, got: A }));
    let error = |m| map.convert_moment_back(B, m).map(|x| x.error);
    assert_eq!((error(at(2)), error(at(50))), (Ok(2), Ok(3000)), "3 target ticks in source ticks, rounded up");
}

#[test]
fn a_one_way_map_brings_nothing_back() {
    let (map, forward) = (two_parts(), two_parts().into_one_way());
    assert_eq!(forward.convert_moment(A, at(2)), map.convert_moment(A, at(2)));
    assert_eq!(forward.convert_moment_back(B, at(2)), Err(ConvertError::OneWay));
}

#[test]
fn a_map_without_a_segment_holds_nothing() {
    let empty = ClockMap::new(A, B, Vec::new()).expect("no segment");
    assert_eq!(empty.convert_moment(A, at(0)).map(|x| x.moment), unmapped(0));
    assert_eq!(empty.convert_moment_back(B, at(0)).map(|x| x.moment), unmapped(0));
}

#[test]
fn a_segment_owns_the_target_clock_from_its_start() {
    // after tick 9 the line goes on to 10 000, and the next segment starts at 9 001
    let map = ClockMap::new(A, B, vec![segment(0, Some(10), 0, (1000, 1)), segment(10, None, 9001, (1000, 1))]).expect("increasing");
    let there = map.convert_moment(A, between(9, 1, 2)).expect("in the first segment").moment;
    assert_eq!(there, at(9500));
    let back = map.convert_moment_back(B, there).expect("in the second segment").moment;
    assert_eq!(back, between(10, 499, 1000));
}
