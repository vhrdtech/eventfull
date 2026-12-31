//! A packet track of another PC, in memory here, read in place: a player's thread waits for its bytes, a lane is told at
//! once what is not here, and both get the local packets.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::task::Poll;

use eventfull_core::RunId;
use eventfull_packets::synth::{self, Stream};
use eventfull_packets::{
    KEYS, NextPacket, PACKETS, PacketReader, PacketTrackDefs, PacketTrackError, PacketWriter, TapeFrames, TrackFile, packet_bytes,
};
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
    let mut local = PacketReader::open(written, run, &[common::ids(&video)]).expect("the local source");
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, bell) = over(&home, &scratch.path().join("cache"));
    let mut player = PacketReader::open(store, run, &[common::ids(&video)]).expect("the source");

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
fn packet(source: &mut PacketReader) -> Option<(Option<i64>, Vec<u8>)> {
    loop {
        match source.next().expect("the next packet") {
            NextPacket::Packet(p) => {
                let packet = p.item.packet().expect("a packet");
                return Some((packet.dts, packet_bytes(&packet).expect("padded").to_vec()));
            }
            NextPacket::Params(_) => {}
            NextPacket::Pending => panic!("a closed run has every packet"),
            NextPacket::End => return None,
        }
    }
}

/// Two hours of video, two frames a second, a key every 5 s.
fn hours() -> Stream {
    Stream::at_fps(2 * 3_600 * 2, 2, 10)
}

/// Bytes another track writes to the project file between two seals of the keys: they lie far apart in it.
const BETWEEN_KEYS_BYTES: usize = 32 << 10;

/// Bytes of a block of the cache, as ww_tape_remote cuts a file.
const BLOCK_BYTES: u64 = 256 << 10;

/// Blocks of the project file a frame may cost, the opening of the index included: a few chunks of the keys, not all.
const FRAME_BLOCKS_MAX: usize = 16;

/// [hours] in the project under `folder`, its keys sealed every 5 s and never gathered.
fn scattered_keys(folder: &Path) -> (Arc<Store>, RunId, PacketTrackDefs) {
    std::fs::create_dir_all(folder).expect("the project's folder");
    let mut options = StoreOptions::deterministic();
    options.project.gather.bytes_min = exact_units::Bytes::new(u64::MAX);
    let store = Arc::new(Store::open(&folder.join("project.wwp"), options).expect("open the store"));
    let (video, other) = common::defs();
    let mut w = common::begin(&store, common::options(4_096, 1_000_000));
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    let mut between = w.add_events_track_with(&other.packets, KEYS).expect("a track beside the keys");
    let mut writer = PacketWriter::new(w.id(), packets, Some(keys));
    let params = hours().params();
    // bytes that don't compress: a fixed sequence of a 64-bit generator
    let mut state = 1_u64;
    let filler: Vec<u8> = core::iter::repeat_with(|| {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        state.to_be_bytes()
    })
    .flat_map(|b| b.into_iter().take(4))
    .take(BETWEEN_KEYS_BYTES)
    .collect();
    for (i, p) in hours().packets().iter().enumerate() {
        writer.push(&synth::packet_in(&params, p, &[0; 16])).expect("push");
        if i % 10 == 9 {
            writer.seal().expect("seal");
            let at = eventfull_time::Tick(i64::try_from(i).expect("small"));
            between.push(at, at, 0, &filler).expect("between");
            between.seal().expect("seal between");
        }
    }
    writer.finish().expect("finish");
    drop((writer, between));
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    drop(w);
    store.close().expect("close the project");
    (store, run, video)
}

/// The blocks of the project file `home` gave.
fn project_blocks(home: &FakeHome) -> usize {
    home.given().iter().filter(|(name, _)| name == "project.wwp").count()
}

