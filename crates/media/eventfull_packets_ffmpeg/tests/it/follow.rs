//! A run's packet tracks read while they are written: the reader gives what is sealed, is pending at the end of it,
//! and goes on to the run's close with what a demuxer of the file gives.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use eventfull_core::RunId;
use eventfull_ffmpeg::{FfmpegError, Next, PacketKind, PacketSink, PacketSource, Pump, PumpOptions, SourcePacket, StreamParams};
use eventfull_packets::{Keys, PacketTrackError, PacketWriter};
use eventfull_packets_ffmpeg::{PacketTape, TapePackets};
use eventfull_store::{CloseAs, Follow, MovedFiles, Store, StoreOptions};
use eventfull_time::Tick;

use crate::common;

/// A tape that stops after each of `at` packets: it seals what it wrote, tells the reader, and waits for it to go on.
struct Gated<F> {
    tape: PacketTape<F>,
    packets: usize,
    at: Vec<usize>,
    half: SyncSender<()>,
    go: Receiver<()>,
}

impl<F> PacketSink for Gated<F>
where
    F: FnMut(&StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.tape.stream(params)
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        self.tape.packet(packet)?;
        self.packets += 1;
        if self.at.contains(&self.packets) {
            for (_, w) in self.tape.writers() {
                w.seal()?;
            }
            self.half.send(()).expect("the reader waits");
            self.go.recv().expect("the reader goes on");
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.tape.finish()
    }
}

/// Write the file at `path` onto a run of `store` in a thread that stops after each of `stops` packets; `read` reads
/// the run at the first stop, calling its second argument to let the writer go on to the next stop or the close.
fn written_while_read(store: &Arc<Store>, path: &Path, stops: &[usize], read: impl FnOnce(RunId, &dyn Fn())) {
    let (half_tx, half) = sync_channel(1);
    let (go, go_rx) = sync_channel(1);
    let (run_tx, run_rx) = sync_channel(1);
    let writer = {
        let (store, path, at) = (Arc::clone(store), path.to_owned(), stops.to_vec());
        std::thread::spawn(move || {
            let mut w = common::begin(&store, common::options(16, 4));
            run_tx.send(w.id()).expect("the reader waits");
            {
                let tape = PacketTape::new(|p: &StreamParams| Ok(common::writer_for(&mut w, p)));
                let mut gated = Gated { tape, packets: 0, at, half: half_tx, go: go_rx };
                let pump = Pump::open(&path, PumpOptions::default()).expect("open");
                pump.run(&mut [&mut gated], &mut [], &AtomicBool::new(false)).expect("onto the tape");
            }
            w.close(CloseAs::Closed).expect("close");
        })
    };
    let run = run_rx.recv().expect("the run");
    half.recv().expect("the first stop");
    let left = std::cell::Cell::new(stops.len());
    read(run, &|| {
        go.send(()).expect("the writer waits");
        left.set(left.get() - 1);
        if left.get() > 0 {
            half.recv().expect("the next stop");
        }
    });
    writer.join().expect("the writer");
}

/// Read run `run` from `store` halfway, then on to its close with `go` called between, and check it against the file
/// at `path`.
fn follow(store: &Arc<Store>, run: RunId, path: &Path, go: &dyn Fn()) {
    let mut tape = common::tape(store, run);
    let mut got = common::opened(&tape);
    assert!(!common::take(&mut tape, &mut got), "pending at the end of what is sealed");
    let packets = |g: &common::GivenAll| g.values().flatten().filter(|g| matches!(g, common::Given::Packet { .. })).count();
    let halfway = packets(&got);
    assert!(halfway >= 60, "the sealed packets given before the stop: {halfway}");
    go();
    common::followed(&mut tape, &mut got);
    let want = common::given(&mut common::demuxed(path).source());
    assert!(packets(&got) > halfway, "more after the stop");
    assert_eq!(got, want, "what the demuxer gives");
}

#[test]
fn a_reader_in_the_process_follows_the_run_to_its_close() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(dir.path());
    written_while_read(&store, &path, &[90], |run, go| follow(&store, run, &path, go));
}

#[test]
fn a_reader_of_the_project_file_follows_the_run_to_its_close() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(dir.path());
    let poll = std::time::Duration::from_millis(20);
    written_while_read(&store, &path, &[90], |run, go| {
        let project = dir.path().join("project.wwp");
        let reader = Arc::new(Store::open_read(&project, StoreOptions::deterministic(), Follow::Watched { poll }).expect("open to read"));
        follow(&reader, run, &path, go);
    });
}

