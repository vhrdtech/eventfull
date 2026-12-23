//! The stretches of a lane no run recorded (TL-277): before the first run, between two runs and after the last
//! stopped one, never past the start of a run being written.

use eventfull_time::{Tick, TickSpan};
use eventfull_view::absence::Absence;
use eventfull_view::unrecorded::{Recorded, UnrecordedMark, spans, up_to};

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn spans_of<const N: usize>(mut recorded: [Recorded; N], within: TickSpan) -> Vec<TickSpan> {
    let mut out = vec![span(-1, 0)];
    spans(&mut recorded, within, &mut out);
    out
}

fn closed(from: i64, to: i64) -> Recorded {
    Recorded { from: Tick(from), to: Some(Tick(to)) }
}

#[test]
fn the_ticks_before_between_and_after_stopped_runs_are_not_recorded() {
    let recorded = [closed(10, 20), closed(40, 50)];
    assert_eq!(spans_of(recorded, span(0, 100)), [span(0, 10), span(20, 40), span(50, 100)]);
}

#[test]
fn a_run_being_written_records_on_past_its_start() {
    let recorded = [closed(10, 20), Recorded { from: Tick(40), to: None }];
    assert_eq!(spans_of(recorded, span(0, 100)), [span(0, 10), span(20, 40)]);
}

#[test]
fn overlapping_runs_in_any_order_leave_only_what_none_holds() {
    let recorded = [closed(30, 60), closed(10, 40), closed(55, 58)];
    assert_eq!(spans_of(recorded, span(0, 70)), [span(0, 10), span(60, 70)]);
}

#[test]
fn runs_reaching_past_the_stretch_leave_nothing_outside_it() {
    let recorded = [closed(i64::MIN, 20), closed(80, 200)];
    assert_eq!(spans_of(recorded, span(0, 100)), [span(20, 80)]);
    assert_eq!(spans_of([closed(i64::MIN, i64::MAX)], span(0, 100)), []);
}

#[test]
fn abutting_runs_leave_no_stretch_between_them() {
    assert_eq!(spans_of([closed(0, 50), closed(50, 100)], span(0, 100)), []);
}

#[test]
fn a_stretch_on_another_clock_moves_with_it_and_keeps_its_open_ends() {
    let later = |t: Tick| Tick(t.0 + 1_000);
    assert_eq!(closed(10, 20).placed(later), closed(1_010, 1_020));
    assert_eq!(closed(i64::MIN, 20).placed(later), closed(i64::MIN, 1_020), "no first tick stays none");
    let written = Recorded { from: Tick(40), to: None };
    assert_eq!(written.placed(later), Recorded { from: Tick(1_040), to: None }, "a run being written has no end");
}

#[test]
fn marks_end_at_now_and_none_start_past_it() {
    let mark = |a: i64, b: i64| UnrecordedMark {
        along: (a as f64, b as f64),
        span: span(a, b),
        absence: Absence::NotRecording,
    };
    let marks = [mark(0, 10), mark(20, i64::MAX), mark(60, 70)];
    let held: Vec<UnrecordedMark> = up_to(&marks, Some((Tick(50), 50.0))).collect();
    assert_eq!(held, [mark(0, 10), mark(20, 50)], "the open mark ends at now, the one past now is gone");
    assert_eq!(up_to(&marks, None).count(), 3, "without a now every mark stays");
}