/// The first frame and one in the middle cost a few blocks of the project file, however far apart its keys lie.
#[test]
fn a_frame_needs_few_of_the_scattered_keys() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (written, run, video) = scattered_keys(&folder);
    let mut file = TrackFile::open(&written, run, video.packets_id()).expect("the track");
    let scan = synth::scan(&mut file, true).expect("the scan");
    let home = FakeHome::of(&folder).expect("the folder reads");
    let file_len = std::fs::metadata(folder.join("project.wwp")).expect("the project file").len();
    let file_blocks = file_len.div_ceil(BLOCK_BYTES);
    assert!(file_blocks > 10 * FRAME_BLOCKS_MAX as u64, "the keys lie over many blocks: {file_blocks}");
    let mut costs = Vec::new();
    for (i, ordinal) in [0, scan.len() / 2, scan.len() * 9 / 10].into_iter().enumerate() {
        let (store, _) = over(&home, &scratch.path().join(format!("cache{i}")));
        let before = project_blocks(&home);
        let frames = TapeFrames::open(store, run, common::ids(&video)).expect("the frames");
        assert_eq!(frames.len(), scan.len(), "frames");
        assert_eq!(frames.frame(ordinal), scan.frame(ordinal), "frame {ordinal}");
        costs.push(project_blocks(&home) - before);
        let at = scan.frame(ordinal).expect("a frame").span.start();
        assert_eq!(frames.ordinal_at(at), Some(ordinal), "the frame at {}", at.0);
        assert!(frames.fault().is_none(), "{:?}", frames.fault());
    }
    assert!(costs.iter().all(|c| *c <= FRAME_BLOCKS_MAX), "blocks of the project file for each frame: {costs:?}");
}

/// A seek reads the keys about its tick alone too, and starts where one that has every key does.
#[test]
fn a_seek_needs_few_of_the_scattered_keys() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (written, run, video) = scattered_keys(&folder);
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, _) = over(&home, &scratch.path().join("cache"));
    let before = project_blocks(&home);
    let mut player = PacketReader::open(store, run, &[common::ids(&video)]).expect("the source");
    let mut local = PacketReader::open(written, run, &[common::ids(&video)]).expect("the local source");
    let at = eventfull_time::Tick(3_600_000_000_000);
    player.seek(at).expect("the seek");
    local.seek(at).expect("the local seek");
    let blocks = project_blocks(&home) - before;
    assert!(blocks <= FRAME_BLOCKS_MAX, "blocks of the project file for a seek: {blocks}");
    let first = packet(&mut player);
    assert!(first == packet(&mut local), "the packet a seek starts at");
    // a key every 5 s, and the hour is one
    assert_eq!(first.and_then(|(dts, _)| dts), Some(3_600 * 90_000), "the IDR picture at the tick");
}

/// The reader thread waits for keys nobody asked for: a frame whose bytes are here is read all the same.
#[test]
fn the_keys_left_do_not_hold_up_a_frame() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (written, run, video) = scattered_keys(&folder);
    let local = TapeFrames::open(written, run, common::ids(&video)).expect("the local frames");
    let home = FakeHome::of(&folder).expect("the folder reads");
    let (store, _) = over(&home, &scratch.path().join("cache"));
    let middle = local.len() / 2;
    // the blocks the frame needs, into the cache
    let first = TapeFrames::open(Arc::clone(&store), run, common::ids(&video)).expect("the frames");
    assert_eq!(first.frame(middle), local.frame(middle));

    home.shut();
    let frames = TapeFrames::open(store, run, common::ids(&video)).expect("the frames again");
    let (ready, told) = sync_channel(64);
    frames.start_reader(Some(Arc::new(move || _ = ready.try_send(())))).expect("the reader starts");
    // it waits for the keys left: one request, never more, so the rest of the link is a picture's
    let asked = home.wait_asked(1);
    assert_eq!(asked.len(), 1, "one block of the keys at a time: {asked:?}");
    assert_eq!(frames.poll_keys_len(), Poll::Pending, "the keys are not counted");
    while frames.poll_frame(middle).is_pending() {
        told.recv_timeout(common::WAIT_MAX).expect("the frame is read");
    }
    assert_eq!(frames.poll_frame(middle), Poll::Ready(local.frame(middle)));
    assert_eq!(frames.poll_keys_len(), Poll::Pending, "still not");
    home.open_gate();
    while frames.poll_keys_len().is_pending() {
        told.recv_timeout(common::WAIT_MAX).expect("the keys are read");
    }
    assert_eq!(frames.poll_keys_len(), Poll::Ready(Some(2 * 3_600 / 5)), "a key every 5 s of two hours");
    assert!(frames.fault().is_none(), "{:?}", frames.fault());
}
