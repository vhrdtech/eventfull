//! A lane's colour (TL-161): a hue of the palette by the lane's key, distinct within a group, the axis convention, a
//! person's choice over it.

use std::collections::BTreeSet;

use eventfull_core::{ColourFamily, ColourHint, ProjectId, TrackHints, TrackId};
use eventfull_store::LaneTrack;
use eventfull_view::colour::{Axis, CUSTOM_STEPS, FAULT_HUES, HUES, LaneColour, LaneHue, PALETTE, axes_of, hint_of, lane_colours};
use eventfull_view::lanes::TrackInfo;
use eventfull_view::{LaneDef, LayoutOwned};
use shrink_wrap::prelude::*;

/// The same key gives the same hue, whatever else is asked before or after; keys spread over every general hue.
#[test]
fn the_same_key_gives_the_same_hue() {
    let left = ColourHint::named(ColourFamily::Sensors, "front_left");
    let first = LaneColour::of_hint(left);
    for name in ["front_right", "side_left", "a", "", "front_left"] {
        let _ = LaneColour::of_hint(ColourHint::named(ColourFamily::Sensors, name));
    }
    assert_eq!(LaneColour::of_hint(left), first);
    assert_eq!(
        LaneColour::of_hint(ColourHint::named(ColourFamily::Sensors, "front_left")),
        first,
        "a new hint, the same key"
    );
    for family in ColourFamily::ALL {
        let hues: BTreeSet<_> = (0..256)
            .map(|k| LaneColour::of_hint(ColourHint::named(family, &format!("ch{k}"))).index().expect("an entry"))
            .collect();
        let want = if family == ColourFamily::Faults { FAULT_HUES } else { HUES };
        assert_eq!(hues.len(), usize::from(want), "{family:?}: keys spread over every hue it may take");
    }
}

/// Fault lanes take the warm and red fault hues alone, every other family never one of them; a family's own hues
/// come first in its order.
#[test]
fn faults_keep_their_hues_and_families_order_the_pick() {
    for k in 0..64 {
        let key = format!("k{k}");
        for family in ColourFamily::ALL {
            let i = LaneColour::of_hint(ColourHint::named(family, &key)).index().expect("an entry");
            assert_eq!(i >= usize::from(HUES), family == ColourFamily::Faults, "{family:?} {key}: entry {i}");
        }
    }
    // four motion lanes in one group whose key's place is the first: motion's own hues, blue, sky, violet and teal
    let first = (0..200)
        .map(|k| format!("k{k}"))
        .find(|k| ColourHint::key_of(k).is_multiple_of(u32::from(HUES)))
        .expect("a key");
    let tracks: Vec<TrackInfo> = (0..4).map(|i| hinted(i, &format!("m.t{i}"), ColourFamily::Motion, &first)).collect();
    let got: Vec<Option<usize>> = hues(&tracks, &LayoutOwned::new("x")).into_iter().map(|(_, h)| h).collect();
    assert_eq!(got, [Some(0), Some(5), Some(9), Some(7)]);
}

/// A lane of several channels gives each a hue of its own, the next entries of its part of the palette.
#[test]
fn channels_take_distinct_hues() {
    let base = LaneColour::palette(10);
    let got: Vec<Option<usize>> = (0..4).map(|c| base.channel(c).index()).collect();
    assert_eq!(got, [Some(10), Some(11), Some(0), Some(1)], "wrapping inside the general hues");
    let fault = LaneColour::palette(HUES + 2);
    let got: Vec<Option<usize>> = (0..3).map(|c| fault.channel(c).index()).collect();
    assert_eq!(got, [Some(14), Some(12), Some(13)], "a fault lane's channels stay fault hues");
    let distinct: BTreeSet<_> = (0..usize::from(HUES)).map(|c| LaneColour::palette(3).channel(c).index()).collect();
    assert_eq!(distinct.len(), usize::from(HUES), "never two channels of one hue while hues remain");
    assert_eq!(LaneColour::rgb(1, 2, 3).custom_rgb(), Some([1, 2, 3]));
    // an entry saved past the last counts modulo the palette
    assert_eq!(LaneColour::Palette { index: PALETTE + 1 }.index(), Some(1));
}

