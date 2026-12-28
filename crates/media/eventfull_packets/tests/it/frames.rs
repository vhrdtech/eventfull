//! The frame index read on demand from a packet track's keys gives the index a scan of every packet gives: on clean
//! and faulty streams, on a recording on tape, while the run is written, and after a writer stopped and resumed.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::task::Poll;

use eventfull_core::RunId;
use eventfull_packets::synth::{self, Faults, Stream};
use eventfull_packets::{KEYS, Keys, PACKETS, PacketTrackDefs, PacketWriter, Recovered, TapeFrames, TrackFile};
use eventfull_picture::{FrameIndex, FrameList, KeyRef};
use eventfull_store::{CloseAs, Store, StoreWriter};
use eventfull_time::Tick;

use crate::common;

/// Bytes of each synthetic packet.
const PAYLOAD_BYTES: usize = 48;

/// A writer of the video tracks of run `w`.
fn video_writer(w: &mut StoreWriter, video: &PacketTrackDefs) -> PacketWriter {
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = video.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
    PacketWriter::new(w.id(), packets, keys)
}

/// `stream` written to a closed run of the project under `root`, in chunks of `items` packets.
fn written(root: &Path, stream: &Stream, items: u32) -> (Arc<Store>, RunId) {
    let store = common::store(root);
    let (video, _) = common::defs();
    let mut w = common::begin(&store, common::options(items, 4));
    let mut pw = video_writer(&mut w, &video);
    stream.write(&mut pw, PAYLOAD_BYTES).expect("the packets");
    pw.finish().expect("finish");
    drop(pw);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    (store, run)
}

/// The index of run `run`'s video track as a scan of its sealed packets gives it, every frame final where `ended`.
fn scanned(store: &Store, run: RunId, ended: bool) -> FrameList {
    let (video, _) = common::defs();
    let mut file = TrackFile::open(store, run, video.packets_id()).expect("the track");
    synth::scan(&mut file, ended).expect("the scan")
}

/// The index read on demand.
fn on_demand(store: &Arc<Store>, run: RunId) -> TapeFrames {
    let (video, _) = common::defs();
    TapeFrames::open(Arc::clone(store), run, common::ids(&video)).expect("open the index")
}

/// Keys with an ordinal, and keys in all, of run `run`.
fn anchors(store: &Store, run: RunId) -> (usize, usize) {
    let (video, _) = common::defs();
    let keys = Keys::read(store, run, video.keys_id().expect("a keys track")).expect("the keys");
    (keys.all().iter().filter(|k| k.key.ordinal.is_some()).count(), keys.all().len())
}

/// Check `index` against `scan`: every frame, asked in an order that jumps between groups, and the frame at each
/// frame's start, just after it, and before the first.
fn same(index: &TapeFrames, scan: &FrameList, what: &str) {
    let len = scan.len();
    assert_eq!(index.len(), len, "{what}: frames");
    // a stride coprime with the length visits every ordinal once, far apart
    let stride = (0..=len).map(|s| s * 97 + 1).find(|s| len == 0 || gcd(*s, len) == 1).unwrap_or(1);
    for k in 0..len {
        let o = (k * stride) % len;
        assert_eq!(index.frame(o), scan.frame(o), "{what}: frame {o}");
    }
    for o in 0..len {
        let f = scan.frame(o).expect("a frame of the scan");
        let t = f.span.start();
        assert_eq!(index.ordinal_at(t), Some(o), "{what}: the frame at its start {}", t.0);
        let after = Tick(t.0 + 1);
        assert_eq!(index.ordinal_at(after), scan.ordinal_at(after), "{what}: the frame at {}", after.0);
    }
    if let Some(first) = scan.frame(0) {
        assert_eq!(index.ordinal_at(Tick(first.span.start().0 - 1)), None, "{what}: before the first frame");
    }
    assert_eq!(index.frame(len), None, "{what}: past the last frame");
    assert!(index.fault().is_none(), "{what}: {:?}", index.fault());
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn stream(seed: u64, b_frames: u64, gop: u64, faults: Faults) -> Stream {
    Stream { b_frames, faults, seed, ..Stream::at_fps(600, 60, gop) }
}

#[test]
fn clean_streams_read_by_groups_give_the_scans_index() {
    let dir = tempfile::tempdir().expect("scratch");
    for (i, (b_frames, gop)) in [(0, 30), (2, 30), (3, 60), (2, 7)].into_iter().enumerate() {
        let s = stream(i as u64, b_frames, gop, Faults::default());
        let (store, run) = written(&dir.path().join(format!("clean{i}")), &s, 16);
        let (anchored, keys) = anchors(&store, run);
        assert!(anchored + 1 >= keys && keys > 1, "{s:?}: keys with an ordinal: {anchored} of {keys}");
        let index = on_demand(&store, run);
        assert!(index.is_complete(), "{s:?}: a closed run is read whole");
        same(&index, &scanned(&store, run, true), &format!("{s:?}"));
    }
}

#[test]
fn faulty_streams_give_the_scans_index() {
    let dir = tempfile::tempdir().expect("scratch");
    let (mut anchored, mut keys) = (0, 0);
    for seed in 0..24 {
        let rate = |k: u64| u32::try_from((seed * 7 + k * 13) % 60).expect("small");
        let faults = Faults {
            frameless: rate(1),
            late: rate(2),
            twice: rate(3),
            far: rate(4) / 4,
            crossing: rate(5) * 8,
            leading: rate(6) * 8,
            no_duration: rate(7),
        };
        let s = Stream {
            frames: 900,
            ..stream(seed, seed % 4, [12, 30, 61][(seed % 3) as usize], faults)
        };
        let (store, run) = written(&dir.path().join(format!("faulty{seed}")), &s, [3, 16, 64][(seed % 3) as usize]);
        let (a, k) = anchors(&store, run);
        (anchored, keys) = (anchored + a, keys + k);
        same(&on_demand(&store, run), &scanned(&store, run, true), &format!("{s:?}"));
    }
    // faults make keys a read may not start at, and leave others it may
    assert!(anchored > keys / 4 && anchored < keys, "keys with an ordinal: {anchored} of {keys}");
}

#[test]
fn a_recording_on_tape_gives_the_scans_index() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(&dir.path().join("project"));
    let run = common::taped(&store, &path, common::options(16, 4));
    let (anchored, keys) = anchors(&store, run);
    assert!(anchored + 1 >= keys && keys > 1, "keys with an ordinal: {anchored} of {keys}");
    same(&on_demand(&store, run), &scanned(&store, run, true), "the recording");
}

