//! A packet track of another PC, in memory here, read in place: a player's thread waits for its bytes, a lane is told at
//! once what is not here, and both get the local packets.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::task::Poll;

use eventfull_core::RunId;
use eventfull_ffmpeg::{Next, PacketSource};
use eventfull_packets::synth::Stream;
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketTrackError, PacketWriter, TapeFrames, TapePackets, TrackFile};
use eventfull_picture::FrameIndex;
use eventfull_remote_store::{Bell, FakeHome, LONG};
use eventfull_store::{CloseAs, Follow, Missed, ReadView, ReadWait, Store, StoreError, StoreOptions};

use crate::common;

/// Bytes of each packet: a few seconds of them are many blocks.
const PAYLOAD_BYTES: usize = 4_000;

/// Every packet: its start and its bytes.
fn packets(file: &mut TrackFile) -> Result<Vec<(i64, Vec<u8>)>, PacketTrackError> {
    let mut out = Vec::new();
    for item in 0..file.items() {
        let p = file.item(item)?.expect("a sealed item");
        out.push((p.start, p.bytes.to_vec()));
    }
    Ok(out)
}

/// What a read gave; None when its bytes are not here yet.
fn here<T>(read: Result<T, PacketTrackError>) -> Option<T> {
    match read {
        Err(PacketTrackError::Store(StoreError::NotHere(_))) => None,
        read => Some(read.expect("a read whose bytes come")),
    }
}

#[test]
fn a_packet_track_of_another_pc_is_read_in_place() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let written = common::store(&folder);
    let (video, _) = common::defs();
    let mut w = common::begin(&written, common::options(16, 4));
    let packet_track = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    let mut writer = PacketWriter::new(w.id(), packet_track, Some(keys));
    Stream::at_fps(300, 30, 30).write(&mut writer, PAYLOAD_BYTES).expect("the packets");
    writer.finish().expect("finish");
    drop(writer);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    drop(w);
    let mut local = TrackFile::open(&written, run, video.packets_id()).expect("the local track");
    let want = packets(&mut local).expect("the local packets");
    assert_eq!(want.len(), 300, "every packet");
    written.project().flush().expect("flush");

    let home = FakeHome::of(&folder).expect("the folder reads");
    let shown = Path::new("/other-pc/project");
    let open = |cache: &str| {
        let files = home.files(&scratch.path().join(cache), shown, LONG);
        let bell = Bell::of(&files);
        let options = StoreOptions { files, ..StoreOptions::deterministic() };
        let store = Store::open_read(&shown.join("project.wwp"), options, Follow::OnRefresh).expect("open to read");
        (Arc::new(store), bell)
    };

    // a player: it waits
    let (store, _) = open("waiting");
    let mut file = TrackFile::open(&store, run, video.packets_id()).expect("the track");
    assert!(packets(&mut file).expect("the packets") == want, "a reader that waits");
    let frames = TapeFrames::open(store, run, common::ids(&video)).expect("the frames");
    let local_frames = TapeFrames::open(Arc::clone(&written), run, common::ids(&video)).expect("the local frames");
    assert_eq!(frames.len(), local_frames.len(), "frames");
    for ordinal in 0..frames.len() {
        assert_eq!(frames.frame(ordinal), local_frames.frame(ordinal), "frame {ordinal}");
    }

    // a lane: it is told at once
    let (store, bell) = open("at-once");
    home.shut();
    let view = ReadView::new();
    // the opening read the file's ends, for its clocks: the track may open, its packets are not here
    let all = view.read(|| packets(&mut TrackFile::open(&store, run, video.packets_id())?));
    assert!(matches!(all, Err(PacketTrackError::Store(StoreError::NotHere(_)))), "the packets are not here");
    home.open_gate();
    let mut file = bell.until(|| here(view.read(|| TrackFile::open(&store, run, video.packets_id()))));
    let got = bell.until(|| here(view.read(|| packets(&mut file))));
    assert!(got == want, "a reader told at once");
}

/// Bytes of each packet of [long_chunks]: a chunk of 64 is about 1 MB, four blocks of the cache and more than 2 s.
const LONG_PAYLOAD_BYTES: usize = 16_000;

/// A run of 300 frames in chunks longer than a block, in the project under `folder`: what lies inside a chunk is not read
/// before the chunk is.
fn long_chunks(folder: &Path) -> (Arc<Store>, RunId, PacketTrackDefs) {
    let store = common::store(folder);
    let (video, _) = common::defs();
    let mut w = common::begin(&store, common::options(64, 4));
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    let mut writer = PacketWriter::new(w.id(), packets, Some(keys));
    Stream::at_fps(300, 30, 30).write(&mut writer, LONG_PAYLOAD_BYTES).expect("the packets");
    writer.finish().expect("finish");
    drop(writer);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    drop(w);
    store.project().flush().expect("flush");
    (store, run, video)
}

