//! An index that has read a part of its keys answers what one that read them all does, or pending: never another
//! number. On faulty streams, while the run grows, with a cut, with a backfill run, with damaged keys and with wrong ones.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, sync_channel};
use std::task::Poll;

use eventfull_core::{CallOwned, CutOwned, Frontier, Key, Reach, RunId, Stretch};
use eventfull_packets::synth::{self, Faults, Stream};
use eventfull_packets::{KEYS, KeyAt, Keys, PACKETS, PacketWriter, TapeFrames, TrackFile};
use eventfull_picture::{FrameIndex, FrameList, KeyRef};
use eventfull_store::{CloseAs, EventsWriter, Store, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

use crate::common;

const PAYLOAD: [u8; 48] = [0; 48];

/// Packets between two seals: a few keys a chunk.
const SEAL_PACKETS: usize = 40;

/// What an index gives that was read whole: a scan of every packet, and every key's number.
struct Whole {
    frames: FrameList,
    keys: Vec<KeyRef>,
}

fn whole(store: &Store, run: RunId, ended: bool) -> Whole {
    let (video, _) = common::defs();
    let mut file = TrackFile::open(store, run, video.packets_id()).expect("the track");
    let frames = synth::scan(&mut file, ended).expect("the scan");
    let read = Keys::read(store, run, video.keys_id().expect("a keys track")).expect("the keys");
    let placed_to = frames.len().checked_sub(1).and_then(|last| frames.frame(last)).map(|f| f.span.start());
    let anchors = read
        .all()
        .iter()
        .filter(|k| k.key.item < file.items() && placed_to.is_some_and(|to| k.at <= to))
        .filter_map(|k| Some((k.key.ordinal.filter(|o| *o > 0)?, k.at)));
    let first = frames.frame(0).map(|f| (0, f.span.start()));
    let keys = first
        .into_iter()
        .chain(anchors)
        .zip(0..)
        .map(|((ordinal, start), index)| KeyRef { index, ordinal, start })
        .collect();
    Whole { frames, keys }
}

fn open(store: &Arc<Store>, run: RunId) -> TapeFrames {
    let (video, _) = common::defs();
    TapeFrames::open(Arc::clone(store), run, common::ids(&video)).expect("open the index")
}

/// Every answer `index` gives without a read against `whole`'s: the same, or pending. How many are pending.
fn pending(index: &TapeFrames, whole: &Whole, what: &str) -> usize {
    let mut pending = 0;
    assert_eq!(index.len(), whole.frames.len(), "{what}: frames");
    for o in 0..=whole.frames.len() {
        match index.poll_frame(o) {
            Poll::Ready(f) => assert_eq!(f, whole.frames.frame(o), "{what}: frame {o}"),
            Poll::Pending => pending += 1,
        }
    }
    let starts = (0..whole.frames.len()).filter_map(|o| whole.frames.frame(o)).map(|f| f.span.start().0);
    for t in starts.flat_map(|s| [s - 1, s, s + 1]).map(Tick) {
        match index.poll_ordinal_at(t) {
            Poll::Ready(o) => assert_eq!(o, whole.frames.ordinal_at(t), "{what}: the frame at {}", t.0),
            Poll::Pending => pending += 1,
        }
        match index.poll_key_at(t) {
            Poll::Ready(k) => {
                let n = whole.keys.partition_point(|k| k.start <= t);
                let want = n.checked_sub(1).map(|i| whole.keys[i]);
                assert_eq!(k, want, "{what}: the key at {}", t.0);
            }
            Poll::Pending => pending += 1,
        }
    }
    for i in 0..=whole.keys.len() {
        match index.poll_key(i as u64) {
            Poll::Ready(k) => assert_eq!(k, whole.keys.get(i).copied(), "{what}: key {i}"),
            Poll::Pending => pending += 1,
        }
    }
    match index.poll_keys_len() {
        Poll::Ready(n) => assert_eq!(n, Some(whole.keys.len() as u64), "{what}: keys"),
        Poll::Pending => pending += 1,
    }
    pending
}

/// Blocking calls far apart, every answer checked after each: the parts of the keys are read in no order.
fn by_calls(index: &TapeFrames, whole: &Whole, what: &str) {
    let len = whole.frames.len();
    for eighths in [4, 1, 6, 0, 7] {
        let o = len * eighths / 8;
        assert_eq!(index.frame(o), whole.frames.frame(o), "{what}: frame {o}");
        let t = whole.frames.frame(len * (7 - eighths) / 8).expect("a frame").span.start();
        assert_eq!(index.ordinal_at(t), whole.frames.ordinal_at(t), "{what}: the frame at {}", t.0);
        pending(index, whole, what);
    }
}

/// `index`'s reader thread started; what it tells.
fn reading(index: &TapeFrames) -> Receiver<()> {
    let (ready, told) = sync_channel(1024);
    index.start_reader(Some(Arc::new(move || _ = ready.try_send(())))).expect("the reader starts");
    told
}

/// Every answer checked after each read, until none is pending.
fn by_reader(index: &TapeFrames, told: &Receiver<()>, whole: &Whole, what: &str) {
    while pending(index, whole, what) > 0 {
        told.recv_timeout(common::WAIT_MAX).expect("the reader reads what is pending");
    }
    assert!(index.fault().is_none(), "{what}: {:?}", index.fault());
}

/// Both ways of reading a run, each by an index of its own.
fn same_as_whole(store: &Arc<Store>, run: RunId, whole: &Whole, what: &str) {
    let index = open(store, run);
    by_calls(&index, whole, what);
    let index = open(store, run);
    by_reader(&index, &reading(&index), whole, what);
}

fn stream(seed: u64, faults: Faults) -> Stream {
    Stream {
        b_frames: seed % 4,
        faults,
        seed,
        ..Stream::at_fps(900, 60, [12, 7, 30][(seed % 3) as usize])
    }
}

fn faults(seed: u64) -> Faults {
    let rate = |k: u64| u32::try_from((seed * 7 + k * 13) % 60).expect("small");
    Faults {
        frameless: rate(1),
        late: rate(2),
        twice: rate(3),
        far: rate(4) / 4,
        crossing: rate(5) * 8,
        leading: rate(6) * 8,
        no_duration: rate(7),
    }
}

/// A writer of the video's tracks of run `w`.
fn video_writer(w: &mut StoreWriter) -> PacketWriter {
    let (video, _) = common::defs();
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    PacketWriter::new(w.id(), packets, Some(keys))
}

/// `s` in a closed run of `store`, sealed every [SEAL_PACKETS].
fn written(store: &Store, s: &Stream) -> RunId {
    let mut w = common::begin(store, common::options(4_096, 1_000_000));
    let mut pw = video_writer(&mut w);
    let params = s.params();
    for (i, p) in s.packets().iter().enumerate() {
        pw.push(&synth::packet_in(&params, p, &PAYLOAD)).expect("push");
        if i % SEAL_PACKETS == SEAL_PACKETS - 1 {
            pw.seal().expect("seal");
        }
    }
    pw.finish().expect("finish");
    drop(pw);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

fn keys_of(store: &Store, run: RunId) -> Vec<KeyAt> {
    let (video, _) = common::defs();
    Keys::read(store, run, video.keys_id().expect("a keys track")).expect("the keys").all().to_vec()
}

/// Cut the keys of run `run` from the `from`-th of `keys` to the `to`-th, as recorded now.
fn cut_keys(store: &Store, run: RunId, keys: &[KeyAt], (from, to): (usize, usize)) {
    let (video, _) = common::defs();
    let reach = Reach { start: keys[from].at, end: Some(keys[to].at) };
    let frontier = Some(Frontier { next: keys.len() as u64, backfill: None });
    let track = video.keys_id().expect("a keys track");
    let cut = CutOwned {
        run,
        stretches: vec![Stretch { track, reach, frontier }],
        why: None,
    };
    store.call(CallOwned::Cut(cut)).expect("cut");
}

#[test]
fn a_part_of_the_keys_gives_the_whole_index_answers() {
    for seed in 0..9 {
        let dir = tempfile::tempdir().expect("scratch");
        let store = common::store(dir.path());
        let s = stream(seed, if seed < 3 { Faults::default() } else { faults(seed) });
        let run = written(&store, &s);
        let whole = whole(&store, run, true);
        assert!(whole.keys.len() > 8, "{s:?}: {} keys", whole.keys.len());
        assert!(pending(&open(&store, run), &whole, "opened") > 0, "{s:?}: the opening reads a part");
        same_as_whole(&store, run, &whole, &format!("{s:?}"));
    }
}

#[test]
fn a_run_that_grows_and_is_cut_gives_the_whole_index_answers() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = common::store(dir.path());
    let s = stream(4, Faults { leading: 200, crossing: 200, ..Faults::default() });
    let (packets, params) = (s.packets(), s.params());
    let mut w = common::begin(&store, common::options(4_096, 1_000_000));
    let run = w.id();
    let mut pw = video_writer(&mut w);
    let mut chunks = packets.chunks(SEAL_PACKETS);
    let mut write = |pw: &mut PacketWriter, n: usize| {
        for p in chunks.by_ref().take(n).flatten() {
            pw.push(&synth::packet_in(&params, p, &PAYLOAD)).expect("push");
        }
        pw.seal().expect("seal");
    };
    for _ in 0..4 {
        write(&mut pw, 1);
    }
    // one that reads by calls and one with a reader, both open while the run grows
    let (by_call, read) = (open(&store, run), open(&store, run));
    let told = reading(&read);
    for step in 0..6 {
        write(&mut pw, 1);
        let whole = whole(&store, run, false);
        for index in [&by_call, &read] {
            index.refresh().expect("refresh");
        }
        by_calls(&by_call, &whole, &format!("grown {step}"));
        by_reader(&read, &told, &whole, &format!("grown {step}, by the reader"));
        same_as_whole(&store, run, &whole, &format!("opened at {step}"));
    }

    // a cut after an index opened leaves its keys, as one read whole at its opening keeps them; the next opening has
    // fewer, and the same frames
    let before = open(&store, run);
    let (whole_before, keys) = (whole(&store, run, false), keys_of(&store, run));
    cut_keys(&store, run, &keys, (3, keys.len() / 2));
    let cut = whole(&store, run, false);
    assert!(
        cut.keys.len() + 3 < whole_before.keys.len(),
        "{} of {} keys",
        cut.keys.len(),
        whole_before.keys.len()
    );
    by_calls(&before, &whole_before, "opened before the cut");
    by_reader(&before, &reading(&before), &whole_before, "opened before the cut");
    same_as_whole(&store, run, &cut, "opened after the cut");

    let after = open(&store, run);
    write(&mut pw, usize::MAX);
    pw.finish().expect("finish");
    drop(pw);
    w.close(CloseAs::Closed).expect("close");
    after.refresh().expect("refresh");
    let whole = whole(&store, run, true);
    by_reader(&after, &reading(&after), &whole, "opened after the cut, then grown to the end");
    same_as_whole(&store, run, &whole, "closed");
}

fn push_key(keys: &mut EventsWriter, k: &KeyAt, run: RunId) {
    let mut buf = [0; 64];
    let bytes = Key { run, ..k.key }.to_ww_bytes(&mut buf).expect("a key's bytes").to_vec();
    keys.push(k.at, k.at, 0, &bytes).expect("push a key");
}

/// The packets of `s` in a run being written, and its keys' writer, none pushed; the keys as a run of `s` has them.
fn without_keys(store: &Store, s: &Stream) -> (StoreWriter, EventsWriter, Vec<KeyAt>) {
    let keys = {
        let dir = tempfile::tempdir().expect("scratch");
        let keyed = common::store(dir.path());
        keys_of(&keyed, written(&keyed, s))
    };
    let (video, _) = common::defs();
    let mut w = common::begin(store, common::options(4_096, 1_000_000));
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let writer = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    let mut pw = PacketWriter::new(w.id(), packets, None);
    let params = s.params();
    for p in s.packets() {
        pw.push(&synth::packet_in(&params, &p, &PAYLOAD)).expect("push");
    }
    pw.finish().expect("finish");
    (w, writer, keys)
}

#[test]
fn keys_that_came_late_give_the_whole_index_answers() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = common::store(dir.path());
    let (mut w, mut writer, keys) = without_keys(&store, &stream(3, Faults::default()));
    let run = w.id();
    let mut opened = Vec::new();
    // every third key comes after the two that show after it: the backfill run takes it
    for (i, three) in keys.chunks(3).enumerate() {
        for k in three.iter().skip(1).chain(three.first()) {
            push_key(&mut writer, k, run);
        }
        writer.seal().expect("seal");
        if i % 5 == 0 {
            opened.push(open(&store, run));
        }
        // each index opened so far has read another part of the keys
        let whole = whole(&store, run, false);
        for (n, index) in opened.iter().enumerate() {
            index.refresh().expect("refresh");
            let far = whole.frames.len() * (n as u64 + 1) / 8;
            assert_eq!(index.frame(far), whole.frames.frame(far), "frame {far}");
            pending(index, &whole, &format!("index {n} after {i}"));
        }
    }
    drop(writer);
    w.close(CloseAs::Closed).expect("close");
    let held = store.read_relations(run).expect("the run");
    assert!(held.backfill().is_some(), "late keys make a backfill run");
    let whole = whole(&store, run, true);
    assert!(whole.keys.len() + 1 >= keys.len(), "{} of {} keys", whole.keys.len(), keys.len());
    same_as_whole(&store, run, &whole, "closed");
    for index in &opened {
        index.refresh().expect("refresh");
        by_reader(index, &reading(index), &whole, "opened while keys came late");
    }
}

