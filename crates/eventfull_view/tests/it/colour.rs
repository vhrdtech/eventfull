//! A lane's colour (TL-161): a producer's hint mapped to a family's shade, a person's choice over it.

use eventfull_core::{ColourFamily, ColourHint, TrackHints, TrackId};
use eventfull_view::colour::{LaneColour, SHADES, lane_colours};
use eventfull_view::lanes::TrackInfo;
use eventfull_view::{LaneDef, LayoutOwned};
use shrink_wrap::prelude::*;

/// The same key gives the same shade, whatever else is asked before or after; the key alone decides it.
#[test]
fn the_same_key_gives_the_same_shade() {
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
    // the key's shade is fixed by its hash: FNV-1a of "front_left" modulo the shades
    let want = usize::try_from(ColourHint::key_of("front_left") % u32::from(SHADES)).expect("small");
    assert_eq!(first.shade(), Some(want));
    let shades: std::collections::BTreeSet<_> = (0..64)
        .map(|k| LaneColour::of_hint(ColourHint::named(ColourFamily::Motion, &format!("ch{k}"))).shade())
        .collect();
    assert_eq!(shades.len(), usize::from(SHADES), "keys spread over every shade");
}

/// A hint's family is the shade's family: the same key in two families gives two colours.
#[test]
fn families_differ() {
    let shades: Vec<LaneColour> = ColourFamily::ALL.iter().map(|f| LaneColour::of_hint(ColourHint::named(*f, "x"))).collect();
    for (i, a) in shades.iter().enumerate() {
        for b in shades.iter().skip(i + 1) {
            assert_ne!(a, b);
        }
    }
}

/// A lane of several channels takes consecutive shades of its family from its own, wrapping after the last.
#[test]
fn channels_take_consecutive_shades() {
    let base = LaneColour::Shade { family: ColourFamily::Motion, shade: 2 };
    let got: Vec<Option<usize>> = (0..5).map(|c| base.channel(c).shade()).collect();
    assert_eq!(got, [Some(2), Some(3), Some(0), Some(1), Some(2)]);
    assert!((0..5).all(|c| matches!(base.channel(c), LaneColour::Shade { family: ColourFamily::Motion, .. })));
    assert_eq!(LaneColour::rgb(1, 2, 3).custom_rgb(), Some([1, 2, 3]));
    // a shade saved past the last counts modulo the shades
    assert_eq!(LaneColour::Shade { family: ColourFamily::Faults, shade: 9 }.shade(), Some(1));
}

