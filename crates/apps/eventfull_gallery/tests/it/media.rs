//! The Media page: a player-driven playhead. A synthetic recording plays through a sound device on a manual clock, so
//! the sound heard, and with it the playhead and the frame on screen, move only when the test takes samples.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use egui::Key;
use egui_kittest::kittest::Queryable;
use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_gallery::Settings;
use eventfull_gallery::pages::media::{LANE_LABEL, MediaPage};
use eventfull_player::{AudioOut, FakeAudioOut};
use eventfull_sound::SoundShape;
use eventfull_view::ManualPlayClock;
use exact_units::Millis;

use crate::gallery;
use crate::panel::{H, label};
use eventfull_time::FloatSecs;

const RATE: u32 = 48_000;
const LATENCY: u64 = 480;
const FPS: u64 = 30;
/// A tenth of a second of sound.
const STEP_SAMPLES: usize = 4_800;
/// The wall time of a step of sound.
const STEP_S: f64 = 0.1;
/// Wall time after the press before the device plays a sample.
const BEFORE_SOUND_S: f64 = 0.05;
/// The share of the time played the playhead may run off the wall's pace while it joins the sound.
const SLEW: f64 = 0.1;
/// The step by which the gap left at the join, [BEFORE_SOUND_S], has closed at [SLEW] of each step.
const JOINED_STEP: u64 = 7;
/// How near the status's playhead is to what is wanted, in seconds: its millisecond rounding and a sample.
const NEAR_S: f64 = 0.002;
/// Against a hang only.
const WAIT: Duration = Duration::from_secs(60);

fn recording(path: &Path, seconds: i64) {
    let rec = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(seconds * 1000),
        fps: 30,
        gop: 30,
        cuts: vec![],
        jump: None,
        audio: true,
        b_frames: 0,
        stamp: true,
        durations: Vec::new(),
    };
    synth::write(path, &rec).expect("a synthetic recording");
}

/// The page's status line: `playing 1× · at 0.090 s of 12.000 s · sound clock · frame 2 · ...`.
fn status(h: &H) -> String {
    label(h, "playing").or_else(|| label(h, "paused")).unwrap_or_default()
}

/// The playhead and the frame the status shows.
fn read(h: &H) -> (f64, Option<u64>) {
    let s = status(h);
    let at = s
        .split(" · at ")
        .nth(1)
        .and_then(|x| x.split(" s").next())
        .and_then(|x| x.parse().ok())
        .unwrap_or(f64::NAN);
    let frame = s.split(" · frame ").nth(1).and_then(|x| x.split(' ').next()).and_then(|x| x.parse().ok());
    (at, frame)
}

/// Runs frames until the status shows frame `want` or a second passes.
fn settle(h: &mut H, want: u64) -> (f64, Option<u64>) {
    for _ in 0..200 {
        h.run_steps(2);
        let r = read(h);
        if r.1 == Some(want) {
            return r;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    read(h)
}

#[test]
fn the_playhead_moves_from_the_press_and_joins_the_sound_the_player_hears() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    recording(&path, 12);
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let wall = ManualPlayClock::new();
    let page = MediaPage::opening(&path, Some(Arc::clone(&out) as Arc<dyn AudioOut>)).with_wall(Arc::new(wall.clone()));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(h.state_mut().set_page("Media", Box::new(page)));
    h.run_steps(6);
    let first = status(&h);
    assert!(first.starts_with("paused"), "{first}");
    assert!(first.contains("of 12.0"), "{first}");

    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(status(&h).starts_with("playing 1×"), "{}", status(&h));
    assert_eq!(read(&h).0, 0.0, "the press moves nothing: no wall time has passed");

    // before the device has played a sample, the wall clock moves the playhead from the press
    wall.step(FloatSecs::of(BEFORE_SOUND_S));
    h.run_steps(3);
    let at = read(&h).0;
    assert!((at - BEFORE_SOUND_S).abs() < NEAR_S, "the wall moves the playhead before any sound: {at}");

    // each tenth of a second of wall time with a tenth of sound taken moves the playhead by a tenth, within the share
    // the join closes the gap at; the sound started the device's latency ahead, so what is heard is what was taken
    let mut taken = 0u64;
    let mut last = at;
    for step in 1..=110u64 {
        wall.step(FloatSecs::of(STEP_S));
        out.play(STEP_SAMPLES);
        taken += STEP_SAMPLES as u64;
        let heard = taken as f64 / f64::from(RATE);
        // the frame shown, counted in whole samples: a float product falls just short at a frame's edge
        let want = taken * FPS / u64::from(RATE);
        let (at, frame) = if step >= JOINED_STEP {
            settle(&mut h, want)
        } else {
            h.run_steps(2);
            read(&h)
        };
        let moved = at - last;
        assert!(
            (moved - STEP_S).abs() <= STEP_S * SLEW + NEAR_S,
            "step {step}: the playhead moves {moved} s in {STEP_S} s"
        );
        if step >= JOINED_STEP {
            assert!((at - heard).abs() < NEAR_S, "after {step} steps of sound: playhead {at}, heard {heard}");
            assert_eq!(frame, Some(want), "the frame on screen is the heard one at {heard}");
        }
        last = at;
    }
    assert!(status(&h).contains("sound clock"), "{}", status(&h));

    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(status(&h).starts_with("paused"), "{}", status(&h));
}

#[test]
fn a_file_that_is_not_media_says_so() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "not a video").expect("a file");
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(h.state_mut().set_page("Media", Box::new(MediaPage::opening(&path, Some(out)))));
    h.run_steps(6);
    assert!(label(&h, &format!("{}", path.display())).is_some(), "the failure names the file");
}