/// Flip a byte of the `n`-th chunk of run `run`'s keys in the project under `root`; the tick it starts at.
fn hurt_keys(root: &Path, run: RunId, n: usize) -> i64 {
    let (video, _) = common::defs();
    let keys = video.keys_id().expect("a keys track");
    let chunk = {
        let store = common::store(root);
        let held = store.read_relations(run).expect("the run");
        let chunks = held.run().chain_of(keys).chunks(keys).expect("the chunks");
        *chunks.iter().nth(n).expect("the chunk")
    };
    let path = root.join("project.wwp");
    let mut bytes = std::fs::read(&path).expect("read the project");
    let at = usize::try_from(chunk.offset + u64::from(chunk.len) - 8).expect("small");
    bytes[at] ^= 0x20;
    std::fs::write(&path, bytes).expect("write the project");
    chunk.first_tick
}

#[test]
fn damaged_keys_end_the_numbers_and_leave_the_frames() {
    for n in [0, 6] {
        let dir = tempfile::tempdir().expect("scratch");
        let run = {
            let store = common::store(dir.path());
            let run = written(&store, &stream(1, Faults::default()));
            store.close().expect("close the project");
            run
        };
        let intact = whole(&common::store(dir.path()), run, true);
        let hurt = hurt_keys(dir.path(), run, n);
        let store = common::store(dir.path());
        let whole = whole(&store, run, true);
        // a read of all the keys ends at the damage
        assert!(whole.keys.iter().skip(1).all(|k| k.start.0 < hurt), "the keys before the damage");
        assert!(whole.keys.len() < intact.keys.len(), "{} of {} keys", whole.keys.len(), intact.keys.len());
        assert_eq!(whole.frames.len(), intact.frames.len(), "no packet is hurt");
        same_as_whole(&store, run, &whole, &format!("chunk {n} damaged"));
    }
}