/// The person's choice wins over the hint; none takes the hint again; a lane with neither keeps the palette.
#[test]
fn a_choice_wins_over_the_hint() {
    let hint = ColourHint::named(ColourFamily::States, "mode");
    let chosen = LaneColour::rgb(0xaa, 0xbb, 0xcc);
    assert_eq!(LaneColour::of_lane(Some(hint), Some(chosen)), Some(chosen));
    assert_eq!(LaneColour::of_lane(Some(hint), None), Some(LaneColour::of_hint(hint)), "reset: the hint again");
    assert_eq!(LaneColour::of_lane(None, None), None, "no hint: today's palette");
    assert_eq!(LaneColour::of_lane(None, Some(chosen)), Some(chosen));
    assert_eq!(LaneColour::of_lane(Some(hint), Some(LaneColour::Unknown(7))), Some(LaneColour::of_hint(hint)));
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
    for colour in [
        LaneColour::Shade { family: ColourFamily::Sensors, shade: 3 },
        LaneColour::rgb(0x3a, 0x7b, 0xd5),
    ] {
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
/// [SHADES] channels.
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
        let l: Vec<u32> = (0..usize::from(SHADES)).map(|k| luma(own.channel(k))).collect();
        let steps = l.windows(2).all(|w| matches!(w, [a, b] if if lighter { a < b } else { a > b }));
        assert!(steps, "each channel {} than the last: {l:?}", if lighter { "lighter" } else { "darker" });
        let apart = l.windows(2).all(|w| matches!(w, [a, b] if a.abs_diff(*b) >= 8 * 20));
        assert!(apart, "apart by at least 20 of luma: {l:?}");
        assert_eq!(own.channel(usize::from(SHADES)), own, "wraps as a family does");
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

/// Every lane's shade under `layout`, by track.
fn shades(tracks: &[TrackInfo], layout: &LayoutOwned) -> Vec<(u64, Option<usize>)> {
    let lanes = crate::placement::lanes(tracks, layout);
    let colours = lane_colours(tracks, &lanes, layout);
    tracks.iter().map(|t| (t.id.0, colours.get(&t.id).and_then(|c| c.shade()))).collect()
}

/// Two lanes of one family in one group whose keys give one shade (Q172): the later by path moves to the next free
/// shade, the same whatever the tracks' order; in another group, or of another family, a lane keeps its key's shade.
#[test]
fn lanes_of_a_group_and_family_never_share_a_shade() {
    let key = |k: &str| ColourHint::key_of(k) % u32::from(SHADES);
    assert_eq!(key("a"), key("e"), "both keys give one shade");
    let layout = LayoutOwned::new("x");
    let tracks = [
        hinted(1, "imu.e", ColourFamily::Sensors, "e"),
        hinted(2, "imu.a", ColourFamily::Sensors, "a"),
        hinted(3, "imu.m", ColourFamily::Motion, "a"),
        hinted(4, "wheel.e", ColourFamily::Sensors, "e"),
    ];
    let own = Some(key("a") as usize);
    let next = Some((key("a") as usize + 1) % usize::from(SHADES));
    let expected = vec![(1, next), (2, own), (3, own), (4, own)];
    assert_eq!(shades(&tracks, &layout), expected, "imu.e after imu.a by path");
    let mut reversed = tracks.clone();
    reversed.reverse();
    let mut back = shades(&reversed, &layout);
    back.reverse();
    assert_eq!(back, expected, "the tracks' order changes nothing");
}

/// A hint's own shade (Q172) wins over its key's and is taken first: a keyed lane of its group moves off it; a full
/// family wraps to the key's shade; a chosen colour is kept and takes its shade too.
#[test]
fn a_hinted_shade_is_kept_and_taken_first() {
    let shade = |s: Option<usize>| s.expect("a family shade");
    let mut fixed = hinted(1, "imu.z", ColourFamily::Sensors, "zz");
    fixed.hints.colour = fixed.hints.colour.map(|h| h.with_shade(0));
    let tracks = [fixed, hinted(2, "imu.a", ColourFamily::Sensors, "a")];
    let layout = LayoutOwned::new("x");
    let got = shades(&tracks, &layout);
    assert_eq!(got, vec![(1, Some(0)), (2, Some(1))], "the shade asked for; key a's shade 0 taken: the next");
    let five: Vec<TrackInfo> = (0..5).map(|i| hinted(i, &format!("imu.t{i}"), ColourFamily::Motion, "a")).collect();
    let got: Vec<usize> = shades(&five, &layout).into_iter().map(|(_, s)| shade(s)).collect();
    assert_eq!(got, vec![0, 1, 2, 3, 0], "four shades, then the key's own");
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(9)).colour = Some(LaneColour::Shade { family: ColourFamily::Sensors, shade: 0 });
    let tracks = [
        hinted(2, "imu.a", ColourFamily::Sensors, "a"),
        hinted(9, "imu.b", ColourFamily::Sensors, "b"),
    ];
    assert_eq!(shades(&tracks, &layout), vec![(2, Some(1)), (9, Some(0))], "the chosen shade is taken first");
}

/// A state's colour in a lane of a family (Q171) is the family's shade of its value's category, the same whatever the
/// lane's own shade; in a custom colour, the channel the category takes.
#[test]
fn a_states_value_takes_its_shade_of_the_family() {
    let lane = |shade| LaneColour::Shade { family: ColourFamily::States, shade };
    for k in [0_u8, 1, 6, 255] {
        let want = LaneColour::Shade { family: ColourFamily::States, shade: k % SHADES };
        assert_eq!(lane(0).value(k), want, "category {k}");
        assert_eq!(lane(3).value(k), want, "category {k}, whatever the lane's shade");
    }
    let own = LaneColour::rgb(0x20, 0x40, 0x80);
    assert_eq!(own.value(6), own.channel(2), "a custom colour steps as its channels");
}