#[test]
fn a_click_on_the_media_lane_seeks_and_the_frame_follows() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    recording(&path, 12);
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(h.state_mut().set_page("Media", Box::new(MediaPage::opening(&path, Some(out)))));
    h.run_steps(6);
    h.get_by_label(LANE_LABEL).click();
    h.run_steps(3);
    let (at, _) = read(&h);
    assert!((1.0..11.0).contains(&at), "a click inside the window put the playhead inside it: {at}");
    let want = (read(&h).0 * FPS as f64) as u64;
    let (at, frame) = settle(&mut h, want);
    assert_eq!(frame, Some((at * FPS as f64) as u64), "the exact frame at {at} s shows after the seek");
}

/// Plays a long file on this PC's own sound device in real time, seeks by a click and watches follow turn pages:
/// `EVENTFULL_GALLERY_MEDIA=/path/to/long.mp4 cargo nextest run -p eventfull_gallery --run-ignored only --no-capture plays_a_long`.
#[test]
#[ignore = "plays EVENTFULL_GALLERY_MEDIA on this PC's sound device; run it by hand"]
fn plays_a_long_recording_on_this_pcs_device() {
    let path = std::path::PathBuf::from(std::env::var_os("EVENTFULL_GALLERY_MEDIA").expect("a media file in EVENTFULL_GALLERY_MEDIA"));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(h.state_mut().set_page("Media", Box::new(MediaPage::opening(&path, None))));
    h.run_steps(10);
    std::thread::sleep(Duration::from_millis(500));
    h.run_steps(3);
    eprintln!("opened: {}", status(&h));
    h.key_press(Key::Space);
    let started = std::time::Instant::now();
    let mut next_s = 1;
    while started.elapsed() < Duration::from_secs(14) {
        h.run_steps(1);
        std::thread::sleep(Duration::from_millis(16));
        if started.elapsed().as_secs() >= next_s {
            eprintln!("{:>2} s of the wall: {} | {}", next_s, status(&h), window_of(&h));
            next_s += 1;
        }
    }
    let (at, _) = read(&h);
    assert!((at - 14.0).abs() < 0.6, "14 s of the wall played about 14 s of the file: {at}");
    let lane = h.get_by_label(LANE_LABEL).rect();
    // a click while playing: the page repaints for ever, so each step is a step
    let at = egui::pos2(lane.left() + lane.width() * 0.1, lane.center().y);
    h.hover_at(at);
    h.run_steps(2);
    h.drag_at(at);
    h.run_steps(2);
    h.drop_at(at);
    h.run_steps(3);
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(5);
    let after = read(&h);
    eprintln!("after the click: {} | {}", status(&h), window_of(&h));
    assert!((after.0 - 14.0).abs() > 1.0, "the click moved the playhead: {after:?}");
    std::thread::sleep(Duration::from_secs(2));
    h.run_steps(3);
    eprintln!("two seconds on: {} | {}", status(&h), window_of(&h));
    h.key_press(Key::K);
    h.run_steps(3);
    assert!(status(&h).starts_with("paused"), "{}", status(&h));
}

/// The timeline's window readout, `z2 · 58.2 s + 2 s`, as the labels show it.
fn window_of(h: &H) -> String {
    label(h, "z").unwrap_or_default()
}

/// A click at `along` of the media lane's width while the page plays: it repaints for ever, so each step is a frame.
fn click_playing(h: &mut H, along: f32) {
    let lane = h.get_by_label(LANE_LABEL).rect();
    let at = egui::pos2(lane.left() + lane.width() * along, lane.center().y);
    h.hover_at(at);
    h.run_steps(1);
    h.drag_at(at);
    h.run_steps(1);
    h.drop_at(at);
    h.run_steps(2);
}

/// A tenth of a second of the wall with its sound heard, and two frames.
fn play_step(h: &mut H, wall: &ManualPlayClock, out: &FakeAudioOut) {
    wall.step(FloatSecs::of(STEP_S));
    out.play(STEP_SAMPLES);
    h.run_steps(2);
}

/// 18dec-1810: clicks on the media lane while it plays, follow on: before the sound is heard, while the playhead joins
/// it, once joined, and right after another click. Each puts the playhead under the pointer and play goes on from
/// there; none snaps back to where it played before.
#[test]
fn a_click_while_playing_moves_the_playhead_every_time() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    recording(&path, 12);
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let wall = ManualPlayClock::new();
    let page = MediaPage::opening(&path, Some(Arc::clone(&out) as Arc<dyn AudioOut>)).with_wall(Arc::new(wall.clone()));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(h.state_mut().set_page("Media", Box::new(page)));
    h.run_steps(6);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(status(&h).starts_with("playing 1×"), "{}", status(&h));
    // steps of play before each click: none (the sound not heard yet), a few (joining), many (joined), none again
    for (k, before) in [0, 3, 20, 0, 1, 0].into_iter().enumerate() {
        for _ in 0..before {
            play_step(&mut h, &wall, &out);
        }
        let (from, _) = read(&h);
        // follow holds the playhead in the window's middle: ahead and back of it, within the file
        let along = if k % 2 == 0 { 0.65 } else { 0.3 };
        click_playing(&mut h, along);
        let (at, _) = read(&h);
        assert!((at - from).abs() > 0.2, "click {k} at {along} of the lane moved the playhead from {from}: {at}");
        let mut last = at;
        for step in 0..6 {
            play_step(&mut h, &wall, &out);
            let (now, _) = read(&h);
            assert!(
                now >= last - NEAR_S && now - last <= STEP_S * (1.0 + SLEW) + NEAR_S,
                "click {k}, step {step}: the playhead went from {last} to {now}, the click put it at {at}, it played at {from}"
            );
            last = now;
        }
        assert!(status(&h).starts_with("playing 1×"), "click {k}: still playing: {}", status(&h));
    }
}