#[test]
fn keys_that_disagree_are_told_and_leave_the_frames_about_them() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = common::store(dir.path());
    let (mut w, mut writer, keys) = without_keys(&store, &stream(0, Faults::default()));
    let run = w.id();
    let wrong = keys.len() / 2;
    for (i, k) in keys.iter().enumerate() {
        let mut k = *k;
        if i == wrong {
            // as high as the next one's: no order holds it
            k.key.ordinal = keys[i + 1].key.ordinal;
        }
        push_key(&mut writer, &k, run);
        writer.seal().expect("seal");
    }
    drop(writer);
    w.close(CloseAs::Closed).expect("close");
    let (video, _) = common::defs();
    let mut file = TrackFile::open(&store, run, video.packets_id()).expect("the track");
    let scan = synth::scan(&mut file, true).expect("the scan");
    let index = open(&store, run);
    let told = reading(&index);
    while index.poll_keys_len().is_pending() {
        told.recv_timeout(common::WAIT_MAX).expect("the reader meets the wrong key");
    }
    assert_eq!(index.poll_keys_len(), Poll::Ready(None), "the keys can't be counted");
    assert!(index.fault().is_some(), "why");
    for o in 0..scan.len() {
        assert_eq!(index.frame(o), scan.frame(o), "frame {o}");
    }
    let before = keys[wrong - 1];
    let got = index.poll_key_at(before.at);
    assert!(
        matches!(got, Poll::Ready(Some(k)) if (Some(k.ordinal), k.start) == (before.key.ordinal, before.at)),
        "a key before it is numbered: {got:?}"
    );
    assert_eq!(index.poll_key_at(keys[wrong].at), Poll::Ready(None), "none from it on");
}