/// The person's choice wins over the hint; none takes the hint again.
#[test]
fn a_choice_wins_over_the_hint() {
    let hint = ColourHint::named(ColourFamily::States, "mode");
    let chosen = LaneColour::rgb(0xaa, 0xbb, 0xcc);
    assert_eq!(LaneColour::of_lane(Some(hint), Some(chosen)), Some(chosen));
    assert_eq!(LaneColour::of_lane(Some(hint), None), Some(LaneColour::of_hint(hint)), "reset: the hint again");
    assert_eq!(LaneColour::of_lane(None, None), None);
    assert_eq!(LaneColour::of_lane(None, Some(chosen)), Some(chosen));
    assert_eq!(LaneColour::of_lane(Some(hint), Some(LaneColour::Unknown(7))), Some(LaneColour::of_hint(hint)));
    assert_eq!(LaneColour::of_hint(hint.with_hue(4)), LaneColour::palette(4), "an explicit entry");
}

/// [LaneDef] as wire w3.0 saved it, before [LaneDef::colour].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefBefore {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: eventfull_view::series::Channels,
    glyph: eventfull_view::events::GroupGlyph,
    range: eventfull_view::series::RangeRule,
    scale: eventfull_view::events::CountScale,
    values: eventfull_view::series::ValueScale,
    look: eventfull_view::packets::LaneLook,
    rows: eventfull_view::packets::RowRule,
    time: eventfull_view::events::ItemTime,
    down_px: Option<u16>,
    digits: Option<u8>,
    digits_from: eventfull_view::series::DigitsFrom,
    cursor_readout: eventfull_view::series::CursorReadout,
    width: eventfull_view::series::NumberWidth,
}

/// A lane saved before its colour reads with none; a colour set is saved and read back, and a reader of w3.0 leaves
/// it out; a layout keeps it through a round trip.
#[test]
fn a_lanes_colour_is_saved_and_restored() {
    let mut def = LaneDef::new(TrackId(4));
    def.pinned = true;
    def.down_px = Some(140);
    let before = LaneDefBefore {
        track: def.track,
        across_px: def.across_px,
        hidden: def.hidden,
        pinned: def.pinned,
        detach: def.detach,
        channels: def.channels,
        glyph: def.glyph,
        range: def.range,
        scale: def.scale,
        values: def.values,
        look: def.look,
        rows: def.rows,
        time: def.time,
        down_px: def.down_px,
        digits: def.digits,
        digits_from: def.digits_from,
        cursor_readout: def.cursor_readout,
        width: def.width,
    };
    let read = LaneDef::from_ww_bytes_owned(&before.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(read, def, "no colour: the hint's");
    for colour in [LaneColour::palette(3), LaneColour::rgb(0x3a, 0x7b, 0xd5)] {
        let set = LaneDef { colour: Some(colour), ..def };
        let bytes = set.to_ww_bytes_owned().expect("encodes");
        assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), set);
        assert_eq!(LaneDefBefore::from_ww_bytes_owned(&bytes).expect("reads"), before, "the colour left out");
    }
    let mut layout = LayoutOwned::new("colours");
    layout.lane_mut(TrackId(9)).colour = Some(LaneColour::rgb(1, 2, 3));
    let back = LayoutOwned::from_ww_bytes_owned(&layout.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(back.lane(TrackId(9)).and_then(|d| d.colour), Some(LaneColour::rgb(1, 2, 3)));
}

/// A custom colour varies its lightness per channel (Q170): a dark colour's further channels step toward white, a
/// light one's toward black, each further than the one before, the first channel the colour itself; the same after
/// [CUSTOM_STEPS] channels.
#[test]
fn a_custom_colours_channels_step_in_lightness() {
    let luma = |c: LaneColour| {
        let [r, g, b] = c.custom_rgb().expect("custom");
        2 * u32::from(r) + 5 * u32::from(g) + u32::from(b)
    };
    for (own, lighter) in [
        (LaneColour::rgb(0x1a, 0x3a, 0x80), true),
        (LaneColour::rgb(0xf0, 0xd0, 0x60), false),
    ] {
        assert_eq!(own.channel(0), own, "the first channel is the colour chosen");
        let l: Vec<u32> = (0..usize::from(CUSTOM_STEPS)).map(|k| luma(own.channel(k))).collect();
        let steps = l.windows(2).all(|w| matches!(w, [a, b] if if lighter { a < b } else { a > b }));
        assert!(steps, "each channel {} than the last: {l:?}", if lighter { "lighter" } else { "darker" });
        let apart = l.windows(2).all(|w| matches!(w, [a, b] if a.abs_diff(*b) >= 8 * 20));
        assert!(apart, "apart by at least 20 of luma: {l:?}");
        assert_eq!(own.channel(usize::from(CUSTOM_STEPS)), own, "wraps after its steps");
    }
    let white = LaneColour::rgb(255, 255, 255);
    assert_eq!(
        white.channel(3).custom_rgb().map(|[r, _, _]| r),
        Some(87),
        "three steps of 22 % toward black: 255 - 255 * 66 / 100"
    );
}

