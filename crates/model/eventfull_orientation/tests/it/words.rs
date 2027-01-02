//! A convention in words.

use eventfull_core::TrackId;
use eventfull_orientation::{About, AngleOrder, AngleUnit, Axis, AxisDirection, Direction, FormOwned, OrientationOwned, SourceOwned, Turn};

fn quaternion(at: [SourceOwned; 4]) -> OrientationOwned {
    let [w, x, y, z] = at;
    OrientationOwned::of(FormOwned::Quaternion { w, x, y, z })
}

#[test]
fn the_order_follows_from_where_the_parts_lie() {
    let words = |at: [SourceOwned; 4]| quaternion(at).words();
    assert_eq!(words([0, 1, 2, 3].map(SourceOwned::channel)), "wxyz, body to world, Z up");
    assert_eq!(words([3, 0, 1, 2].map(SourceOwned::channel)), "xyzw, body to world, Z up");
    assert_eq!(words(["q.3", "q.0", "q.1", "q.2"].map(SourceOwned::field)), "xyzw, body to world, Z up");
    assert_eq!(
        words(["q.w", "q.x", "q.y", "q.z"].map(SourceOwned::field)),
        "quaternion by names, body to world, Z up"
    );
    let apart = [1, 2, 3, 4].map(|t| SourceOwned::channel(0).of(TrackId(t)));
    assert_eq!(words(apart), "quaternion by names, body to world, Z up", "a track each");
}

#[test]
fn the_rest_of_the_convention_is_told() {
    let channels = |n| (0..n).map(SourceOwned::channel).collect::<Vec<_>>();
    let angles = FormOwned::Angles {
        first: Axis::Z,
        second: Axis::Y,
        third: Axis::X,
        about: About::Turning,
        unit: Some(AngleUnit::Degrees),
        values: channels(3),
    };
    let of = OrientationOwned {
        frame: "odom".into(),
        direction: Direction::WorldToBody,
        up: AxisDirection::MinusZ,
        mounting: Some(Turn { w: 0.0, x: 1.0, y: 0.0, z: 0.0 }),
        ..OrientationOwned::of(angles)
    };
    assert_eq!(
        of.words(),
        "angles ZYX about turning axes in degrees, world to body, Z down, in odom, sensor's X to the nose, its -Z to the top"
    );
    let matrix = |order: [u32; 9]| FormOwned::Matrix { values: order.map(SourceOwned::channel).to_vec() }.words();
    assert_eq!(matrix([0, 1, 2, 3, 4, 5, 6, 7, 8]), "matrix by rows");
    assert_eq!(matrix([1, 4, 7, 2, 5, 8, 3, 6, 9]), "matrix by columns");
}

#[test]
fn a_turn_is_told_by_its_angles() {
    let words = |angles: [f64; 3]| Turn::of_angles(AngleOrder::ROLL_PITCH_YAW, angles.map(f64::to_radians)).words();
    assert_eq!(words([10.0, -5.04, 30.0]), "roll 10.0\u{b0}, pitch \u{2212}5.0\u{b0}, yaw 30.0\u{b0}");
    assert_eq!(words([0.0, 0.0, -0.01]), "roll 0.0\u{b0}, pitch 0.0\u{b0}, yaw 0.0\u{b0}", "no minus before a zero");
    assert_eq!(
        words([-180.0, 0.0, 0.0]),
        "roll 180.0\u{b0}, pitch 0.0\u{b0}, yaw 0.0\u{b0}",
        "nor before a half turn"
    );
    assert_eq!(
        words([20.0, 90.0, 50.0]),
        "roll 0.0\u{b0}, pitch 90.0\u{b0}, yaw 30.0\u{b0}",
        "straight down, one turn is left"
    );
}

#[test]
fn a_mounting_a_little_off_right_angles_is_not_told_as_straight() {
    let [w, x, y, z] = [0, 1, 2, 3].map(SourceOwned::channel);
    let words = |degrees: f64| {
        let mounting = Some(Turn::about(Axis::Z, degrees.to_radians()));
        OrientationOwned {
            mounting,
            ..OrientationOwned::of(FormOwned::Quaternion { w: w.clone(), x: x.clone(), y: y.clone(), z: z.clone() })
        }
        .words()
    };
    assert_eq!(words(2.0), "wxyz, body to world, Z up, sensor turned by 2.0\u{b0}");
    assert_eq!(words(0.01), "wxyz, body to world, Z up, sensor straight");
}
