//! The convention at its path: put, read, refused, and never lost to an older version.

use eventfull_core::{PathContentOwned, PathEditOwned, PathValueOwned, TrackId};
use eventfull_orientation::{
    AngleUnit, Axis, ConventionError, Direction, FIELD_BYTES_MAX, FormOwned, NAME_BYTES_MAX, ORIENTATIONS_MAX, OrientationOwned,
    SourceOwned, TrackOrientationsOwned, Turn, VERSION, WIRE_OF_CONVENTIONS, path_of,
};
use shrink_wrap::prelude::*;

const TRACK: TrackId = TrackId(0xa5);

fn wxyz() -> OrientationOwned {
    let c = SourceOwned::channel;
    OrientationOwned::of(FormOwned::Quaternion { w: c(0), x: c(1), y: c(2), z: c(3) })
}

fn value(of: &TrackOrientationsOwned) -> PathValueOwned {
    match of.put(TRACK, None).expect("allowed") {
        PathEditOwned::Put(put) => put.value,
        other => panic!("not a put: {other:?}"),
    }
}

/// `of` as a file could hold it, not checked.
fn stored(of: &TrackOrientationsOwned) -> PathValueOwned {
    let mut value = value(&TrackOrientationsOwned::one(wxyz()));
    if let PathContentOwned::Typed(item) = &mut value.content {
        item.value = of.to_ww_bytes_owned().expect("encodes");
    }
    value
}

#[test]
fn a_convention_reads_back_from_its_path() {
    assert_eq!(path_of(TRACK), "settings/orientation/00000000000000a5");
    let of = TrackOrientationsOwned {
        orientations: vec![
            OrientationOwned {
                name: "base".into(),
                frame: "odom".into(),
                mounting: Some(Turn::NONE),
                ..wxyz()
            },
            OrientationOwned { name: "arm".into(), direction: Direction::WorldToBody, ..wxyz() },
        ],
    };
    assert_eq!(TrackOrientationsOwned::read(&value(&of)), Ok(of));
}

#[test]
fn a_convention_states_the_oldest_wire_that_reads_it() {
    let PathContentOwned::Typed(item) = value(&TrackOrientationsOwned::one(wxyz())).content else {
        panic!("a typed value");
    };
    assert_eq!(item.ty.wire, Some(WIRE_OF_CONVENTIONS), "a build of w1.0 takes it");
    assert!(WIRE_OF_CONVENTIONS < VERSION, "{VERSION:?} only follows the core's");
}

/// A name for people, a way to break a convention, and why it is refused.
type Broken = (&'static str, fn(&mut OrientationOwned), ConventionError);

#[test]
fn what_no_reader_could_use_is_refused_at_the_edit_and_at_the_read() {
    let angles = |first, second, n| FormOwned::Angles {
        first,
        second,
        third: Axis::X,
        about: eventfull_orientation::About::Fixed,
        unit: None,
        values: (0..n).map(SourceOwned::channel).collect(),
    };
    let cases: [Broken; 6] = [
        ("a long name", |o| o.name = "n".repeat(NAME_BYTES_MAX + 1), ConventionError::Name),
        ("a name that misleads", |o| o.frame = "a\u{202e}b".into(), ConventionError::Name),
        (
            "a mounting not of length 1",
            |o| o.mounting = Some(Turn { w: 0.99, ..Turn::NONE }),
            ConventionError::Mounting,
        ),
        (
            "a mounting that is no number",
            |o| o.mounting = Some(Turn { x: f64::NAN, ..Turn::NONE }),
            ConventionError::Mounting,
        ),
        (
            "a matrix of 8",
            |o| o.form = FormOwned::Matrix { values: (0..8).map(SourceOwned::channel).collect() },
            ConventionError::Parts,
        ),
        (
            "a long path",
            |o| {
                o.form = FormOwned::Matrix {
                    values: vec![SourceOwned::field(&"a".repeat(FIELD_BYTES_MAX + 1)); 9],
                }
            },
            ConventionError::Field,
        ),
    ];
    let mut all: Vec<(&str, TrackOrientationsOwned, ConventionError)> = Vec::new();
    for (name, broken, why) in cases {
        let mut of = wxyz();
        broken(&mut of);
        all.push((name, TrackOrientationsOwned::one(of), why));
    }
    let of = |form| TrackOrientationsOwned::one(OrientationOwned::of(form));
    all.push(("one axis twice", of(angles(Axis::X, Axis::X, 3)), ConventionError::Axes));
    all.push(("two angles", of(angles(Axis::Z, Axis::Y, 2)), ConventionError::Parts));
    let deep = ["a"; 17].join(".");
    all.push((
        "a deep path",
        of(FormOwned::Matrix { values: vec![SourceOwned::field(&deep); 9] }),
        ConventionError::Field,
    ));
    all.push((
        "an empty name in a path",
        of(FormOwned::Matrix { values: vec![SourceOwned::field("a..b"); 9] }),
        ConventionError::Field,
    ));
    all.push(("none", TrackOrientationsOwned { orientations: Vec::new() }, ConventionError::Count));
    let many = (0..=ORIENTATIONS_MAX).map(|k| OrientationOwned { name: k.to_string(), ..wxyz() }).collect();
    all.push(("too many", TrackOrientationsOwned { orientations: many }, ConventionError::Count));
    all.push((
        "one name twice",
        TrackOrientationsOwned { orientations: vec![wxyz(), wxyz()] },
        ConventionError::Name,
    ));
    for (name, of, why) in all {
        assert_eq!(of.put(TRACK, None), Err(why.clone()), "{name}, at the edit");
        assert_eq!(TrackOrientationsOwned::read(&stored(&of)), Err(why), "{name}, at the read");
    }
}

#[test]
fn a_channel_the_series_lacks_is_refused() {
    let of = TrackOrientationsOwned::one(wxyz());
    assert_eq!(of.check_channels(|_| Some(4)), Ok(()));
    assert_eq!(of.check_channels(|_| Some(3)), Err(ConventionError::Channel));
    assert_eq!(of.check_channels(|_| None), Ok(()), "a track nobody knows here");
}

#[test]
fn its_own_track_named_as_another_and_one_not_there_are_refused() {
    let of = |track: TrackId| {
        let [w, x, y, z] = [0, 1, 2, 3].map(SourceOwned::channel);
        TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z: z.of(track) }))
    };
    assert_eq!(of(TRACK).put(TRACK, None), Err(ConventionError::Itself), "at the edit");
    assert_eq!(of(TRACK).check_tracks(TRACK, |_| true), Err(ConventionError::Itself), "at the read");
    let other = TrackId(TRACK.0 ^ 1);
    assert_eq!(of(other).check_tracks(TRACK, |t| t == other), Ok(()));
    assert_eq!(of(other).check_tracks(TRACK, |_| false), Err(ConventionError::NoTrack));
}