/// Track `id` at the dotted `path`, hinted `family` and the channel `key`.
fn hinted(id: u64, path: &str, family: ColourFamily, key: &str) -> TrackInfo {
    let mut info = crate::placement::t(id, path);
    info.hints = TrackHints::default().with_colour(ColourHint::named(family, key));
    info
}

/// Every lane's colour under `layout`, by track.
fn colours(tracks: &[TrackInfo], layout: &LayoutOwned) -> Vec<(u64, LaneHue)> {
    let lanes = crate::placement::lanes(tracks, layout);
    let colours = lane_colours(tracks, &lanes, layout);
    tracks
        .iter()
        .map(|t| (t.id.0, *colours.get(&LaneTrack::of(t.id)).expect("every lane has a colour")))
        .collect()
}

/// Every lane's palette entry under `layout`, by track.
fn hues(tracks: &[TrackInfo], layout: &LayoutOwned) -> Vec<(u64, Option<usize>)> {
    colours(tracks, layout).into_iter().map(|(id, h)| (id, h.colour.index())).collect()
}

/// Lanes of one group whose keys pick one hue (Q172): the later by path moves to its family's next free hue, the same
/// whatever the tracks' order; in another group a lane keeps its key's hue.
#[test]
fn lanes_of_a_group_never_share_a_hue() {
    let pick = |k: &str| LaneColour::of_hint(ColourHint::named(ColourFamily::Sensors, k)).index();
    let same = (0..200)
        .map(|k| format!("k{k}"))
        .find(|k| k != "a" && pick(k) == pick("a"))
        .expect("two keys of one hue");
    let layout = LayoutOwned::new("x");
    let tracks = [
        hinted(1, "imu.e", ColourFamily::Sensors, &same),
        hinted(2, "imu.a", ColourFamily::Sensors, "a"),
        hinted(4, "wheel.e", ColourFamily::Sensors, &same),
    ];
    let got = hues(&tracks, &layout);
    assert_eq!(got.get(1), Some(&(2, pick("a"))), "imu.a first by path keeps its hue");
    assert_eq!(got.get(2), Some(&(4, pick("a"))), "another group keeps its key's hue");
    assert_ne!(got.first().map(|g| g.1), Some(pick("a")), "imu.e moves on");
    let mut reversed = tracks.clone();
    reversed.reverse();
    let mut back = hues(&reversed, &layout);
    back.reverse();
    assert_eq!(back, got, "the tracks' order changes nothing");
}

/// One track kept apart for two projects whose ids sort the other way than they were attached: the lane attached first
/// keeps its key's hue and the other moves on, whatever the ids' own random bytes (TL-236, TRK-21).
#[test]
fn lanes_kept_apart_take_hues_in_attach_order_not_project_id_order() {
    let attached_first_hue = |first: ProjectId, second: ProjectId| {
        let mut layout = LayoutOwned::new("x");
        assert!(layout.set_apart(first, true) && layout.set_apart(second, true));
        let tracks = [
            TrackInfo { project: Some(second), ..crate::placement::t(1, "can0.frames") },
            TrackInfo { project: Some(first), ..crate::placement::t(1, "can0.frames") },
        ];
        let lanes = crate::placement::lanes(&tracks, &layout);
        let colours = lane_colours(&tracks, &lanes, &layout);
        let hue = |p: ProjectId| colours.get(&LaneTrack::apart(TrackId(1), p)).and_then(|h| h.colour.index());
        let (a, b) = (hue(first), hue(second));
        assert_ne!(a, b, "lanes of one group never share a hue");
        a
    };
    let key = TrackInfo::new(TrackId(1), vec!["can0".to_owned(), "frames".to_owned()], eventfull_time::ClockKey(1));
    let keys_hue = LaneColour::of_hint(hint_of(&key)).index();
    let (high, low) = (ProjectId([9; 16]), ProjectId([1; 16]));
    assert_eq!(attached_first_hue(high, low), keys_hue, "attached first, sorting last by id: the key's hue");
    assert_eq!(attached_first_hue(low, high), keys_hue, "attached first, sorting first by id: the key's hue");
}

