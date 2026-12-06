//! The host's input map bound by hand (IX-11): the wheel's keys and the widgets' own keys.

use eventfull_view::comments::COMMENT_COMMANDS;
use eventfull_view::edit::KeyChord;
use eventfull_view::{
    COMMANDS, InputMap, KeyBindError, KeyBindings, LANE_KEYS, WIDGET_KEYS, WheelGesture, WheelKey, WheelKeys, WheelPreset, widget_key,
};

fn chord(text: &str) -> KeyChord {
    KeyChord::parse(text).expect("a chord")
}

#[test]
fn a_wheel_key_bound_by_hand_leaves_the_preset_and_one_held_elsewhere_is_refused() {
    let resolve = WheelPreset::Resolve.keys();
    let refused = resolve.with(WheelGesture::Zoom, WheelKey::Command).expect_err("Ctrl scrolls time under Resolve");
    assert_eq!(
        (refused.key, refused.holder, refused.asked),
        (WheelKey::Command, WheelGesture::Along, WheelGesture::Zoom)
    );
    assert_eq!(refused.to_string(), "Ctrl+Wheel is held by Scroll time");
    let swapped = resolve
        .with(WheelGesture::Fast, WheelKey::Alt)
        .err()
        .map(|e| e.holder)
        .expect("Alt zooms under Resolve");
    assert_eq!(swapped, WheelGesture::Zoom);
    let by_hand = WheelKeys::new(WheelKey::Shift, WheelKey::Command, WheelKey::Alt).expect("three keys apart");
    assert_eq!(by_hand.preset(), None);
    assert_eq!(by_hand.gesture(WheelKey::Shift), Some(WheelGesture::Zoom));
    assert_eq!(by_hand.with(WheelGesture::Zoom, WheelKey::Shift), Ok(by_hand), "its own key again changes nothing");
    assert!(WheelKeys::new(WheelKey::Alt, WheelKey::Alt, WheelKey::Shift).is_err());
    let (swapped, holder) = resolve.swapped(WheelGesture::Zoom, WheelKey::Shift);
    assert_eq!(holder, Some(WheelGesture::Fast), "Shift hurried under Resolve");
    assert_eq!(
        (swapped.zoom(), swapped.along(), swapped.fast()),
        (WheelKey::Shift, WheelKey::Command, WheelKey::Alt)
    );
    assert_eq!(resolve.swapped(WheelGesture::Zoom, WheelKey::Alt), (resolve, None), "its own key changes nothing");
    for g in WheelGesture::ALL {
        assert_eq!(WheelGesture::from_id(g.id()), Some(g));
    }
    for k in WheelKey::ALL {
        assert_eq!(WheelKey::from_name(k.name()), Some(k));
    }
}

#[test]
fn widget_keys_match_their_commands_defaults() {
    for (_, spec) in COMMENT_COMMANDS {
        let key = widget_key(spec.id).unwrap_or_else(|| panic!("{} is not a widget key", spec.id));
        assert_eq!(key.key, spec.key, "{}", spec.id);
    }
    for id in ["transport.play_pause", "transport.pause", "transport.forward", "transport.reverse"] {
        let spec = COMMANDS.iter().find(|c| c.id == id).expect("a view command");
        assert_eq!(widget_key(id).and_then(|k| k.key), spec.key, "{id}");
    }
    let mut ids: Vec<&str> = WIDGET_KEYS.iter().map(|k| k.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), WIDGET_KEYS.len(), "an id twice");
    for k in WIDGET_KEYS {
        if let Some(text) = k.key {
            assert_eq!(KeyChord::parse(text).map(|c| c.to_string()).as_deref(), Some(text), "{} reads back", k.id);
        }
    }
}

#[test]
fn a_chord_held_in_the_same_context_is_refused_with_its_holder_and_another_context_may_take_it() {
    let mut keys = KeyBindings::default();
    let refused = keys.bind("lanes.jump_before", vec![chord("CloseBracket")]).expect_err("the jump after holds ]");
    let KeyBindError::Taken { holder, .. } = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(holder.id, "lanes.jump_after");
    assert_eq!(refused.to_string(), "CloseBracket is held by Jump to the data after in Timeline lanes");
    assert_eq!(keys.chords("lanes.jump_before"), vec![chord("OpenBracket")], "nothing changed");

    keys.bind("lanes.jump_before", vec![chord("Comma")]).expect("a free chord");
    assert_eq!(keys.chords("lanes.jump_before"), vec![chord("Comma")]);
    assert_eq!(keys.holder(LANE_KEYS, &chord("OpenBracket")), None, "the old chord is free");
    assert!(!keys.is_default("lanes.jump_before"));
    keys.bind("series.value_scale", vec![chord("Comma")]).expect("another context");

    keys.bind("lanes.jump_after", vec![]).expect("unbinds");
    assert_eq!(keys.chords("lanes.jump_after"), Vec::<KeyChord>::new());
    keys.reset("lanes.jump_before").expect("its default is free");
    assert!(keys.is_default("lanes.jump_before"));
    assert_eq!(keys.bind("lanes.nowhere", vec![]), Err(KeyBindError::Unknown { id: "lanes.nowhere".to_owned() }));
    assert_eq!(InputMap::preset(WheelPreset::Resolve).wheel, WheelPreset::Resolve.keys());
}