/// The project of `home` through a cache of its own.
fn over(home: &FakeHome, cache: &Path) -> (Arc<Store>, Bell) {
    let shown = Path::new("/other-pc/project");
    let files = home.files(cache, shown, LONG);
    let bell = Bell::of(&files);
    let options = StoreOptions { files, ..StoreOptions::deterministic() };
    let store = Store::open_read(&shown.join("project.wwp"), options, Follow::OnRefresh).expect("open to read");
    (Arc::new(store), bell)
}

/// A group whose bytes are away is unread, not failed: the same call gives its frames once they came, and nothing is left
/// of the fault.
#[test]
fn frames_away_are_read_again() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (written, run, video) = long_chunks(&folder);
    let local = TapeFrames::open(written, run, common::ids(&video)).expect("the local frames");
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, bell) = over(&home, &scratch.path().join("cache"));
    let frames = TapeFrames::open(store, run, common::ids(&video)).expect("the frames");
    assert_eq!(frames.len(), 300, "frames");

    home.shut();
    let view = ReadView::new();
    let middle = 150;
    assert_eq!(view.read(|| frames.frame(middle)), None, "the group's packets are not here");
    let fault = frames.fault().expect("why there is no frame");
    assert!(fault.is_away(), "{fault}");

    // the reader thread waits for the same bytes, and the index answers what it holds meanwhile
    let (ready, told) = sync_channel(16);
    frames.start_reader(Some(Arc::new(move || _ = ready.try_send(())))).expect("the reader starts");
    assert_eq!(frames.poll_frame(middle), Poll::Pending);
    assert_eq!(frames.poll_frame(299), Poll::Ready(local.frame(299)), "a frame in memory");
    home.open_gate();
    told.recv_timeout(common::WAIT_MAX).expect("the reader read the group");
    assert_eq!(frames.poll_frame(middle), Poll::Ready(local.frame(middle)), "by the reader thread");
    let far = 50;
    let got = bell.until(|| view.read(|| frames.frame(far)));
    assert_eq!(Some(got), local.frame(far), "by a blocking call");
    assert!(frames.fault().is_none(), "nothing is wrong: {:?}", frames.fault());
}

/// An index whose reader thread waits for another PC is dropped at once: the read is called back.
#[test]
fn an_index_that_waits_is_dropped() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (_written, run, video) = long_chunks(&folder);
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, _) = over(&home, &scratch.path().join("cache"));
    let frames = TapeFrames::open(store, run, common::ids(&video)).expect("the frames");
    home.shut();
    frames.start_reader(None).expect("the reader starts");
    assert_eq!(frames.poll_frame(150), Poll::Pending);
    let since = std::time::Instant::now();
    drop(frames);
    assert!(since.elapsed() < LONG, "the thread's read ended before its wait did");
    home.open_gate();
}

/// A player's packets are the local ones, those after the chunk it plays are fetched before it needs them, and a seek
/// that waits is called back and leaves the source as it was.
#[test]
fn a_player_reads_ahead_and_is_called_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (written, run, video) = long_chunks(&folder);
    let mut local = TapePackets::open(written, run, &[common::ids(&video)]).expect("the local source");
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, bell) = over(&home, &scratch.path().join("cache"));
    let mut player = TapePackets::open(store, run, &[common::ids(&video)]).expect("the source");

    // in the second chunk of the packets' file, the only one so long
    let inside = 64 * LONG_PAYLOAD_BYTES as u64 * 3 / 2;
    let fetched = |at: u64| home.given().iter().any(|(_, r)| r.contains(&at));
    assert!(!fetched(inside), "the opening reads no packet of the second chunk");
    let first = packet(&mut player);
    assert!(first == packet(&mut local), "the first packet");
    bell.until(|| fetched(inside).then_some(()));

    home.shut();
    let (told, waits) = sync_channel(16);
    let wait = ReadWait::new(Arc::new(move || _ = told.try_send(())));
    std::thread::scope(|s| {
        let seek = s.spawn(|| wait.read(|| player.seek(eventfull_time::Tick(9_000_000_000))));
        waits.recv_timeout(common::WAIT_MAX).expect("the seek waits");
        wait.end();
        assert!(seek.join().expect("the seek ends").is_err(), "called back");
    });
    assert_eq!(wait.take_missed(), Some(Missed::NotHere));
    home.open_gate();
    loop {
        let (got, want) = (packet(&mut player), packet(&mut local));
        assert!(got == want, "the packets after the seek called back");
        if want.is_none() {
            break;
        }
    }
}

/// The next packet of `source`: its dts and its bytes; None at the end.
fn packet(source: &mut TapePackets) -> Option<(Option<i64>, Vec<u8>)> {
    loop {
        match source.next().expect("the next packet") {
            Next::Packet(p) => return Some((p.dts, p.bytes.to_vec())),
            Next::Params(_) => {}
            Next::Pending => panic!("a closed run has every packet"),
            Next::End => return None,
        }
    }
}
