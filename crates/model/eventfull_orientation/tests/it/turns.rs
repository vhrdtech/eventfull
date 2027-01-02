//! Each convention against values worked out by hand, and against matrices multiplied out here as a second way.

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};

use eventfull_orientation::{
    About, AngleOrder, AngleUnit, Axis, AxisDirection, Direction, Fault, FormOwned, Off, OrientationOwned, SourceOwned, Turn,
};
use proptest::prelude::*;

type Matrix = [[f64; 3]; 3];

const H: f64 = FRAC_1_SQRT_2;
const NOSE: [f64; 3] = [1.0, 0.0, 0.0];
const LEFT: [f64; 3] = [0.0, 1.0, 0.0];
const TOP: [f64; 3] = [0.0, 0.0, 1.0];

fn channels(n: u32) -> Vec<SourceOwned> {
    (0..n).map(SourceOwned::channel).collect()
}

fn quaternion() -> OrientationOwned {
    let c = SourceOwned::channel;
    OrientationOwned::of(FormOwned::Quaternion { w: c(0), x: c(1), y: c(2), z: c(3) })
}

fn matrix() -> OrientationOwned {
    OrientationOwned::of(FormOwned::Matrix { values: channels(9) })
}

fn angles(order: AngleOrder, unit: Option<AngleUnit>) -> OrientationOwned {
    let [first, second, third] = order.axes;
    OrientationOwned::of(FormOwned::Angles {
        first,
        second,
        third,
        about: order.about,
        unit,
        values: channels(3),
    })
}

