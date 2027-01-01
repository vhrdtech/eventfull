//! A recording as a file may hold it, and every way to say it wrong.

use eventfull_feed_api::{BUNDLES_BYTES_MAX, BUNDLES_MAX, BundleOwned, Feed as _, FeedErrorOwned, NoFeed, TRACKS_MAX};
use eventfull_look::{ClassOfOwned, LookOwned, RUN_LOOK_PATH};
use eventfull_reader_api::{
    ABOUT_BYTES_MAX, Amount, DateTime, FoundClockOwned, FoundOwned, FoundTrackOwned, NextOwned, RECORDINGS_MAX, RecordingOwned, RestOwned,
    SIGNAL_TEXT_MAX, Short, StartOwned, StepOwned, WantedOwned, WantedRecordingOwned,
};
use eventfull_table_api::{Breach, ConditionOwned, ConditionValueOwned, What};
use eventfull_time::{ClockDefOwned, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Days, Nanos};
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels, SignalNameOwned};
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, DimensionOwned, ElementDesc, Ends, EventsDef, GridDefOwned, ItemsOwned, Magnitude, MagnitudeOf, Ratio64, TrackDefOwned,
    TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned, TypedItemOwned,
};

pub const SAMPLES: TrackNum = TrackNum::new(1);
pub const ITEMS: TrackNum = TrackNum::new(2);
pub const BYTES: TrackNum = TrackNum::new(3);
/// A bank of two digital signals.
pub const BANK: TrackNum = TrackNum::new(4);
/// What the file states of [SAMPLES].
pub const STATED: u64 = 10;

/// The type of a value of [about].
fn ty() -> TypeRefOwned {
    TypeRefOwned {
        bundle: eventfull_look::SNAPSHOT_API_HASH.to_vec(),
        krate: eventfull_look::CRATE.make_owned(),
        path: "Look".to_owned(),
        wire: Some(eventfull_look::VERSION),
    }
}

/// A value with texts, lists and nested structs. What it says plays no part.
fn about(note: &str) -> TypedItemOwned {
    let text = |text: &str| text.to_owned();
    let value = LookOwned {
        holds: text("headers"),
        about: text(note),
        line: text("{path}"),
        label: text(""),
        title: text("Header"),
        like: text(""),
        key: text(""),
        classes: vec![ClassOfOwned { field: text("kind"), value: text("1"), class: 3 }],
        severities: vec![],
        rows: vec![],
        fields: vec![],
    };
    TypedItemOwned { ty: ty(), value: value.to_ww_bytes_owned().expect("encodes") }
}

fn bundle() -> BundleOwned {
    BundleOwned {
        hash: eventfull_look::SNAPSHOT_API_HASH.to_vec(),
        bytes: eventfull_look::SNAPSHOT_BUNDLE.to_vec(),
    }
}

pub fn clock() -> FoundClockOwned {
    FoundClockOwned {
        number: ClockNum::new(1),
        clock: ClockDefOwned {
            key: ClockKey(7),
            origin: ClockOrigin::RunStart,
            rate: Rate::new(Magnitude::pow10(9)),
            resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
            label: "file".to_owned(),
        },
    }
}

fn track(number: TrackNum, items: ItemsOwned, kind: TrackKindOwned, amount: Option<Amount>) -> FoundTrackOwned {
    let def = TrackDefOwned {
        number,
        key: TrackKey::new(u64::from(number.get())),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: format!("track {}", number.get()),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    };
    FoundTrackOwned { def, amount }
}

fn events(number: TrackNum, items: ItemsOwned, amount: Option<Amount>) -> FoundTrackOwned {
    track(number, items, TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }), amount)
}

