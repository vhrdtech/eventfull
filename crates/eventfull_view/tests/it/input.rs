//! The host's input map bound by hand (IX-11): the wheel's keys and the widgets' own keys.

use eventfull_view::comments::COMMENT_COMMANDS;
use eventfull_view::edit::KeyChord;
use eventfull_view::{
    COMMANDS, InputMap, KeyBindError, KeyBindings, LANE_KEYS, StripKeys, WIDGET_KEYS, WheelGesture, WheelKey, WheelKeys, WheelPreset,
    widget_key,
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
fn over_time_s_strips_the_plain_wheel_takes_a_gesture_and_is_bound_like_a_key() {
    let resolve = WheelPreset::Resolve.strip_keys();
    assert_eq!(
        (resolve.zoom(), resolve.along(), resolve.fast()),
        (None, Some(WheelKey::Command), Some(WheelKey::Shift))
    );
    assert_eq!(InputMap::preset(WheelPreset::Resolve).strips, resolve);
    assert_eq!(InputMap::default().strips, WheelPreset::Eventfull.strip_keys());
    let refused = resolve.with(WheelGesture::Along, None).expect_err("the plain wheel zooms");
    assert_eq!((refused.holder, refused.to_string()), (WheelGesture::Zoom, "Wheel is held by Zoom time".to_owned()));
    let (swapped, holder) = resolve.swapped(WheelGesture::Along, None);
    assert_eq!(holder, Some(WheelGesture::Zoom));
    assert_eq!(
        (swapped.zoom(), swapped.along()),
        (Some(WheelKey::Command), None),
        "Ctrl zooms, the plain wheel scrolls"
    );
    assert_eq!(swapped.preset(), None);
    assert!(StripKeys::new(None, None, Some(WheelKey::Alt)).is_err(), "the plain wheel does one thing");
    for g in WheelGesture::ALL {
        assert_eq!(WheelGesture::from_strip_id(g.strip_id()), Some(g));
        assert_ne!(g.strip_id(), g.id(), "a host saves both sets apart");
    }
    for p in WheelPreset::ALL {
        assert_eq!(p.strip_keys().preset(), Some(p));
        assert_eq!(p.strip_keys().fast(), Some(p.keys().fast()), "{p:?}: one key hurries everywhere");
    }
}

#[test]
fn widget_keys_match_their_commands_defaults() {
    for (_, spec) in COMMENT_COMMANDS {
        let key = widget_key(spec.id).unwrap_or_else(|| panic!("{} is not a widget key", spec.id));
        assert_eq!(key.key, spec.key, "{}", spec.id);
    }
    for k in WIDGET_KEYS {
        if let Some(spec) = COMMANDS.iter().find(|c| c.id == k.id) {
            assert_eq!(spec.key, k.key, "{}: the command's default is the keymap's", k.id);
        }
    }
    let command = |id| COMMANDS.iter().find(|c| c.id == id).expect("a view command").key;
    assert_eq!(
        [
            command("transport.play_stretch"),
            command("transport.play_pause"),
            command("transport.pause"),
            command("select.clear"),
            command("transport.stop")
        ],
        [Some("Space"), Some("Shift+Space"), Some("K"), Some("Escape"), None]
    );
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
    assert_eq!(refused.to_string(), "CloseBracket is held by Step to the next item in Timeline lanes");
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