/// Twelve lanes of one group, unhinted and of one family alike, take twelve hues; a thirteenth shares one. Run after
/// run, the same names give the same hues.
#[test]
fn a_group_of_twelve_takes_every_hue() {
    let layout = LayoutOwned::new("x");
    let names = [
        "walls", "ranges", "speed", "heading", "battery", "temp", "mode", "lidar", "sonar", "gps", "cmd", "log",
    ];
    let plain: Vec<TrackInfo> = names.iter().zip(1..).map(|(n, id)| crate::placement::t(id, &format!("robot.{n}"))).collect();
    let got: BTreeSet<_> = hues(&plain, &layout).into_iter().map(|(_, h)| h.expect("a palette entry")).collect();
    assert_eq!(got.len(), usize::from(HUES), "unhinted lanes too: {got:?}");
    let motion: Vec<TrackInfo> = (0..12).map(|i| hinted(i, &format!("m.t{i}"), ColourFamily::Motion, "same")).collect();
    let got: BTreeSet<_> = hues(&motion, &layout).into_iter().map(|(_, h)| h.expect("a palette entry")).collect();
    assert_eq!(got.len(), usize::from(HUES), "one family's lanes leave its own hues for the others");
    assert_eq!(hues(&plain, &layout), hues(&plain.clone(), &LayoutOwned::new("another")), "stable across runs");
    let walls = hint_of(plain.first().expect("a track"));
    assert_eq!(walls, ColourHint::named(ColourFamily::Neutral, "walls"), "an unhinted lane's key is its name");
}

/// A lane of three channels reserves three hues of its group: the other lanes take none of them.
#[test]
fn a_lanes_channels_reserve_their_hues() {
    let layout = LayoutOwned::new("x");
    let mut three = hinted(1, "car.accel", ColourFamily::Motion, "accel");
    three.channels = 3;
    let mut tracks = vec![three];
    tracks.extend((2..9).map(|i| hinted(i, &format!("car.t{i}"), ColourFamily::Motion, "accel")));
    let got = colours(&tracks, &layout);
    let mut seen = BTreeSet::new();
    for (id, h) in &got {
        let n = if *id == 1 { 3 } else { 1 };
        for c in 0..n {
            assert!(seen.insert(h.colour.channel(c).index()), "track {id} channel {c} shares a hue: {got:?}");
        }
    }
}

/// A hint's own entry wins over its key's and is taken first, a keyed lane of its group moving off it; a chosen
/// colour is kept and takes its entry too.
#[test]
fn a_hinted_hue_is_kept_and_taken_first() {
    let a = LaneColour::of_hint(ColourHint::named(ColourFamily::Sensors, "a")).index().expect("an entry");
    let a_hue = u8::try_from(a).expect("small");
    let mut fixed = hinted(1, "imu.z9", ColourFamily::Sensors, "zz");
    fixed.hints.colour = fixed.hints.colour.map(|h| h.with_hue(a_hue));
    let tracks = [fixed, hinted(2, "imu.a", ColourFamily::Sensors, "a")];
    let layout = LayoutOwned::new("x");
    let got = hues(&tracks, &layout);
    assert_eq!(got.first(), Some(&(1, Some(a))), "the entry asked for");
    assert_ne!(got.get(1).map(|g| g.1), Some(Some(a)), "key a's hue is taken: it moves on");
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(9)).colour = Some(LaneColour::palette(a_hue));
    let tracks = [
        hinted(2, "imu.a", ColourFamily::Sensors, "a"),
        hinted(9, "imu.b", ColourFamily::Sensors, "b"),
    ];
    let got = colours(&tracks, &layout);
    assert_eq!(got.get(1).map(|g| g.1), Some(LaneHue { colour: LaneColour::palette(a_hue), axes: false }));
    assert_ne!(got.first().map(|g| g.1.colour.index()), Some(Some(a)), "the chosen entry is taken first");
}

