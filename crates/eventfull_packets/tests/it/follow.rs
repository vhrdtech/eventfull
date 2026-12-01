//! A run's packet tracks read while they are written: the reader gives what is sealed, is pending at the end of it,
//! and goes on to the run's close with what a demuxer of the file gives.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use eventfull_core::RunId;
use eventfull_ffmpeg::{FfmpegError, PacketSink, Pump, PumpOptions, SourcePacket, StreamParams};
use eventfull_packets::{PacketTape, PacketTrackError, PacketWriter, TapePackets};
use eventfull_store::{CloseAs, Follow, Store, StoreOptions};

use crate::common;

/// A tape that stops after `at` packets: it seals what it wrote, tells the reader, and waits for it to go on.
struct Gated<F> {
    tape: PacketTape<F>,
    packets: usize,
    at: usize,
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
        if self.packets == self.at {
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

/// Write the file at `path` onto a run of `store` in a thread that stops halfway; `read` reads the run at the stop
/// and to its close.
fn written_while_read(store: &Arc<Store>, path: &Path, read: impl FnOnce(RunId, &dyn Fn())) {
    let (half_tx, half) = sync_channel(1);
    let (go, go_rx) = sync_channel(1);
    let (run_tx, run_rx) = sync_channel(1);
    let writer = {
        let (store, path) = (Arc::clone(store), path.to_owned());
        std::thread::spawn(move || {
            let mut w = common::begin(&store, common::options(16, 4));
            run_tx.send(w.id()).expect("the reader waits");
            {
                let tape = PacketTape::new(|p: &StreamParams| Ok(common::writer_for(&mut w, p)));
                let mut gated = Gated { tape, packets: 0, at: 90, half: half_tx, go: go_rx };
                let pump = Pump::open(&path, PumpOptions::default()).expect("open");
                pump.run(&mut [&mut gated], &mut [], &AtomicBool::new(false)).expect("onto the tape");
            }
            w.close(CloseAs::Closed).expect("close");
        })
    };
    let run = run_rx.recv().expect("the run");
    half.recv().expect("halfway");
    read(run, &|| go.send(()).expect("the writer waits"));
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
    written_while_read(&store, &path, |run, go| follow(&store, run, &path, go));
}

#[test]
fn a_reader_of_the_project_file_follows_the_run_to_its_close() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(dir.path());
    let poll = std::time::Duration::from_millis(20);
    written_while_read(&store, &path, |run, go| {
        let project = dir.path().join("project.wwp");
        let reader = Arc::new(Store::open_read(&project, StoreOptions::deterministic(), Follow::Watched { poll }).expect("open to read"));
        follow(&reader, run, &path, go);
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