#[test]
fn a_reader_over_other_files_maps_the_packets_through_them() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(&dir.path().join("real"));
    let shown = dir.path().join("shown");
    let files = MovedFiles::new(&shown, &dir.path().join("real"), 1);
    let poll = std::time::Duration::from_millis(20);
    written_while_read(&store, &path, &[90], |run, go| {
        let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
        let project = shown.join("project.wwp");
        let reader = Arc::new(Store::open_read(&project, options, Follow::Watched { poll }).expect("open to read"));
        follow(&reader, run, &path, go);
        let (video, _) = common::defs();
        let stream = eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&project), run, video.packets_id());
        assert!(files.read().contains(&stream), "the video's stream file is asked of the files given");
    });
}

#[test]
fn a_source_is_refused_a_track_without_a_sealed_packet() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = common::store(dir.path());
    let mut w = common::begin(&store, common::options(16, 4));
    let (video, _) = common::defs();
    let packets = w.add_events_track_with(&video.packets, eventfull_packets::PACKETS).expect("the packet track");
    drop(packets);
    let opened = TapePackets::open(Arc::clone(&store), w.id(), &[common::ids(&video)]);
    assert!(
        matches!(opened, Err(PacketTrackError::Track { not: "holding a packet with its setup", .. })),
        "{opened:?}"
    );
    w.close(CloseAs::Closed).expect("close");
}

/// The first video packet `tape` gives after a seek to `at`: its decode and presentation timestamps.
fn landing(tape: &mut TapePackets, at: Tick) -> (Option<i64>, Option<i64>) {
    let stream = tape.streams().iter().find(|s| s.kind == PacketKind::Video).expect("a video stream").index;
    tape.seek(at).expect("the seek");
    loop {
        match tape.next().expect("the next packet") {
            Next::Packet(p) if p.stream == stream => return (p.dts, p.pts),
            Next::Packet(_) | Next::Params(_) => {}
            Next::Pending | Next::End => panic!("no video packet after {}", at.0),
        }
    }
}

/// The keys of `run`, read whole now.
fn keys_now(store: &Store, run: RunId) -> Keys {
    let (video, _) = common::defs();
    Keys::read(store, run, video.keys_id().expect("a keys track")).expect("the keys")
}

/// Keys read on at each stop of a run written meanwhile are the keys read whole then, and a seek of the run read while
/// it grew lands where a seek of the closed run lands.
fn read_on_while_written(store: &Arc<Store>, run: RunId, go: &dyn Fn()) {
    let (video, _) = common::defs();
    let track = video.keys_id().expect("a keys track");
    let mut keys = keys_now(store, run);
    let first = keys.all().len();
    let mut tape = common::tape(store, run);
    let ticks: Vec<Tick> = (0..16).map(|k| Tick(k * 250_000_000)).collect();
    let early = landing(&mut tape, Tick(500_000_000));
    go();
    assert!(keys.read_on(store, run, track).expect("the keys added"), "keys came after the first stop");
    assert!(keys.all().len() > first, "{} keys, {first} before", keys.all().len());
    assert_eq!(keys, keys_now(store, run), "the keys read on are the keys read whole");
    assert!(!keys.read_on(store, run, track).expect("no keys added"), "none came since");
    // seeks while the run is still written, on its sealed packets
    let sealed = keys.all().last().expect("a key").at;
    let growing: Vec<_> = ticks.iter().filter(|t| **t <= sealed).map(|t| landing(&mut tape, *t)).collect();
    go();
    let mut got = common::opened(&tape);
    common::followed(&mut tape, &mut got);
    keys.read_on(store, run, track).expect("the keys to the close");
    assert_eq!(keys, keys_now(store, run), "to the close");
    let mut closed = common::tape(store, run);
    assert_eq!(early, landing(&mut closed, Tick(500_000_000)), "before the stop");
    for (at, landed) in ticks.iter().zip(&growing) {
        assert_eq!(*landed, landing(&mut closed, *at), "a seek to {} while the run grew", at.0);
    }
    for at in &ticks {
        assert_eq!(landing(&mut tape, *at), landing(&mut closed, *at), "a seek to {} after the close", at.0);
    }
}

#[test]
fn keys_and_seeks_of_a_growing_run_take_the_keys_sealed_since() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(dir.path());
    written_while_read(&store, &path, &[90, 200], |run, go| read_on_while_written(&store, run, go));
}