#[test]
fn a_followed_run_grows_its_index_to_the_scans() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = common::store(dir.path());
    let (video, _) = common::defs();
    let s = stream(7, 2, 30, Faults { leading: 300, crossing: 300, ..Faults::default() });
    let packets = s.packets();
    let params = s.params();
    let data = [0_u8; PAYLOAD_BYTES];
    let mut w = common::begin(&store, common::options(8, 4));
    let run = w.id();
    let mut pw = video_writer(&mut w, &video);
    let (first, rest) = packets.split_at(200);
    for p in first {
        pw.push(&synth::packet_in(&params, p, &data)).expect("push");
    }
    pw.seal().expect("seal");
    let index = Arc::new(on_demand(&store, run));
    assert!(!index.is_complete(), "a written run is not read whole");
    same(&index, &scanned(&store, run, false), "the first packets");
    let (middle, last) = rest.split_at(150);
    for (i, p) in middle.iter().enumerate() {
        pw.push(&synth::packet_in(&params, p, &data)).expect("push");
        if i % 37 == 0 {
            pw.seal().expect("seal");
            index.refresh().expect("refresh");
            same(&index, &scanned(&store, run, false), &format!("after {} packets", 201 + i));
        }
    }
    pw.seal().expect("seal");
    // the rest is read by the following thread, which ends once the closed run is read whole
    let (grown, told) = sync_channel(1024);
    let following = index.follow(Some(Arc::new(move || _ = grown.try_send(())))).expect("follow");
    for p in last {
        pw.push(&synth::packet_in(&params, p, &data)).expect("push");
    }
    pw.finish().expect("finish");
    drop(pw);
    w.close(CloseAs::Closed).expect("close");
    // the thread drops its call when it ends
    loop {
        match told.recv_timeout(common::WAIT_MAX) {
            Ok(()) => {}
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => panic!("the index neither grew nor ended: {:?}", index.fault()),
        }
    }
    drop(following);
    assert!(index.is_complete(), "the closed run is read whole: {:?}", index.fault());
    same(&index, &scanned(&store, run, true), "the closed run");
}

