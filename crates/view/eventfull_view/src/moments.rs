//! Exact places on a view's axis (TL-396): points and stretches between the ticks of its reference clock.
//!
//! A run may count a finer clock than the view: 1 ps or 1 fs beside 1 ns. Its items then lie between two ticks of the
//! view's clock, and only a [Moment] says where. The cursor, the skimmer, the ends of the selection, snaps, jumps and the
//! start of a play are moments; a call in whole ticks stands beside each and gives the tick at or below, a range the ticks
//! around it.
//!
//! What a place does on its way through a clock map:
//!
//! - **Exact**, as a rule: the product of the map's rates has a denominator a [Moment] holds.
//! - **Rounded** ([MappedMoment::rounded](eventfull_time::MappedMoment::rounded)): the moment is taken as it comes, below
//!   the exact place by less than 2^-64 of a tick.
//! - **Refused** (no segment holds it, or it leaves `i64`): the place is no place of the other clock. A linked view shows it
//!   as off its map ([OffMap](crate::OffMap)), a snap leaves the cursor where the pointer is, a jump passes it by. It is
//!   never moved to an edge of the map.

use eventfull_time::{AxisAnchor, Clock, ExactError, ExactTicks, FloatSecs, Moment, Rounding, Tick, TickSpan};

/// A place as a whole tick and exactly: what a caller in whole ticks reads and the moment it stands for.
///
/// The tick is the one at or below the moment; only a whole tick taken through a clock map keeps the nearest one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Exact {
    tick: Tick,
    moment: Moment,
}

impl Exact {
    /// The moment `moment` as the image of a whole tick whose nearest tick is `tick`.
    pub(crate) fn of_image(tick: Tick, moment: Moment) -> Self {
        Self { tick, moment }
    }

    /// The whole tick.
    pub fn tick(self) -> Tick {
        self.tick
    }

    /// The exact place.
    pub fn moment(self) -> Moment {
        self.moment
    }

    /// Whether the place is the tick itself.
    pub fn is_whole(self) -> bool {
        self.moment.tick() == Some(self.tick)
    }
}

impl From<Tick> for Exact {
    fn from(tick: Tick) -> Self {
        Self { tick, moment: Moment::at(tick) }
    }
}

impl From<Moment> for Exact {
    fn from(moment: Moment) -> Self {
        Self { tick: moment.floor(), moment }
    }
}

/// A stretch of time between two exact places of one clock, the earlier first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MomentSpan {
    start: Moment,
    end: Moment,
}

impl MomentSpan {
    /// The stretch from `start` to `end`; none where `end` is before `start`.
    pub fn new(start: Moment, end: Moment) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    /// The stretch between `a` and `b`, in either order.
    pub fn between(a: Moment, b: Moment) -> Self {
        Self { start: a.min(b), end: a.max(b) }
    }

    /// The stretch of no length at `m`.
    pub fn instant(m: Moment) -> Self {
        Self { start: m, end: m }
    }

    /// Where it starts.
    pub fn start(self) -> Moment {
        self.start
    }

    /// Where it ends.
    pub fn end(self) -> Moment {
        self.end
    }

    /// Whether it has no length.
    pub fn is_instant(self) -> bool {
        self.start == self.end
    }

    /// The whole ticks around it, rounded outward: the start down, the end up. A stretch inside one tick is that whole
    /// tick, so a reader in whole ticks misses nothing of it. The end stays at `i64::MAX` where no later tick is.
    ///
    /// # Panics
    ///
    /// Never: the start is not after the end.
    pub fn ticks(self) -> TickSpan {
        let end = self.end.ceil().unwrap_or(Tick(i64::MAX));
        TickSpan::new(self.start.floor(), end).expect("the floor of the earlier is not past the ceiling of the later")
    }

    /// Both ends where both are whole ticks; none else.
    pub fn whole(self) -> Option<TickSpan> {
        TickSpan::new(self.start.tick()?, self.end.tick()?)
    }

    /// Its exact length in ticks.
    ///
    /// # Errors
    ///
    /// The length leaves `i64`, or its fraction has a denominator past `u128`.
    pub fn length(self) -> Result<ExactTicks, ExactError> {
        self.end.checked_since(self.start)
    }

    /// The end farther from `m`, the later on a tie: the one that stays as a Shift-click or a Shift-drag moves the other.
    pub fn far_end(self, m: Moment) -> Moment {
        if self.is_nearer_start(m) { self.end } else { self.start }
    }