/// A signal of one wire and one of 70, which has a name.
fn signals() -> LevelsDefOwned {
    let signal = |width, levels| SignalDefOwned {
        width: UNib32(width),
        levels,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    LevelsDefOwned {
        signals: vec![signal(1, SignalLevels::Two), signal(70, SignalLevels::Four)],
        scopes: vec![],
        names: vec![SignalNameOwned {
            signal: UNib32(1),
            scope: UNib32(0),
            name: "data".to_owned(),
            range: None,
        }],
        value_names: vec![],
        early: 0,
    }
}

/// Samples whose number the file states, items of a type whose number is an estimate, items of bytes, and a bank.
pub fn recording() -> RecordingOwned {
    let grid = GridDefOwned {
        channels: UNib32(2),
        period: Ratio64::new(1_000_000, 1).expect("positive"),
        scale: Magnitude::ONE,
        summaries: None,
        media: None,
        axes: vec![],
    };
    let element = ElementDesc::of_scalar(Scalar::I16, 1);
    let samples = ItemsOwned::Numbers { element, unit: None };
    RecordingOwned {
        name: "Take 1".to_owned(),
        conditions: vec![ConditionOwned {
            name: "Device".to_owned(),
            value: ConditionValueOwned::Text("Recorder".to_owned()),
        }],
        start: Some(StartOwned::Local {
            date_time: DateTime { day: Days::new(20_816), time: Nanos::new(86_399_999_999_999) },
            zone: None,
        }),
        about: Some(about("What the file says.")),
        clocks: vec![clock()],
        bundles: vec![bundle()],
        tracks: vec![
            track(SAMPLES, samples, TrackKindOwned::Series(grid), Some(Amount::Stated(STATED))),
            events(ITEMS, ItemsOwned::ShrinkWrap(ty()), Some(Amount::About(5))),
            events(BYTES, ItemsOwned::RawBytes, None),
            track(BANK, ItemsOwned::RawBytes, TrackKindOwned::Levels(signals()), None),
        ],
    }
}

pub fn found() -> FoundOwned {
    FoundOwned { recordings: vec![recording(); 3], ..FoundOwned::default() }
}

pub fn wanted(recordings: &[(u16, &[TrackNum])]) -> WantedOwned {
    let recordings = recordings
        .iter()
        .map(|&(recording, tracks)| WantedRecordingOwned { recording, tracks: tracks.to_vec() });
    WantedOwned { parts: vec![], recordings: recordings.collect() }
}

/// What a file is refused for whose recording `change` made wrong.
fn refused(change: impl FnOnce(&mut RecordingOwned)) -> Breach {
    let mut recording = recording();
    change(&mut recording);
    let found = FoundOwned { recordings: vec![recording], ..FoundOwned::default() };
    found.check(100).expect_err("it is refused")
}

fn too_many(what: What, has: usize, max: usize) -> Breach {
    Breach::TooMany { what, has: has as u64, max: max as u64 }
}

#[test]
fn a_file_of_recordings_is_taken_and_comes_whole_over_the_wire() {
    assert_eq!(found().check(100), Ok(()));
    let room = NextOwned::Room { until: 1 << 33, done: None };
    let rest = RestOwned {
        short: vec![Short { recording: 0, track: SAMPLES, left_out: 0 }],
        ..RestOwned::default()
    };
    for next in [
        NextOwned::Choose(found()),
        NextOwned::Open { recording: 255 },
        room,
        NextOwned::Done(rest),
    ] {
        let step = StepOwned { block: None, next };
        let bytes = step.to_ww_bytes_owned().expect("encodes");
        assert_eq!(StepOwned::from_ww_bytes_owned(&bytes).expect("decodes"), step);
    }
    let wanted = wanted(&[(0, &[SAMPLES, BYTES]), (2, &[ITEMS])]);
    let bytes = wanted.to_ww_bytes_owned().expect("encodes");
    assert_eq!(WantedOwned::from_ww_bytes_owned(&bytes).expect("decodes"), wanted);
}

#[test]
fn little_need_be_said_of_a_recording() {
    let mut bare = found();
    for recording in &mut bare.recordings {
        (recording.name, recording.conditions) = (String::new(), vec![]);
        (recording.start, recording.about) = (None, None);
        recording.tracks.retain(|track| track.def.number != ITEMS);
        recording.bundles.clear();
    }
    assert_eq!(bare.check(100), Ok(()));
    let nothing = FoundOwned::default();
    assert_eq!(nothing.check(100), Err(Breach::TooFew(What::Table)));
}

#[test]
fn more_recordings_or_tracks_than_the_limit_are_refused() {
    let mut many = found();
    many.recordings = vec![recording(); RECORDINGS_MAX + 1];
    assert_eq!(many.check(100), Err(too_many(What::Recording, RECORDINGS_MAX + 1, RECORDINGS_MAX)));
    let tracks = refused(|recording| {
        let one = recording.tracks.remove(2);
        recording.tracks = vec![one; TRACKS_MAX + 1];
    });
    assert_eq!(tracks, too_many(What::Track, TRACKS_MAX + 1, TRACKS_MAX));
    assert_eq!(refused(|recording| recording.tracks.clear()), Breach::TooFew(What::Track));
}

#[test]
fn what_tells_programs_of_a_recording_is_read_whole() {
    let of = |change: fn(&mut TypedItemOwned)| refused(|recording| change(recording.about.as_mut().expect("it has one")));
    assert_eq!(of(|about| about.ty.bundle = vec![1; 8]), Breach::NoPlace(What::About), "no such bundle");
    assert_eq!(of(|about| about.ty.path = "Absent".to_owned()), Breach::NoPlace(What::About), "no such type");
    let left_out = of(|about| about.ty.path = RUN_LOOK_PATH.to_owned());
    assert_eq!(left_out, Breach::NoPlace(What::About), "it holds a type that the bundle leaves out");
    assert_eq!(
        of(|about| about.ty.krate.crate_id = "other".to_owned()),
        Breach::NoPlace(What::About),
        "no such crate"
    );
    assert_eq!(of(|about| about.value.truncate(20)), Breach::Unfit(What::About), "cut short");
    assert_eq!(of(|about| about.value.clear()), Breach::Unfit(What::About), "nothing");
    assert_eq!(of(|about| about.value.extend([0; 40])), Breach::Unfit(What::About), "something behind it");

    let large = "x".repeat(ABOUT_BYTES_MAX);
    let has = about(&large).value.len();
    assert_eq!(
        refused(|recording| recording.about = Some(about(&large))),
        too_many(What::About, has, ABOUT_BYTES_MAX)
    );
    let mut largest = found();
    largest.recordings[0].about = Some(about(&"x".repeat(ABOUT_BYTES_MAX - 200)));
    assert_eq!(largest.check(100), Ok(()));
}

#[test]
fn damaged_bytes_that_tell_of_a_recording_never_panic() {
    let whole = about("What the file says.").value;
    for at in 0..whole.len() {
        for flip in [0x01, 0x80, 0xff] {
            let mut damaged = found();
            let value = &mut damaged.recordings[0].about.as_mut().expect("it has one").value;
            value[at] ^= flip;
            // some are values too: what counts is that it answers
            assert!(!matches!(damaged.check(100), Err(Breach::OutOfTurn)));
        }
    }
}

#[test]
fn bundles_are_what_their_hash_says() {
    assert_eq!(refused(|recording| recording.bundles[0].bytes[9] ^= 1), Breach::Unfit(What::Bundle));
    assert_eq!(refused(|recording| recording.bundles.push(bundle())), Breach::Twice(What::Bundle));
    let nonsense = refused(|recording| {
        let bytes = vec![0xff; 50];
        let hash = ww_self::signature::api_hash(&bytes).to_vec();
        recording.about.as_mut().expect("it has one").ty.bundle.clone_from(&hash);
        recording.bundles.push(BundleOwned { hash, bytes });
    });
    assert_eq!(nonsense, Breach::Unfit(What::Bundle));
    let many = refused(|recording| recording.bundles = vec![bundle(); BUNDLES_MAX + 1]);
    assert_eq!(many, too_many(What::Bundle, BUNDLES_MAX + 1, BUNDLES_MAX));
    let large = refused(|recording| recording.bundles[0].bytes = vec![0; BUNDLES_BYTES_MAX + 1]);
    assert_eq!(large, too_many(What::Definition, BUNDLES_BYTES_MAX + 1, BUNDLES_BYTES_MAX));
    let untyped = refused(|recording| {
        recording.about = None;
        recording.bundles.clear();
    });
    assert_eq!(untyped, Breach::NoPlace(What::Bundle), "the items of a track have a type nobody defines");
}

#[test]
fn a_track_is_told_from_every_other_and_has_a_clock() {
    assert_eq!(refused(|recording| recording.tracks[1].def.number = SAMPLES), Breach::Twice(What::Track));
    assert_eq!(refused(|recording| recording.tracks[1].def.key = TrackKey::new(1)), Breach::Twice(What::Track));
    assert_eq!(refused(|recording| recording.tracks[1].def.clock = ClockNum::new(2)), Breach::NoPlace(What::Clock));
    assert_eq!(
        refused(|recording| recording.tracks[1].amount = Some(Amount::Unknown(9))),
        Breach::Newer(What::Track)
    );
    let dimension = |name: &str| DimensionOwned { name: name.to_owned(), value: "1".to_owned() };
    let disorder = refused(|recording| recording.tracks[0].def.dimensions = vec![dimension("b"), dimension("a")]);
    assert_eq!(disorder, Breach::Unfit(What::Track), "a definition that no run takes");
    let mixed = refused(|recording| recording.tracks[0].def.items = ItemsOwned::RawBytes);
    assert_eq!(mixed, Breach::Unfit(What::Track), "samples that are no numbers");
}

#[test]
fn a_bank_has_signals_that_can_be_read_and_names_that_can_be_shown() {
    let of = |change: fn(&mut LevelsDefOwned)| {
        refused(|recording| {
            let TrackKindOwned::Levels(bank) = &mut recording.tracks[3].def.kind else {
                panic!("the fourth track is a bank");
            };
            change(bank);
        })
    };
    let unfit = Breach::Unfit(What::Track);
    assert_eq!(of(|bank| bank.signals.clear()), unfit, "no signals");
    assert_eq!(of(|bank| bank.signals[0].width = UNib32(0)), unfit, "no wires");
    assert_eq!(of(|bank| bank.signals[0].width = UNib32(65_536)), unfit, "too many wires");
    assert_eq!(of(|bank| bank.signals[0].value_names = UNib32(1)), unfit, "a list that is not there");
    assert_eq!(of(|bank| bank.names[0].signal = UNib32(2)), unfit, "the name of a signal that is not there");
    let newer = of(|bank| bank.signals[1].levels = SignalLevels::Unknown(7));
    assert_eq!(newer, Breach::Newer(What::Track), "levels of a later version");
    let text = Breach::Text(What::Track);
    assert_eq!(of(|bank| bank.names[0].name = "a\u{202e}b".to_owned()), text);
    assert_eq!(of(|bank| bank.signals[0].type_name = "x".repeat(SIGNAL_TEXT_MAX + 1)), text);
}

#[test]
fn clocks_and_texts_and_starts_are_checked() {
    assert_eq!(refused(|recording| recording.clocks.push(clock())), Breach::Twice(What::Clock));
    let same_key = FoundClockOwned { number: ClockNum::new(2), ..clock() };
    assert_eq!(refused(|recording| recording.clocks.push(same_key)), Breach::Twice(What::Clock));
    assert_eq!(refused(|recording| recording.name = "a\u{202e}b".to_owned()), Breach::Text(What::Recording));
    assert_eq!(refused(|recording| recording.clocks[0].clock.label = "\n".to_owned()), Breach::Text(What::Clock));
    assert_eq!(refused(|recording| recording.tracks[0].def.label = "\u{0}".to_owned()), Breach::Text(What::Track));
    assert_eq!(
        refused(|recording| recording.conditions.push(recording.conditions[0].clone())),
        Breach::Twice(What::Condition)
    );
    let local = |time, zone: Option<&str>| StartOwned::Local {
        date_time: DateTime { day: Days::new(i32::MIN), time: Nanos::new(time) },
        zone: zone.map(str::to_owned),
    };
    let day = 86_400_000_000_000;
    assert_eq!(refused(|recording| recording.start = Some(local(day, None))), Breach::Number(What::Start));
    assert_eq!(refused(|recording| recording.start = Some(local(0, Some("")))), Breach::Text(What::Start));
    assert_eq!(refused(|recording| recording.start = Some(StartOwned::Unknown(5))), Breach::Newer(What::Start));
    let mut dated = found();
    dated.recordings[0].start = Some(local(day - 1, Some("CET")));
    dated.recordings[1].start = Some(StartOwned::Utc { at: Tick(i64::MIN), known_to: Nanos::new(u64::MAX) });
    assert_eq!(dated.check(100), Ok(()));
}

#[test]
fn only_what_was_found_can_be_wanted_in_order() {
    let found = found();
    let check = |recordings: &[(u16, &[TrackNum])]| wanted(recordings).check(&found);
    assert_eq!(check(&[(0, &[SAMPLES]), (2, &[SAMPLES, BYTES])]), Ok(()));
    assert_eq!(check(&[]), Err(Breach::TooFew(What::Table)));
    assert_eq!(check(&[(3, &[SAMPLES])]), Err(Breach::NoPlace(What::Recording)));
    assert_eq!(check(&[(1, &[SAMPLES]), (0, &[SAMPLES])]), Err(Breach::Unfit(What::Recording)));
    assert_eq!(check(&[(1, &[SAMPLES]), (1, &[ITEMS])]), Err(Breach::Unfit(What::Recording)));
    assert_eq!(check(&[(0, &[])]), Err(Breach::TooFew(What::Track)));
    assert_eq!(check(&[(0, &[ITEMS, ITEMS])]), Err(Breach::Unfit(What::Track)));
    assert_eq!(check(&[(0, &[TrackNum::new(9)])]), Err(Breach::NoPlace(What::Track)));
    let part = WantedOwned { parts: vec![0], ..wanted(&[(0, &[SAMPLES])]) };
    assert_eq!(part.check(&found), Err(Breach::NoPlace(What::Table)));
}

#[test]
fn a_module_without_a_feed_refuses_an_attach() {
    let cx = CallContext::local();
    let request = eventfull_feed_api::AttachOwned {
        number: 1,
        inputs: vec![],
        output: eventfull_feed_api::RunId { record: [0; 16], nonce: 0 },
        go_on: vec![],
        limits: eventfull_feed_api::Limits::DEFAULT,
        delay_max: eventfull_feed_api::DELAY_MAX,
    };
    let answer = futures_lite::future::block_on(NoFeed::default().attach(&cx, request));
    assert!(matches!(answer, Err(CallError::Api(FeedErrorOwned::Refused(_)))), "{answer:?}");
    assert!(futures_lite::future::block_on(NoFeed::default().output(&cx)).is_err());
    assert!(futures_lite::future::block_on(NoFeed::default().detach(&cx)).is_ok());
}