/// The matrix by rows of a turn by `a` about `axis`, written out from the textbook.
fn about(axis: Axis, a: f64) -> Matrix {
    let (s, c) = a.sin_cos();
    match axis {
        Axis::X => [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
        Axis::Y => [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        _ => [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
    }
}

fn times(a: Matrix, b: Matrix) -> Matrix {
    let columns = transposed(b);
    a.map(|row| columns.map(|column| row.iter().zip(column).map(|(x, y)| x * y).sum()))
}

fn transposed([[a, b, c], [d, e, f], [g, h, i]]: Matrix) -> Matrix {
    [[a, d, g], [b, e, h], [c, f, i]]
}

/// The matrix by rows of `turn`: its columns are the axes it turns.
fn of_turn(turn: Turn) -> Matrix {
    transposed([NOSE, LEFT, TOP].map(|axis| turn.turned(axis)))
}

fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
}

fn near_matrix(a: Matrix, b: Matrix) -> bool {
    near(a.as_flattened(), b.as_flattened())
}

fn pose(of: &OrientationOwned, values: &[f64]) -> Turn {
    let pose = of.pose(values, 1.0).expect("an orientation");
    assert_eq!(pose.off, None, "nothing is off");
    pose.turn
}

#[test]
fn a_quarter_turn_left_by_hand() {
    // about Z by 90 degrees: the nose points where the left side was
    let turn = pose(&quaternion(), &[H, 0.0, 0.0, H]);
    assert!(near(&turn.turned(NOSE), &LEFT));
    assert!(near(&turn.turned(LEFT), &[-1.0, 0.0, 0.0]));
    assert!(near(&turn.turned(TOP), &TOP));
    let back = OrientationOwned { direction: Direction::WorldToBody, ..quaternion() };
    assert!(near(&pose(&back, &[H, 0.0, 0.0, H]).turned(NOSE), &[0.0, -1.0, 0.0]), "every turn runs backwards");
}

#[test]
fn roll_pitch_and_yaw_by_hand() {
    let rpy = angles(AngleOrder::ROLL_PITCH_YAW, Some(AngleUnit::Degrees));
    let turned = |values: [f64; 3], axis| pose(&rpy, &values).turned(axis);
    assert!(near(&turned([90.0, 0.0, 0.0], LEFT), &TOP), "a roll lifts the left side");
    assert!(near(&turned([0.0, 90.0, 0.0], NOSE), &[0.0, 0.0, -1.0]), "a pitch lowers the nose");
    assert!(near(&turned([0.0, 0.0, 90.0], NOSE), &LEFT), "a yaw turns it left");
    // rolled first, then yawed: the left side that went up stays up
    assert!(near(&turned([90.0, 0.0, 90.0], LEFT), &TOP));
}

#[test]
fn every_order_of_angles_agrees_with_its_matrices() {
    let by = [0.3, -1.1, 2.0];
    for axes in AngleOrder::AXES {
        let [a, b, c] = axes;
        assert!(a != b && b != c, "{axes:?}");
        let [ma, mb, mc] = [about(a, by[0]), about(b, by[1]), about(c, by[2])];
        for (about, want) in [(About::Turning, times(times(ma, mb), mc)), (About::Fixed, times(times(mc, mb), ma))] {
            let turn = pose(&angles(AngleOrder { axes, about }, None), &by);
            assert!(near_matrix(of_turn(turn), want), "{axes:?} {about:?}");
        }
    }
    let distinct: std::collections::BTreeSet<String> = AngleOrder::AXES.iter().map(|a| format!("{a:?}")).collect();
    assert_eq!(distinct.len(), 12);
}

#[test]
fn a_unit_of_the_form_wins_over_the_track_s() {
    let turns = angles(AngleOrder::ROLL_PITCH_YAW, Some(AngleUnit::Turns));
    let of = |o: &OrientationOwned, v: f64, per: f64| o.pose(&[0.0, 0.0, v], per).expect("a turn").turn.turned(NOSE);
    assert!(near(&of(&turns, 0.25, 1.0), &LEFT));
    let tracks = angles(AngleOrder::ROLL_PITCH_YAW, None);
    assert!(near(&of(&tracks, 90.0, PI / 180.0), &LEFT), "the unit the track states");
}

#[test]
fn a_matrix_by_rows_and_by_columns() {
    let m = times(about(Axis::Z, 0.7), about(Axis::X, -2.9));
    assert!(near_matrix(of_turn(pose(&matrix(), m.as_flattened())), m));
    let columns = OrientationOwned::of(FormOwned::Matrix {
        values: [0, 3, 6, 1, 4, 7, 2, 5, 8].map(SourceOwned::channel).to_vec(),
    });
    let stored = transposed(m);
    let read: Vec<f64> = columns
        .form
        .sources()
        .iter()
        .map(|s| match s.at {
            eventfull_orientation::PartAtOwned::Channel(c) => stored.as_flattened().get(c as usize).copied().unwrap_or(f64::NAN),
            _ => f64::NAN,
        })
        .collect();
    assert!(near_matrix(of_turn(pose(&columns, &read)), m));
}

#[test]
fn half_turns_keep_their_digits() {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let m = about(axis, PI);
        assert!(near_matrix(of_turn(pose(&matrix(), m.as_flattened())), m), "{axis:?}");
    }
}

#[test]
fn each_axis_that_points_up_is_drawn_up() {
    for (up, axis) in [
        (AxisDirection::PlusX, NOSE),
        (AxisDirection::MinusX, [-1.0, 0.0, 0.0]),
        (AxisDirection::PlusY, LEFT),
        (AxisDirection::MinusY, [0.0, -1.0, 0.0]),
        (AxisDirection::PlusZ, TOP),
        (AxisDirection::MinusZ, [0.0, 0.0, -1.0]),
    ] {
        assert!(near(&Turn::upright(up).turned(axis), &TOP), "{up:?}");
        assert!((Turn::upright(up).length() - 1.0).abs() < 1e-12);
    }
}

#[test]
fn an_aircraft_at_rest_stands_upright() {
    // both the world and the thing have Z down: no turn is level flight
    let aircraft = OrientationOwned {
        up: AxisDirection::MinusZ,
        mounting: Some(Turn { w: 0.0, x: 1.0, y: 0.0, z: 0.0 }),
        ..quaternion()
    };
    let level = pose(&aircraft, &[1.0, 0.0, 0.0, 0.0]);
    assert!(near(&level.turned(NOSE), &NOSE) && near(&level.turned(TOP), &TOP));
    // a positive yaw turns right there, a positive pitch lifts the nose
    assert!(near(&pose(&aircraft, &[H, 0.0, 0.0, H]).turned(NOSE), &[0.0, -1.0, 0.0]));
    assert!(near(&pose(&aircraft, &[H, 0.0, H, 0.0]).turned(NOSE), &TOP));
    let only_world = OrientationOwned { mounting: None, ..aircraft };
    assert!(near(&pose(&only_world, &[1.0, 0.0, 0.0, 0.0]).turned(TOP), &[0.0, 0.0, -1.0]), "upside down");
}

#[test]
fn a_mounting_turns_the_sensor_s_axes_to_the_thing_s() {
    // the sensor's Y points to the nose: a quarter turn right takes it there
    let mounted = OrientationOwned {
        mounting: Some(Turn { w: H, x: 0.0, y: 0.0, z: -H }),
        ..quaternion()
    };
    // the sensor turned by 90 degrees about its X, which points to the thing's right side
    let turn = pose(&mounted, &[H, H, 0.0, 0.0]);
    // its Y, the nose, went to the world's Z
    assert!(near(&turn.turned(NOSE), &TOP));
}

#[test]
fn the_right_angled_mountings_are_24_apart() {
    let all = Turn::right_angled();
    assert_eq!(all[0], Turn::NONE);
    for (k, a) in all.iter().enumerate() {
        assert!((a.length() - 1.0).abs() < 1e-12);
        let whole = of_turn(*a).as_flattened().iter().all(|v| near(&[v.abs()], &[0.0]) || near(&[v.abs()], &[1.0]));
        assert!(whole, "{k} is at right angles");
        for b in all.iter().skip(k + 1) {
            assert!(a.angle_to(*b) > 1.0, "{k}: no two are the same");
        }
    }
}

#[test]
fn a_length_that_is_off_is_told_and_drawn_normalised() {
    let of = |values: &[f64]| quaternion().pose(values, 1.0);
    let off = of(&[0.5, 0.0, 0.0, 0.5]).expect("still drawn");
    assert!(near(&off.turn.turned(NOSE), &LEFT));
    assert!(matches!(off.off, Some(Off::Length(l)) if (l - H).abs() < 1e-12));
    assert_eq!(off.off.map(|o| o.to_string()).as_deref(), Some("length 0.71, not a rotation"));
    assert_eq!(of(&[1.009, 0.0, 0.0, 0.0]).map(|p| p.off), Ok(None), "within 1%");
    assert!(of(&[1.011, 0.0, 0.0, 0.0]).is_ok_and(|p| p.off.is_some()));
    assert!(of(&[0.989, 0.0, 0.0, 0.0]).is_ok_and(|p| p.off.is_some()));
}

#[test]
fn numbers_that_are_no_turn_give_no_pose() {
    let of = |values: &[f64]| quaternion().pose(values, 1.0).map(|p| p.turn);
    assert_eq!(of(&[0.0; 4]), Err(Fault::Zero));
    assert_eq!(of(&[f64::from_bits(1), 0.0, 0.0, 0.0]), Err(Fault::Zero), "too short to have a direction");
    assert_eq!(of(&[1.0, f64::NAN, 0.0, 0.0]), Err(Fault::NotFinite));
    assert_eq!(of(&[f64::INFINITY, 0.0, 0.0, 0.0]), Err(Fault::NotFinite));
    assert_eq!(of(&[1.0, 0.0, 0.0]), Err(Fault::Count));
    let rpy = angles(AngleOrder::ROLL_PITCH_YAW, Some(AngleUnit::Turns));
    assert_eq!(
        rpy.pose(&[f64::MAX, 0.0, 0.0], 1.0).map(|p| p.turn),
        Err(Fault::NotFinite),
        "an angle past every number"
    );
    let m = |rows: Matrix| matrix().pose(rows.as_flattened(), 1.0).map(|p| p.turn);
    assert_eq!(m([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]), Err(Fault::Mirrored));
    assert_eq!(m([[1.0, 1.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]]), Err(Fault::Zero), "two axes are one");
    assert_eq!(m([[0.0; 3]; 3]), Err(Fault::Zero));
}

#[test]
fn a_matrix_that_is_off_is_told() {
    let of = |rows: Matrix| matrix().pose(rows.as_flattened(), 1.0).expect("still drawn");
    let long = of([[1.5, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    assert_eq!(long.off, Some(Off::Length(1.5)));
    let (s, c) = 0.1_f64.sin_cos();
    let skewed = of([[1.0, s, 0.0], [0.0, c, 0.0], [0.0, 0.0, 1.0]]);
    assert!(matches!(skewed.off, Some(Off::Skewed(by)) if (by - 0.1).abs() < 1e-9));
    for turn in [long.turn, skewed.turn] {
        assert!((turn.length() - 1.0).abs() < 1e-12);
        assert!(near(&turn.turned(NOSE), &NOSE), "the nose is kept");
    }
}

#[test]
fn a_sign_change_between_two_samples_is_no_turn() {
    let a = Turn::about(Axis::Z, 0.2);
    let b = Turn::about(Axis::Z, 0.4);
    let minus = Turn { w: -b.w, x: -b.x, y: -b.y, z: -b.z };
    for to in [b, minus] {
        let half = a.between(to, 0.5);
        assert!(half.angle_to(Turn::about(Axis::Z, 0.3)) < 1e-9, "halfway, never the long way round");
    }
    let quarter = Turn::NONE.between(Turn::about(Axis::X, FRAC_PI_2), 0.25);
    assert!(quarter.angle_to(Turn::about(Axis::X, FRAC_PI_2 / 4.0)) < 1e-9, "at an even speed");
}

fn turn() -> impl Strategy<Value = Turn> {
    [-1.0..1.0_f64, -1.0..1.0, -1.0..1.0, -1.0..1.0]
        .prop_filter_map("a length", |[w, x, y, z]| quaternion().pose(&[w, x, y, z], 1.0).ok().map(|p| p.turn))
}

proptest! {
    #[test]
    fn a_turn_comes_back_through_its_matrix(t in turn()) {
        let back = pose(&matrix(), of_turn(t).as_flattened());
        prop_assert!(back.angle_to(t) < 1e-7);
        prop_assert!(t.after(t.back()).angle_to(Turn::NONE) < 1e-7);
    }

    #[test]
    fn one_turn_after_another_is_the_product_of_their_matrices(a in turn(), b in turn()) {
        prop_assert!(near_matrix(of_turn(a.after(b)), times(of_turn(a), of_turn(b))));
    }

    #[test]
    fn between_two_turns_lies_the_shorter_way(a in turn(), b in turn(), share in 0.0..=1.0_f64) {
        let at = a.between(b, share);
        prop_assert!((at.length() - 1.0).abs() < 1e-9);
        prop_assert!((a.angle_to(at) - share * a.angle_to(b)).abs() < 1e-6);
    }
}

proptest! {
    #[test]
    fn roll_pitch_and_yaw_make_the_turn_again(angles in prop::array::uniform3(-PI..PI)) {
        let turn = Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, angles);
        let again = Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, turn.roll_pitch_yaw());
        prop_assert!(turn.angle_to(again) < 1e-5, "{} off", turn.angle_to(again));
    }
}

#[test]
fn straight_up_and_down_read_as_pitch_and_yaw() {
    for pitch in [FRAC_PI_2, -FRAC_PI_2] {
        let turn = Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, [0.3, pitch, 1.2]);
        let [roll, got, yaw] = turn.roll_pitch_yaw();
        assert_eq!(roll, 0.0);
        assert!((got - pitch).abs() < 1e-6, "{got}");
        assert!(turn.angle_to(Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, [roll, got, yaw])) < 1e-6);
    }
}

#[test]
fn a_direction_lies_along_an_axis_or_between_them() {
    for mounting in Turn::right_angled() {
        assert!(AxisDirection::along(mounting.turned(NOSE)).is_some(), "{mounting:?}");
    }
    assert_eq!(AxisDirection::along(NOSE.map(|v| -v)), Some(AxisDirection::MinusX));
    let off = |degrees: f64| AxisDirection::along(Turn::about(Axis::Z, degrees.to_radians()).turned(LEFT));
    assert_eq!(off(0.04), Some(AxisDirection::PlusY));
    assert_eq!(off(0.06), None);
}
