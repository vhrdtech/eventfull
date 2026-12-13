//! Fast play over a fast video: a 2 fps proxy of the generated 30 fps video, every frame of it on screen above 2
//! times, the video's keyframes past its end, the video again at 1 and 2 times and once paused.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_picture::FixedRate;
use eventfull_player::{FastVideo, OnScreen, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_time::{ClockKey, FloatSecs, Tick};
use eventfull_view::frames::{FrameSource, PictureSize};
use eventfull_view::{ManualPlayClock, Speed};

use crate::fakes::{self, GOP, Log, Sound, Video, ordinal_of};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(60);
const STEP_S: f64 = 1.0 / 120.0;
/// Ten seconds of the video.
const FRAMES: u64 = 300;
const PROXY_FPS: u32 = 2;
/// Frames of the proxy that cover all ten seconds.
const PROXY_FRAMES: u64 = 20;
/// A keyframe every two seconds of the proxy.
const PROXY_GOP: u64 = 4;

struct Rig {
    player: Player,
    wall: ManualPlayClock,
    /// What the video's readers decoded.
    log: Log,
    /// What the fast video's reader decoded.
    fast_log: Log,
    index: FixedRate,
    proxy: FixedRate,
}

fn proxy(len: u64, log: &Log) -> FastVideo<Video> {
    proxy_at(len, PROXY_FPS, log)
}

/// A fast video `len` frames long at `fps`, a keyframe every two seconds.
fn proxy_at(len: u64, fps: u32, log: &Log) -> FastVideo<Video> {
    let index = fakes::index_at(len, fps, 2 * u64::from(fps));
    FastVideo { video: Video::at(index, fps, log), index: Arc::new(index) }
}

/// A player of the video without sound, the fast video `proxy_len` frames long, or none.
fn rig(proxy_len: Option<u64>) -> Rig {
    rig_at(proxy_len.map(|len| (len, PROXY_FPS)))
}

/// A player of the video without sound, the fast video `(frames, fps)`, or none.
fn rig_at(fast: Option<(u64, u32)>) -> Rig {
    let (log, fast_log) = (Log::default(), Log::default());
    let video = Video::new(FRAMES, &log);
    let index = video.index;
    let wall = ManualPlayClock::new();
    let player = Player::new(PlayerInput::<_, Sound> {
        video: Some(VideoInput {
            video,
            thumbs: None,
            index: Some(Arc::new(index)),
            fast: fast.map(|(len, fps)| proxy_at(len, fps, &fast_log)),
        }),
        sound: None,
        out: None,
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    let mut r = Rig {
        player,
        wall,
        log,
        fast_log,
        index,
        proxy: fast.map_or(fakes::index_at(PROXY_FRAMES, PROXY_FPS, PROXY_GOP), |(len, fps)| {
            fakes::index_at(len, fps, 2 * u64::from(fps))
        }),
    };
    assert!(r.player.wait_ready(WAIT));
    r
}

impl Rig {
    fn step(&mut self) {
        self.wall.step(FloatSecs::of(STEP_S));
        assert!(self.player.wait_ready(WAIT), "the picture readers caught up");
    }

    fn shown(&self) -> OnScreen {
        self.player.on_screen().expect("a frame on screen").clone()
    }

    /// The video's frame at the clock.
    fn want(&mut self) -> u64 {
        let t = self.player.position();
        self.index.ordinal_at(t).expect("inside the video")
    }

    /// The fast video's frame on screen is the one at the clock: its own picture, standing for the video's frames it
    /// spans.
    fn check_fast(&mut self) -> u64 {
        let want = self.want();
        let shown = self.shown();
        assert!(shown.fast, "the fast video's picture at frame {want}");
        let own = self.proxy.ordinal_at(shown.start).expect("a frame of the fast video");
        assert_eq!(ordinal_of(&shown.picture), own, "the picture is its frame's");
        assert!(
            shown.stands_for(want),
            "fast frame {own} stands for {}..={}, not the clock's {want}",
            shown.ordinal,
            shown.last
        );
        own
    }

    fn decoded(log: &Log) -> Vec<u64> {
        log.decoded.lock().expect("not poisoned").clone()
    }

    fn clear(&self) {
        self.log.decoded.lock().expect("not poisoned").clear();
        self.fast_log.decoded.lock().expect("not poisoned").clear();
    }

    fn seek(&mut self, t: Tick) {
        self.player.pause();
        self.player.seek(t);
        assert!(self.player.wait_ready(WAIT));
    }
}

#[test]
fn above_two_times_every_frame_of_the_fast_video_shows() {
    let mut r = rig(Some(PROXY_FRAMES));
    for (times, from) in [(4, S), (8, S), (-4, 9 * S), (-8, 9 * S)] {
        r.seek(Tick(from));
        r.clear();
        r.player.play(Speed::new(times).expect("a speed"));
        let mut seen = BTreeSet::new();
        for _ in 0..60 {
            r.step();
            seen.insert(r.check_fast());
        }
        let (first, last) = (seen.first().copied().expect("one"), seen.last().copied().expect("one"));
        assert_eq!(seen.len() as u64, last - first + 1, "{times}x: every fast frame from {first} to {last}: {seen:?}");
        let moved_s = 60.0 * STEP_S * f64::from(times.unsigned_abs());
        assert!((last - first) as f64 >= moved_s * f64::from(PROXY_FPS) - 1.0, "{times}x: {seen:?} over {moved_s} s");
        assert_eq!(Rig::decoded(&r.log), Vec::<u64>::new(), "{times}x: no frame of the video decodes");
    }
}

#[test]
fn at_one_and_two_times_the_video_plays() {
    let mut r = rig(Some(PROXY_FRAMES));
    for (times, from) in [(1, S), (2, S), (-1, 9 * S), (-2, 9 * S)] {
        r.seek(Tick(from));
        r.clear();
        r.player.play(Speed::new(times).expect("a speed"));
        for _ in 0..30 {
            r.step();
            let (want, shown) = (r.want(), r.shown());
            assert!(!shown.fast, "{times}x: the video's frame");
            assert!(
                shown.ordinal.abs_diff(want) <= 1,
                "{times}x: frame {} within one of the clock's {want}",
                shown.ordinal
            );
        }
        assert_eq!(Rig::decoded(&r.fast_log), Vec::<u64>::new(), "{times}x: the fast video rests");
    }
}

#[test]
fn past_the_fast_videos_end_the_keyframes_show_and_back() {
    // the fast video covers the first five seconds
    let mut r = rig(Some(PROXY_FRAMES / 2));
    let end = Tick(5 * S);
    r.seek(Tick(4 * S));
    r.clear();
    r.player.play(Speed::new(8).expect("a speed"));
    for _ in 0..30 {
        r.step();
        if r.player.position() < end {
            r.check_fast();
        } else {
            let shown = r.shown();
            if !shown.fast {
                assert!(shown.keyframe, "a keyframe past the fast video's end: {}", shown.ordinal);
            }
        }
    }
    assert!(r.player.position() > Tick(end.0 + S / 2), "played past the fast video");
    let shown = r.shown();
    assert!(!shown.fast && shown.keyframe, "the video's keyframes past the fast video: {shown:?}");
    let d = Rig::decoded(&r.log);
    assert!(!d.is_empty() && d.iter().all(|o| o % GOP == 0), "keyframes only: {d:?}");

    r.player.play(Speed::new(-8).expect("a speed"));
    for _ in 0..30 {
        r.step();
    }
    assert!(r.player.position() < Tick(end.0 - S / 2), "played back into the fast video");
    r.check_fast();
}

#[test]
fn a_pause_after_fast_play_shows_the_videos_frame() {
    let mut r = rig(Some(PROXY_FRAMES));
    r.player.play(Speed::new(8).expect("a speed"));
    for _ in 0..20 {
        r.step();
    }
    r.check_fast();
    r.player.pause();
    assert!(r.player.wait_ready(WAIT));
    let (want, shown) = (r.want(), r.shown());
    assert!(!shown.fast, "the video's own frame once paused");
    assert_eq!(shown.ordinal, want, "the frame at the playhead");
    assert_eq!(ordinal_of(&shown.picture), want);
}

#[test]
fn the_frame_source_gives_the_fast_picture_for_each_frame_it_stands_for() {
    let mut r = rig(Some(PROXY_FRAMES));
    let frames = r.player.frames().expect("a player with video");
    r.player.play(Speed::new(4).expect("a speed"));
    for _ in 0..20 {
        r.step();
    }
    r.check_fast();
    let shown = r.shown();
    assert_eq!(shown.last - shown.ordinal + 1, 15, "half a second of the 30 fps video");
    for o in shown.ordinal..=shown.last {
        let full = frames.picture(o, PictureSize::Full).expect("the fast picture");
        assert!(Arc::ptr_eq(&full, &shown.picture), "frame {o}: the picture on screen");
    }
}

#[test]
fn of_two_fast_frames_standing_for_a_frame_the_frame_source_gives_the_later() {
    // at 12 fps over 30 fps a fast frame's span ends inside a frame of the video, which the next fast frame starts:
    // both stand for it, and the later picture is the nearer one, in either direction of play
    let mut r = rig_at(Some((120, 12)));
    let frames = r.player.frames().expect("a player with video");
    for (times, from) in [(8, S), (-8, 9 * S)] {
        r.seek(Tick(from));
        r.player.play(Speed::new(times).expect("a speed"));
        for _ in 0..30 {
            r.step();
            let shown = r.shown();
            assert!(shown.fast, "{times}x: the fast video's picture");
            for o in shown.ordinal..=shown.last {
                let full = frames.picture(o, PictureSize::Full).expect("the fast picture");
                let own = r.proxy.ordinal_at(shown.start).expect("a frame of the fast video");
                assert!(
                    ordinal_of(&full) >= own,
                    "{times}x, frame {o}: fast frame {} before the {own} on screen",
                    ordinal_of(&full)
                );
            }
        }
    }
}

/// Sources of `log` dropped.
fn dropped(log: &Log) -> u32 {
    *log.dropped.lock().expect("not poisoned")
}

/// Waits until `count` sources of `log` are dropped, their readers' threads ended.
fn await_dropped(log: &Log, count: u32) {
    let deadline = Instant::now() + WAIT;
    while dropped(log) < count {
        assert!(Instant::now() < deadline, "the reader ended");
        std::thread::yield_now();
    }
}

#[test]
fn a_fast_video_given_later_takes_over_and_replaces_the_one_before() {
    let mut r = rig(None);
    r.player.play(Speed::new(8).expect("a speed"));
    for _ in 0..10 {
        r.step();
    }
    let shown = r.shown();
    assert!(!shown.fast && shown.keyframe, "without a fast video, keyframes");
    assert!(!r.player.has_fast());

    r.player.give_fast(proxy(PROXY_FRAMES, &r.fast_log)).expect("its reader starts");
    for _ in 0..10 {
        r.step();
    }
    r.check_fast();

    let later = Log::default();
    r.player.give_fast(proxy(PROXY_FRAMES, &later)).expect("its reader starts");
    await_dropped(&r.fast_log, 1);
    let before = Rig::decoded(&r.fast_log).len();
    for _ in 0..10 {
        r.step();
    }
    r.check_fast();
    assert_eq!(Rig::decoded(&r.fast_log).len(), before, "the replaced fast video decodes no more");
    assert!(!Rig::decoded(&later).is_empty(), "the new one decodes");

    assert_eq!(dropped(&r.log), 0);
    drop(r.player);
    assert_eq!(dropped(&later), 1, "the fast reader's source dropped with the player");
    assert_eq!(dropped(&r.log), 1, "and the video's");
}

#[test]
fn the_fast_video_stops_at_the_start_in_reverse() {
    let mut r = rig(Some(PROXY_FRAMES));
    r.seek(Tick(S));
    r.player.play(Speed::new(-8).expect("a speed"));
    for _ in 0..40 {
        r.step();
    }
    assert_eq!(r.player.speed(), None, "paused at the start");
    assert!(r.player.wait_ready(WAIT));
    let shown = r.shown();
    assert_eq!((shown.ordinal, shown.fast), (0, false), "the video's first frame");
}

#[test]
fn a_drag_shows_the_fast_video_and_decodes_the_video_once_where_it_stops() {
    let mut r = rig(Some(PROXY_FRAMES));
    r.clear();
    let settle_s = f64::from(PlayerSettings::default().scrub_settle.get()) / 1000.0;
    let mut previews = 0;
    for o in (20..=250).step_by(10) {
        let t = r.index.frame(o).expect("inside").span.start();
        r.player.scrub(t);
        let deadline = Instant::now() + WAIT;
        // the fast video's picture shows without the wall clock moving
        while !r.player.update().is_some_and(|f| f.fast && f.stands_for(o)) {
            assert!(Instant::now() < deadline, "the fast video's picture for frame {o}");
            std::thread::yield_now();
        }
        previews += 1;
        r.wall.step(FloatSecs::of(1.0 / 60.0));
    }
    assert_eq!(Rig::decoded(&r.log), Vec::<u64>::new(), "while it drags, no frame of the video decodes");
    r.wall.step(FloatSecs::of(settle_s));
    assert!(r.player.wait_ready(WAIT));
    let shown = r.shown();
    assert_eq!((shown.ordinal, shown.fast, shown.stand_in), (250, false, false), "the frame where it stopped");
    assert_eq!(Rig::decoded(&r.log), [250], "the video decodes one frame for the whole drag");
    assert_eq!(previews, 24);
}