    /// Whether `m` is at least as near the start as the end.
    pub(crate) fn is_nearer_start(self, m: Moment) -> bool {
        if m <= self.start || m >= self.end {
            return m <= self.start;
        }
        match (m.checked_since(self.start), self.end.checked_since(m)) {
            (Ok(a), Ok(b)) => a <= b,
            // a difference no exact number holds: as near as floats tell, on a choice between two ends alone
            _ => m.lossy_since(self.start) <= self.end.lossy_since(m),
        }
    }

    /// The stretch that holds both.
    #[must_use]
    pub fn hull(self, o: Self) -> Self {
        Self { start: self.start.min(o.start), end: self.end.max(o.end) }
    }
}

impl From<TickSpan> for MomentSpan {
    fn from(s: TickSpan) -> Self {
        Self { start: Moment::at(s.start()), end: Moment::at(s.end()) }
    }
}

/// 2^53: an `f64` below 1 is a whole number of its parts, or within half of one.
const PARTS: f64 = 9_007_199_254_740_992.0;

/// The fraction of a tick after the floor of `m`, as a float.
fn part(m: Moment) -> f64 {
    m.lossy_since(Moment::at(m.floor()))
}

/// The time from `anchor` to `m` of `clock`; none for another clock than the anchor's, or one that counts places.
///
/// The same float as [AxisAnchor::offset_of] at a whole tick.
pub(crate) fn offset_of(anchor: AxisAnchor, clock: &Clock, m: Moment) -> Option<FloatSecs> {
    let whole = anchor.offset_of(clock, m.floor())?;
    if m.tick().is_some() {
        return Some(whole);
    }
    Some(whole + FloatSecs::of(part(m) * anchor.same_clock(clock)?.per_tick))
}

/// The place of `clock` at `offset` from `anchor`, as fine as the float tells; none as [AxisAnchor::tick_at].
pub(crate) fn moment_at(anchor: AxisAnchor, clock: &Clock, offset: FloatSecs) -> Option<Moment> {
    let floor = anchor.tick_at(clock, offset, Rounding::Floor)?;
    let into = (offset - anchor.offset_of(clock, floor)?).get() / anchor.same_clock(clock)?.per_tick;
    // the floor and the offset were each rounded: a hair outside the tick is its edge
    let parts = (into.clamp(0.0, 1.0) * PARTS).round();
    if parts >= PARTS {
        return floor.0.checked_add(1).map(|t| Moment::at(Tick(t)));
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "from 0 to below 2^53")]
    Moment::new(floor, parts as u128, PARTS as u128).ok()
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;

    use super::*;

    fn at(t: i64, num: u128, den: u128) -> Moment {
        Moment::new(Tick(t), num, den).expect("a fraction")
    }

    #[test]
    fn a_span_gives_the_ticks_around_it() {
        let inside = MomentSpan::between(at(7, 3, 4), at(7, 1, 4));
        assert_eq!(inside.ticks(), TickSpan::new(Tick(7), Tick(8)).expect("ordered"), "the whole tick");
        assert_eq!(inside.length(), Ok(ExactTicks::new(eventfull_time::Ticks(0), 1, 2).expect("a half")));
        assert_eq!(inside.whole(), None);
        let whole = TickSpan::new(Tick(-3), Tick(9)).expect("ordered");
        assert_eq!((MomentSpan::from(whole).ticks(), MomentSpan::from(whole).whole()), (whole, Some(whole)));
        let last = MomentSpan::instant(at(i64::MAX, 1, 2));
        assert_eq!(last.ticks(), TickSpan::instant(Tick(i64::MAX)), "no tick is later");
        assert_eq!(MomentSpan::new(at(2, 0, 1), at(1, 1, 2)), None);
    }

    #[test]
    fn offsets_and_moments_go_into_each_other() {
        let ns =
            Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "ns".to_owned()).expect("a clock");
        let anchor = AxisAnchor::new(ClockKey(1), Tick(9_000_000_000_000));
        for m in [
            at(9_000_000_000_003, 1, 4),
            at(8_999_999_999_999, 3, 4),
            at(9_000_000_000_000, 0, 1),
        ] {
            let back = moment_at(anchor, &ns, offset_of(anchor, &ns, m).expect("its clock")).expect("a place");
            assert!(back.lossy_since(m).abs() < 1e-12, "{m:?} came back as {back:?}");
        }
    }
}
