//! A packet track of another PC, in memory here, read in place: a player's thread waits for its bytes, a lane is told at
//! once what is not here, and both get the local packets.

use std::path::Path;
use std::sync::Arc;

use eventfull_packets::synth::Stream;
use eventfull_packets::{KEYS, PACKETS, PacketTrackError, PacketWriter, TapeFrames, TrackFile};
use eventfull_picture::FrameIndex;
use eventfull_remote_store::{Bell, FakeHome, LONG};
use eventfull_store::{CloseAs, Follow, ReadView, Store, StoreError, StoreOptions};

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
    let opened = view.read(|| TrackFile::open(&store, run, video.packets_id()));
    assert!(
        matches!(opened, Err(PacketTrackError::Store(StoreError::NotHere(_)))),
        "no byte of the track is here"
    );
    home.open_gate();
    let mut file = bell.until(|| here(view.read(|| TrackFile::open(&store, run, video.packets_id()))));
    let got = bell.until(|| here(view.read(|| packets(&mut file))));
    assert!(got == want, "a reader told at once");
}
