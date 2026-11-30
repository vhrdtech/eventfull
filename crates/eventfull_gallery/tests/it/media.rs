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
use exact_units::Millis;

use crate::gallery;
use crate::panel::{H, label};

const RATE: u32 = 48_000;
const LATENCY: u64 = 480;
const FPS: u64 = 30;
/// A tenth of a second of sound.
const STEP_SAMPLES: usize = 4_800;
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
fn the_playhead_follows_the_sound_the_player_hears() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    recording(&path, 12);
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let mut h = gallery(Settings { page: "Media".to_owned(), ..Settings::default() });
    assert!(
        h.state_mut()
            .set_page("Media", Box::new(MediaPage::opening(&path, Some(Arc::clone(&out) as Arc<dyn AudioOut>))))
    );
    h.run_steps(6);
    let first = status(&h);
    assert!(first.starts_with("paused"), "{first}");
    assert!(first.contains("of 12.0"), "{first}");

    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(status(&h).starts_with("playing 1×"), "{}", status(&h));
    assert_eq!(read(&h).0, 0.0, "no sound taken yet: the playhead has not moved");

    // each tenth of a second of sound taken (the feed holds half a second ahead at most) moves the playhead by it, the
    // device's latency behind, and the picture follows
    let mut taken = 0u64;
    for step in 1..=110u64 {
        out.play(STEP_SAMPLES);
        taken += STEP_SAMPLES as u64;
        let heard = (taken - LATENCY) as f64 / f64::from(RATE);
        let want = (heard * FPS as f64) as u64;
        let (at, frame) = settle(&mut h, want);
        assert!((at - heard).abs() < 0.002, "after {step} steps of sound: playhead {at}, heard {heard}");
        assert_eq!(frame, Some(want), "the frame on screen is the heard one at {heard}");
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
