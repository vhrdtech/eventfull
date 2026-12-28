//! Where a segment of a stream goes on the run's timeline: right after the one before it, whatever its timestamps do.

use eventfull_time::Tick;

/// How far a segment's timestamps may lie from where the stream before it ended and still be the same clock going on.
// spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
const JOIN_NS: i128 = 1_000_000_000;

/// How far a packet's timestamp may lie from the packet before it in its segment before it is a jump of the clock.
// spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
const JUMP_NS: i128 = 10_000_000_000;

/// After how long the timestamps of an MPEG transport stream start again: 2^33 ticks of 90 kHz, about 26.5 hours.
// spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
const WRAP_NS: i128 = (1_i128 << 33) * 1_000_000_000 / 90_000;

/// What maps a stream's timestamps to the run's timeline: the timeline is the timestamp plus a shift, which changes where the
/// stream's clock jumps.
#[derive(Debug, Clone, Default)]
pub(super) struct Joint {
    /// The shift in force, nanoseconds; None before the first segment.
    shift: Option<i128>,
}

/// How a segment follows the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Joined {
    /// On the same clock: packets the track holds already are the same ones, sent again.
    Clock,
    /// On a clock of its own, placed after what is held.
    Anew,
}

impl Joint {
    /// The shift of a segment whose first timestamp is `first_ns`, after a stream held up to `end`, its host putting it at
    /// `at` where it says so. A hole of at most `hole_max` before it stays, a longer one closes.
    // spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
    pub(super) fn segment(&mut self, first_ns: i128, end: Option<Tick>, at: Option<Tick>, hole_max: i64) -> (i128, Joined) {
        let at_ns = at.map(|t| i128::from(t.0));
        let (Some(shift), Some(end)) = (self.shift, end.map(|t| i128::from(t.0))) else {
            let shift = at_ns.unwrap_or(0) - first_ns;
            self.shift = Some(shift);
            return (shift, Joined::Anew);
        };
        let hole_max = i128::from(hole_max);
        let goes_on = |shift: &i128| {
            let start = first_ns + shift;
            let sent_again = at_ns.is_some_and(|at| (start - at).abs() <= JOIN_NS);
            start <= end + hole_max && (start >= end - JOIN_NS || sent_again)
        };
        if let Some(same) = [shift, shift + WRAP_NS, shift - WRAP_NS].into_iter().find(goes_on) {
            self.shift = Some(same);
            return (same, Joined::Clock);
        }
        let start = at_ns.filter(|at| (end..=end + hole_max).contains(at)).unwrap_or(end);
        let shift = start - first_ns;
        self.shift = Some(shift);
        (shift, Joined::Anew)
    }

    /// The shift of a packet at `ns` inside a segment, of a stream shifted by `own` so far whose packet before it is at
    /// `last`: `own`, or where the clock jumped the shift another stream of the segment took at that jump, or one that puts
    /// it at `end`.
    // spirit-level: allow(C0033) exact_units stores no i128, and sums of nanosecond timestamps need 128 bits
    pub(super) fn packet(&mut self, ns: i128, own: i128, last: Tick, end: Tick) -> i128 {
        let last = i128::from(last.0);
        let goes_on = |shift: &i128| (ns + shift - last).abs() <= JUMP_NS;
        let newest = self.shift.unwrap_or(own);
        let known = [own, newest, own + WRAP_NS, own - WRAP_NS].into_iter().find(goes_on);
        let shift = known.unwrap_or(i128::from(end.0) - ns);
        if shift != own {
            self.shift = Some(shift);
        }
        shift
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i128 = 1_000_000_000;
    const HOLE: i64 = 2_000_000_000;

    fn tick(ns: i128) -> Tick {
        Tick(i64::try_from(ns).expect("a tick"))
    }

    /// A joint whose first segment began at 100 s of its clock, placed at 0 and held up to 10 s.
    fn begun() -> (Joint, Option<Tick>) {
        let mut j = Joint::default();
        assert_eq!(j.segment(100 * S, None, None, HOLE), (-100 * S, Joined::Anew));
        (j, Some(tick(10 * S)))
    }

    #[test]
    fn a_clock_that_goes_on_keeps_its_shift_over_a_small_hole_and_an_overlap() {
        let (mut j, end) = begun();
        for first in [110 * S, 111 * S, 109 * S + S / 2] {
            assert_eq!(j.segment(first, end, None, HOLE), (-100 * S, Joined::Clock));
        }
    }

    #[test]
    fn a_segment_sent_again_is_told_by_its_place() {
        let (mut j, end) = begun();
        assert_eq!(j.segment(104 * S, end, Some(tick(4 * S)), HOLE), (-100 * S, Joined::Clock));
        assert_eq!(j.segment(104 * S, end, None, HOLE), (10 * S - 104 * S, Joined::Anew));
    }

    #[test]
    fn a_jump_goes_on_after_what_is_held() {
        for at in [None, Some(tick(500 * S)), Some(tick(3 * S))] {
            let (mut j, end) = begun();
            assert_eq!(j.segment(7 * S, end, at, HOLE), (3 * S, Joined::Anew), "placed at {at:?}");
        }
        let (mut j, end) = begun();
        assert_eq!(j.segment(7 * S, end, Some(tick(11 * S)), HOLE), (4 * S, Joined::Anew), "a hole short enough stays");
    }

    #[test]
    fn a_wrap_is_the_same_clock() {
        let mut j = Joint::default();
        let first = WRAP_NS - 4 * S;
        j.segment(first, None, None, HOLE);
        assert_eq!(j.segment(0, Some(tick(4 * S)), None, HOLE), (4 * S, Joined::Clock));
    }

    #[test]
    fn both_streams_of_a_segment_take_one_shift_at_a_jump() {
        let (mut j, _) = begun();
        // the picture jumps back to 5 s of the clock at 12 s of the timeline; the sound follows 20 ms later
        let picture = j.packet(5 * S, -100 * S, tick(12 * S), tick(12 * S));
        assert_eq!(picture, 7 * S);
        assert_eq!(j.packet(5 * S + S / 50, -100 * S, tick(12 * S), tick(12 * S)), picture);
        assert_eq!(j.packet(6 * S, picture, tick(12 * S), tick(12 * S)), picture, "then the clock goes on");
    }
}