#[test]
fn a_part_of_a_newer_version_is_told_and_never_dropped() {
    let newer = |change: fn(&mut OrientationOwned)| {
        let mut of = wxyz();
        change(&mut of);
        TrackOrientationsOwned::one(of)
    };
    let all = [
        newer(|o| o.direction = Direction::Unknown(5)),
        newer(|o| o.form = FormOwned::Unknown(9)),
        newer(|o| {
            o.form = FormOwned::Angles {
                first: Axis::X,
                second: Axis::Y,
                third: Axis::Z,
                about: eventfull_orientation::About::Fixed,
                unit: Some(AngleUnit::Unknown(7)),
                values: (0..3).map(SourceOwned::channel).collect(),
            };
        }),
    ];
    for of in all {
        let held = stored(&of);
        let read = TrackOrientationsOwned::read(&held).expect("the rest of it reads");
        let first = read.orientations.first().expect("one");
        assert!(first.is_newer());
        assert_eq!(first.words(), "made by a newer version");
        assert_eq!(
            first.pose(&[1.0, 0.0, 0.0, 0.0], 1.0),
            Err(eventfull_orientation::Fault::Newer),
            "not drawn by guess"
        );
        let mine = TrackOrientationsOwned::one(wxyz());
        assert_eq!(mine.put(TRACK, Some(&held)), Err(ConventionError::Newer), "an edit leaves it");
        assert_eq!(TrackOrientationsOwned::remove(TRACK, Some(&held)), Err(ConventionError::Newer));
        assert_eq!(of.put(TRACK, None), Err(ConventionError::Newer), "nor is one put");
    }
}

#[test]
fn a_value_of_another_version_or_type_stays() {
    let mine = TrackOrientationsOwned::one(wxyz());
    let with = |change: fn(&mut ww_tape::TypedItemOwned)| {
        let mut held = value(&TrackOrientationsOwned::one(wxyz()));
        if let PathContentOwned::Typed(item) = &mut held.content {
            change(item);
        }
        held
    };
    let cases = [
        (with(|i| i.ty.wire = Some(VERSION.next_revision())), ConventionError::Newer),
        (with(|i| i.ty.wire = Some(VERSION.next_line())), ConventionError::Newer),
        (with(|i| i.ty.wire = None), ConventionError::Newer),
        (with(|i| i.ty.path = "Turn".into()), ConventionError::OtherType),
        (with(|i| i.ty.krate.crate_id = "other".into()), ConventionError::OtherType),
    ];
    for (held, why) in cases {
        assert_eq!(TrackOrientationsOwned::read(&held), Err(why.clone()));
        assert_eq!(mine.put(TRACK, Some(&held)), Err(why));
    }
    let cut = with(|i| i.value = vec![0xff; 3]);
    assert!(matches!(TrackOrientationsOwned::read(&cut), Err(ConventionError::Malformed(_))));
    assert!(mine.put(TRACK, Some(&cut)).is_ok(), "one nobody reads may be replaced");
    assert_eq!(TrackOrientationsOwned::remove(TRACK, None), Ok(None));
}
