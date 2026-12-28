//! The player's marks: a decode span a frame and a seek span a seek, none while marks are off.

use eventfull_player::Player;
use eventfull_view::Speed;
use eventfull_view::frames::{FrameSource, PictureSize};
use logweaver_marks::fakes::{Collect, Owned};
use logweaver_marks::{Drain, Filter, Level, set_filter};

use crate::play::{Rig, WAIT, at, rig};

/// Seeks while paused, one thumbnail, then plays the last frames to the end.
fn session() -> Rig {
    let mut r = rig(true);
    for frame in [10, 100, 297] {
        r.player.seek(at(frame));
        assert!(r.player.wait_ready(WAIT), "the frame of the seek is there");
    }
    let frames = r.player.frames().expect("a player with video");
    let thumb = PictureSize::Thumb { height_px: 40 };
    while frames.picture(5, thumb).is_none() {
        r.repainted.recv_timeout(WAIT).expect("a repaint when a thumbnail arrives");
    }
    r.player.play(Speed::FORWARD);
    // the last frame is queued once the reader reaches the end; the player pauses there
    while playing(&r.player) {
        r.step();
    }
    r
}

fn playing(player: &Player) -> bool {
    player.speed().is_some()
}

/// The `frames` argument of every span of `name`, or 1 where it has none.
fn spans(sink: &Collect, name: &str) -> Vec<u64> {
    sink.marks
        .iter()
        .filter(|m| logweaver_marks::callsite(m.callsite).is_some_and(|c| c.name() == name))
        .map(|m| {
            m.args
                .iter()
                .find_map(|(field, value)| match value {
                    Owned::U64(n) if *field == 0 => Some(*n),
                    _ => None,
                })
                .unwrap_or(1)
        })
        .collect()
}

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

#[test]
fn a_decode_span_a_frame_and_a_seek_span_a_seek() {
    set_filter(Filter::up_to(Level::Trace));
    let r = session();
    let sink = drained();
    let decoded = r.log.decoded.lock().expect("not poisoned").len();
    let with_a_frame = spans(&sink, "player.decode.picture").into_iter().filter(|&n| n == 1).count();
    assert_eq!(with_a_frame, decoded, "a span for each frame decoded");
    // the seek of a new player, then the three
    assert_eq!(spans(&sink, "player.seek").len(), 4, "a span for each seek");
    let thumbs: u64 = spans(&sink, "player.decode.thumb").into_iter().sum();
    assert_eq!(thumbs, r.log.thumbs.lock().expect("not poisoned").len() as u64, "each thumbnail is in a span");
    assert!(!spans(&sink, "player.decode.sound").is_empty(), "sound is read under spans");
    let gauges: Vec<&str> = sink.gauges.iter().map(|(_, name, _)| *name).collect();
    for name in ["player.queue.pictures", "player.queue.sound", "player.queue.thumbs"] {
        assert!(gauges.contains(&name), "{name} is read at a drain: {gauges:?}");
    }
}

#[test]
fn marks_off_record_nothing() {
    set_filter(Filter::OFF);
    let _r = session();
    let sink = drained();
    assert!(sink.marks.is_empty(), "no mark while off: {:?}", sink.marks);
}