#[test]
fn a_resumed_writer_gives_the_scans_index() {
    let dir = tempfile::tempdir().expect("scratch");
    let root = dir.path().join("project");
    let (video, _) = common::defs();
    let s = stream(11, 2, 30, Faults { leading: 200, crossing: 200, late: 20, ..Faults::default() });
    let packets = s.packets();
    let params = s.params();
    let data = [0_u8; PAYLOAD_BYTES];
    let run = {
        let store = common::store(&root);
        let mut w = common::begin(&store, common::options(8, 4));
        let mut pw = video_writer(&mut w, &video);
        for (i, p) in packets.iter().take(333).enumerate() {
            pw.push(&synth::packet_in(&params, p, &data)).expect("push");
            if i == 300 {
                pw.seal().expect("seal");
            }
        }
        // a stop: the writer's unsealed packets and its keys waiting are lost
        w.id()
    };
    let store = common::store(&root);
    let recovered = Recovered::read(&store, run, &video).expect("recover");
    recovered.repair(&store).expect("repair");
    let mut w = store.reopen(run, common::options(8, 4)).expect("reopen");
    let mut pw = common::resumed(&mut w, &video, &recovered);
    for p in &packets {
        pw.push(&synth::packet_in(&params, p, &data)).expect("push");
    }
    pw.finish().expect("finish");
    drop(pw);
    w.close(CloseAs::Closed).expect("close");
    let (anchored, keys) = anchors(&store, run);
    assert!(anchored * 2 > keys, "keys with an ordinal: {anchored} of {keys}");
    same(&on_demand(&store, run), &scanned(&store, run, true), "the resumed run");
}

/// Every frame by the `poll_` calls, answered from memory or asked of the reader thread until all are ready.
fn polled(index: &TapeFrames, scan: &FrameList, told: &std::sync::mpsc::Receiver<()>) {
    loop {
        let pending = (0..scan.len())
            .filter(|&o| match index.poll_frame(o) {
                Poll::Ready(f) => {
                    assert_eq!(f, scan.frame(o), "frame {o}");
                    false
                }
                Poll::Pending => true,
            })
            .count();
        if pending == 0 {
            return;
        }
        told.recv_timeout(common::WAIT_MAX).expect("the reader reads what was asked");
    }
}

/// The keys of `index`, each checked against `scan`, once the reader thread numbered them: frame 0 and the anchors.
fn keys_numbered(index: &TapeFrames, scan: &FrameList, told: &std::sync::mpsc::Receiver<()>) -> Vec<KeyRef> {
    let len = loop {
        match index.poll_keys_len() {
            Poll::Ready(len) => break len.expect("the keys read"),
            Poll::Pending => told.recv_timeout(common::WAIT_MAX).expect("the reader numbers the keys"),
        }
    };
    while index.poll_key(0).is_pending() {
        told.recv_timeout(common::WAIT_MAX).expect("the reader reads frame 0");
    }
    let keys: Vec<KeyRef> = (0..len)
        .map(|i| match index.poll_key(i) {
            Poll::Ready(Some(k)) => k,
            other => panic!("key {i}: {other:?}"),
        })
        .collect();
    assert!(keys.len() > 10, "a key every 30 frames of 600: {}", keys.len());
    for (i, k) in keys.iter().enumerate() {
        let f = scan.frame(k.ordinal).expect("a frame of the scan");
        assert_eq!((k.index, k.start), (i as u64, f.span.start()), "key {i}");
        assert!(f.keyframe || k.ordinal == 0, "key {i} is a keyframe");
        assert_eq!(index.poll_key_at(k.start), Poll::Ready(Some(*k)), "the key at its start");
        if let Some(before) = i.checked_sub(1) {
            assert_eq!(
                index.poll_key_at(Tick(k.start.0 - 1)),
                Poll::Ready(keys.get(before).copied()),
                "just before key {i}"
            );
        }
    }
    assert_eq!(index.poll_key(len), Poll::Ready(None), "past the keys");
    assert_eq!(index.poll_key_at(Tick(i64::MIN)), Poll::Ready(None), "before frame 0");
    keys
}

#[test]
fn the_poll_calls_read_nothing_and_the_reader_reads_what_they_miss() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = stream(3, 2, 30, Faults::default());
    let (store, run) = written(dir.path(), &s, 16);
    let scan = scanned(&store, run, true);
    let index = on_demand(&store, run);
    // a frame of a group not kept waits for the reader
    let middle = scan.len() / 2;
    assert_eq!(index.poll_frame(middle), Poll::Pending);
    assert!(index.groups_asked() > 0, "the group is asked");
    let (ready, told) = sync_channel(1024);
    index.start_reader(Some(Arc::new(move || _ = ready.try_send(())))).expect("the reader starts");
    polled(&index, &scan, &told);
    let keys = keys_numbered(&index, &scan, &told);
    for o in 0..scan.len() {
        let start = scan.frame(o).expect("a frame").span.start();
        assert_eq!(index.poll_ordinal_at(start), Poll::Ready(Some(o)), "the frame at {}", start.0);
    }
    let reads = index.group_reads();
    assert_eq!(reads.blocking, 0, "no call read in place: {reads:?}");
    assert!(reads.background >= keys.len() as u64 - 2, "the reader read the groups: {reads:?}");
    assert!(index.fault().is_none(), "{:?}", index.fault());
}
