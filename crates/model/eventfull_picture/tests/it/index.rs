//! The keys of a frame index: frame 0 and the keyframes after it, answered from memory.

use core::task::Poll;

use eventfull_picture::{FixedRate, FrameIndex, FrameList, IndexedFrame, KeyRef};
use eventfull_time::{Period, Ratio64, SeriesTiming, Tick, Ticks};

fn fixed(len: u64, keyframe_every: u64) -> FixedRate {
    let period = Period::new(Ratio64::new(10, 1).expect("a fraction"));
    FixedRate {
        timing: SeriesTiming { start: Tick(100), period },
        len,
        keyframe_every,
    }
}

#[test]
fn a_fixed_rate_index_has_a_key_every_keyframe_spacing() {
    let index = fixed(100, 30);
    assert_eq!(index.poll_keys_len(), Poll::Ready(Some(4)), "frames 0, 30, 60 and 90");
    assert_eq!(index.poll_key(2), Poll::Ready(Some(KeyRef { index: 2, ordinal: 60, start: Tick(700) })));
    assert_eq!(index.poll_key(4), Poll::Ready(None));
    assert_eq!(index.poll_key_at(Tick(699)).map(|k| k.map(|k| k.ordinal)), Poll::Ready(Some(30)));
    assert_eq!(index.poll_key_at(Tick(700)).map(|k| k.map(|k| k.ordinal)), Poll::Ready(Some(60)));
    assert_eq!(index.poll_key_at(Tick(99)), Poll::Ready(None), "before frame 0");
    assert_eq!(
        index.poll_key_at(Tick(1_000_000)).map(|k| k.map(|k| k.index)),
        Poll::Ready(Some(3)),
        "past the end: the last"
    );
    let every = fixed(10, 0);
    assert_eq!(every.poll_keys_len(), Poll::Ready(Some(10)), "unspaced: every frame a key");
    assert_eq!(every.poll_frame(3), Poll::Ready(every.frame(3)));
    assert_eq!(every.poll_ordinal_at(Tick(135)), Poll::Ready(Some(3)));
}

#[test]
fn a_frame_list_keys_frame_0_and_its_keyframes() {
    let mut list = FrameList::new();
    for (i, keyframe) in (0_i64..).zip([false, false, true, false, true, false]) {
        let frame = IndexedFrame { start: Tick(i * 10), keyframe, offset: None };
        list.push(frame, Ticks(10)).expect("in order");
    }
    assert_eq!(list.poll_keys_len(), Poll::Ready(Some(3)), "frame 0 though not a keyframe, then frames 2 and 4");
    let ordinals: Vec<u64> = (0..4).filter_map(|i| list.key(i)).map(|k| k.ordinal).collect();
    assert_eq!(ordinals, [0, 2, 4]);
    assert_eq!(list.poll_key_at(Tick(35)), Poll::Ready(Some(KeyRef { index: 1, ordinal: 2, start: Tick(20) })));
    assert_eq!(list.poll_key_at(Tick(-1)), Poll::Ready(None));
    assert_eq!(list.poll_key_at(Tick(500)).map(|k| k.map(|k| k.index)), Poll::Ready(Some(2)));
}