/// A state's value (Q171) takes the hue of its category, whatever the lane's own; in a fault lane a fault hue; in a
/// custom colour, the channel the category takes.
#[test]
fn a_states_value_takes_its_categorys_hue() {
    for k in [0_u8, 1, 6, 255] {
        let want = LaneColour::palette(k % HUES);
        assert_eq!(LaneColour::palette(0).value(k), want, "category {k}");
        assert_eq!(LaneColour::palette(7).value(k), want, "category {k}, whatever the lane's hue");
        assert!(LaneColour::palette(HUES).value(k).index().is_some_and(|i| i >= usize::from(HUES)), "a fault hue");
    }
    let own = LaneColour::rgb(0x20, 0x40, 0x80);
    assert_eq!(own.value(6), own.channel(2), "a custom colour steps as its channels");
}

/// Names name axes where at least two of a triad's do: whole or as the last word, r, g and b only whole; an axis named
/// twice keeps its first triad's name, so a quaternion's w has none.
#[test]
fn names_name_axes() {
    use Axis::{X, Y, Z};
    assert_eq!(axes_of(&["x", "y", "z"]), [Some(X), Some(Y), Some(Z)]);
    assert_eq!(axes_of(&["accel_x", "accel.Y", "gyro z"]), [Some(X), Some(Y), Some(Z)]);
    assert_eq!(axes_of(&["u", "v", "w"]), [Some(X), Some(Y), Some(Z)]);
    assert_eq!(axes_of(&["roll", "pitch", "yaw"]), [Some(X), Some(Y), Some(Z)]);
    assert_eq!(axes_of(&["R", "G", "B", "alpha"]), [Some(X), Some(Y), Some(Z), None]);
    assert_eq!(axes_of(&["led_r", "led_g"]), [None, None], "r and g only whole");
    assert_eq!(axes_of(&["battery_v", "current"]), [None, None], "one axis alone is none");
    assert_eq!(axes_of(&["w", "x", "y", "z"]), [None, Some(X), Some(Y), Some(Z)], "a quaternion");
    assert_eq!(axes_of(&["x", "y"]), [Some(X), Some(Y)], "two are enough");
    assert_eq!(axes_of(&["left", "right", "front_left"]), [None, None, None]);
    assert_eq!(axes_of::<&str>(&[]), []);
}

/// Axes take x red, y green, z blue (in the palette's vermilion, green and blue): lanes of a group named so, and the
/// channels of one lane; other channels take hues past theirs; a chosen colour turns the convention off.
#[test]
fn axes_take_red_green_blue() {
    let layout = LayoutOwned::new("x");
    let tracks: Vec<TrackInfo> = ["x", "y", "z", "speed"]
        .iter()
        .zip(1..)
        .map(|(n, id)| crate::placement::t(id, &format!("imu.{n}")))
        .collect();
    let got: Vec<LaneColour> = colours(&tracks, &layout).into_iter().map(|(_, h)| h.colour).collect();
    assert_eq!(got.get(..3), Some(&[Axis::X.colour(), Axis::Y.colour(), Axis::Z.colour()][..]));
    assert!(
        !got.get(..3).is_some_and(|a| got.get(3).is_some_and(|s| a.contains(s))),
        "speed takes another hue: {got:?}"
    );
    assert_eq!(Axis::X.colour().name(), "vermilion");
    assert_eq!(Axis::Y.colour().name(), "green");
    assert_eq!(Axis::Z.colour().name(), "blue");
    let lane = LaneHue { colour: LaneColour::palette(2), axes: true };
    let names = axes_of(&["t", "x", "y", "z", "norm"]);
    let got: Vec<LaneColour> = (0..5).map(|c| lane.channel(c, &names)).collect();
    assert_eq!(got.get(1..4), Some(&[Axis::X.colour(), Axis::Y.colour(), Axis::Z.colour()][..]));
    let distinct: BTreeSet<_> = got.iter().map(|c| c.index()).collect();
    assert_eq!(distinct.len(), 5, "t and norm take hues the axes left: {got:?}");
    let off = LaneHue { axes: false, ..lane };
    assert_eq!(off.channel(1, &names), LaneColour::palette(3), "a chosen colour's channels step on");
    let plain = axes_of(&["left", "right"]);
    assert_eq!(lane.channel(1, &plain), LaneColour::palette(3), "no axes: the next hue, not a shade");
}
