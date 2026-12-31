//! What names and units say by themselves, and what they never do.

use eventfull_orientation::{FormOwned, NamedPart, SourceOwned, recognise};

fn parts(names: &[&str], is_angle: bool) -> Vec<NamedPart> {
    let named = |(k, name): (u32, &&str)| NamedPart {
        name: (*name).to_owned(),
        source: SourceOwned::channel(k),
        is_angle,
    };
    (0..).zip(names).map(named).collect()
}

/// The channels of the one orientation `names` say, in the order of its form.
fn channels(names: &[&str], is_angle: bool) -> Option<Vec<SourceOwned>> {
    let found = recognise(&parts(names, is_angle));
    let [only] = found.as_slice() else { return None };
    assert_eq!(only.name, "", "the only one has no name");
    Some(only.form.sources().into_iter().cloned().collect())
}

fn of(channels: &[u32]) -> Vec<SourceOwned> {
    channels.iter().copied().map(SourceOwned::channel).collect()
}

#[test]
fn the_names_of_a_quaternion_say_its_order() {
    assert_eq!(channels(&["w", "x", "y", "z"], false), Some(of(&[0, 1, 2, 3])));
    assert_eq!(channels(&["x", "y", "z", "w"], false), Some(of(&[3, 0, 1, 2])));
    assert_eq!(channels(&["q.X", "q.Y", "q.Z", "q.W"], false), Some(of(&[3, 0, 1, 2])));
    assert_eq!(channels(&["i", "j", "k", "real"], false), Some(of(&[3, 0, 1, 2])));
}

#[test]
fn roll_pitch_and_yaw_need_a_unit_of_angle() {
    assert_eq!(channels(&["yaw", "pitch", "roll"], true), Some(of(&[2, 1, 0])));
    assert_eq!(channels(&["yaw", "pitch", "roll"], false), None);
    let found = recognise(&parts(&["roll", "pitch", "yaw"], true));
    assert!(matches!(found.first().map(|o| &o.form), Some(FormOwned::Angles { unit: None, .. })));
}

#[test]
fn numbers_without_the_names_are_never_one() {
    for names in [
        &["", "", "", ""][..],
        &["a", "b", "c", "d"],
        &["0", "1", "2", "3"],
        &["x", "y", "z"],
        &["w", "x", "y"],
        &[],
    ] {
        assert_eq!(recognise(&parts(names, true)), [], "{names:?}");
    }
    assert_eq!(recognise(&parts(&["w", "w", "x", "y", "z"], false)), [], "two of one name");
    assert_eq!(recognise(&parts(&["a.w", "b.x", "a.y", "a.z"], false)), [], "not side by side");
}

#[test]
fn a_struct_may_hold_several_named_by_where_they_stand() {
    let fields = ["t", "base.w", "base.x", "base.y", "base.z", "arm.x", "arm.y", "arm.z", "arm.w"];
    let found = recognise(&parts(&fields, false));
    let names: Vec<&str> = found.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["base", "arm"]);
}
