//! A run stopped or closed partway, made to agree and written on: it reads as one written whole, and its keys are
//! the keyframes of the packets its stream file kept, wherever each file was cut.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{FrameType, RunId};
use eventfull_ffmpeg::{FfmpegError, PacketSink, Pump, PumpOptions, SourcePacket, StreamParams};
use eventfull_packets::{Keys, PacketTape, PacketTrackDefs, PacketTrackError, PacketWriter, Recovered, TrackFile};
use eventfull_store::{CloseAs, RunRefused, Store, StoreError, layout};
use eventfull_time::Tick;

use crate::common;

/// A tape that takes the first `left` packets and then stops the pump: sealed at the end where `seal`, else left as
/// a stop leaves it.
struct Upto<'s, F> {
    tape: PacketTape<F>,
    left: usize,
    stop: &'s AtomicBool,
    seal: bool,
}

impl<F> PacketSink for Upto<'_, F>
where
    F: FnMut(&StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.tape.stream(params)
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        if self.left == 0 {
            self.stop.store(true, Ordering::Relaxed);
            return Ok(());
        }
        self.left -= 1;
        self.tape.packet(packet)
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        if self.seal { self.tape.finish() } else { Ok(()) }
    }
}

/// Write the first `packets` packets of the file at `path` onto a new run of the project under `root`, then close
/// the run where `close`, else stop as a killed writer does.
fn written_partway(root: &Path, path: &Path, packets: usize, close: bool) -> RunId {
    let store = common::store(root);
    let mut w = common::begin(&store, common::options(16, 4));
    let run = w.id();
    let stop = AtomicBool::new(false);
    {
        let tape = PacketTape::new(|p: &StreamParams| Ok(common::writer_for(&mut w, p)));
        let mut upto = Upto { tape, left: packets, stop: &stop, seal: close };
        let pump = Pump::open(path, PumpOptions::default()).expect("open");
        match pump.run(&mut [&mut upto], &mut [], &stop) {
            Err(FfmpegError::Cancelled) => {}
            other => panic!("stopped partway, not {other:?}"),
        }
    }
    if close {
        w.close(CloseAs::Closed).expect("close");
    } else {
        drop(w);
    }
    drop(store);
    run
}

/// The run's tracks made to agree after the stop, and the whole file at `path` written on: what is sealed already
/// is dropped.
fn resume(store: &Arc<Store>, run: RunId, path: &Path) {
    let (video, audio) = common::defs();
    let recovered = |defs: &PacketTrackDefs| {
        let r = Recovered::read(store, run, defs).expect("read what was kept");
        r.repair(store).expect("repair");
        r
    };
    let (rv, ra) = (recovered(&video), recovered(&audio));
    assert!(rv.items > 0 && ra.items > 0, "packets kept: {} and {}", rv.items, ra.items);
    let mut w = store.reopen(run, common::options(16, 4)).expect("reopen");
    {
        let mut tape = PacketTape::new(|p: &StreamParams| {
            Ok(common::defs_of(p.kind).map(|d| common::resumed(&mut w, &d, if d.packets_id() == video.packets_id() { &rv } else { &ra })))
        });
        let pump = Pump::open(path, PumpOptions::default()).expect("open");
        pump.run(&mut [&mut tape], &mut [], &AtomicBool::new(false)).expect("onto the tape");
    }
    w.close(CloseAs::Closed).expect("close");
}

fn resumed_reads_whole(close: bool) {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let root = dir.path().join("project");
    let run = written_partway(&root, &path, 170, close);
    let store = common::store(&root);
    resume(&store, run, &path);
    let want = common::given(&mut common::demuxed(&path).source());
    assert_eq!(common::given(&mut common::tape(&store, run)), want, "the file's packets, each once");
    let (video, audio) = common::defs();
    assert_eq!(keys_of(&store, run, &video), keyframes(&store, run, &video), "a key per keyframe");
    let other = common::store(&dir.path().join("whole"));
    let whole = common::taped(&other, &path, common::options(16, 4));
    for defs in [&video, &audio] {
        assert!(
            items(&store, run, defs) == items(&other, whole, defs),
            "the items of a run written whole, byte for byte"
        );
    }
}

/// The items of the run's packet track: each one's start and bytes.
fn items(store: &Store, run: RunId, defs: &PacketTrackDefs) -> Vec<(i64, Vec<u8>)> {
    let mut file = TrackFile::open(store, run, defs.packets_id()).expect("the track");
    (file.first_item()..file.items())
        .map(|n| file.item(n).expect("read").expect("sealed"))
        .map(|p| (p.start, p.bytes.to_vec()))
        .collect()
}

#[test]
fn a_run_resumed_after_a_stop_reads_as_one_written_whole() {
    resumed_reads_whole(false);
}

#[test]
fn a_run_resumed_after_a_close_reads_as_one_written_whole() {
    resumed_reads_whole(true);
}

/// A key as the test compares it: its item, where it shows and its type.
type KeyIs = (u64, Tick, FrameType);

fn keys_of(store: &Store, run: RunId, defs: &PacketTrackDefs) -> Vec<KeyIs> {
    let keys = Keys::read(store, run, defs.keys_id().expect("a keys track")).expect("keys");
    keys.all().iter().map(|k| (k.key.item, k.at, k.key.frame_type)).collect()
}

/// The keyframes of the run's packet track, as their keys would be.
fn keyframes(store: &Store, run: RunId, defs: &PacketTrackDefs) -> Vec<KeyIs> {
    let mut file = TrackFile::open(store, run, defs.packets_id()).expect("the track");
    let mut out = Vec::new();
    for item in file.first_item()..file.items() {
        let p = file.item(item).expect("read").expect("sealed");
        let packet = p.packet().expect("a packet");
        if packet.keyframe {
            out.push((item, packet.frame.unwrap_or(Tick(p.start)), packet.frame_type));
        }
    }
    out.sort_by_key(|k| (k.1, k.0));
    out
}

/// Where each block of the file at `path` ends.
fn block_ends(path: &Path) -> Vec<u64> {
    let bytes = std::fs::read(path).expect("the file");
    let mut at = 0;
    let mut out = Vec::new();
    while let Some(rest) = bytes.get(at..).filter(|r| !r.is_empty()) {
        let len = ww_tape::block_len(rest).expect("a whole block");
        at += len;
        out.push(at as u64);
    }
    out
}

/// The project file under `root`.
fn project(root: &Path) -> PathBuf {
    root.join("project.wwp")
}

/// Copy the project under `from` to `to`, its file cut at `project_end` and the stream file of track `track` of run
/// `run` at `stream_end`.
fn copy_cut(from: &Path, to: &Path, run: RunId, defs: &PacketTrackDefs, (project_end, stream_end): (u64, u64)) {
    let files = layout::files_dir(&project(from));
    let dest = layout::files_dir(&project(to));
    std::fs::create_dir_all(&dest).expect("the folder");
    std::fs::copy(project(from), project(to)).expect("copy the project file");
    for f in std::fs::read_dir(&files).expect("the folder") {
        let f = f.expect("an entry");
        std::fs::copy(f.path(), dest.join(f.file_name())).expect("copy a stream file");
    }
    let cut = |path: &Path, end: u64| std::fs::OpenOptions::new().write(true).open(path).expect("open").set_len(end).expect("cut");
    cut(&project(to), project_end);
    cut(&layout::stream_file(&dest, run, defs.packets_id()), stream_end);
}

#[test]
fn keys_agree_with_the_packets_kept_wherever_either_file_was_cut() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = eventfull_ffmpeg::synth::Recording {
        length: exact_units::Millis::new(2_000),
        gop: 10,
        cuts: Vec::new(),
        audio: false,
        ..common::recording()
    };
    let path = common::write(dir.path(), "rec.ts", &rec);
    let root = dir.path().join("written");
    let (video, _) = common::defs();
    let run = {
        let store = common::store(&root);
        let mut w = common::begin(&store, common::options(2, 4));
        common::pump_onto(&mut w, &path);
        let run = w.id();
        drop(w);
        run
    };
    let stream = layout::stream_file(&layout::files_dir(&project(&root)), run, video.packets_id());
    let (project_ends, stream_ends) = (block_ends(&project(&root)), block_ends(&stream));
    assert!(
        stream_ends.len() > 30 && project_ends.len() > 10,
        "blocks: {} and {}",
        stream_ends.len(),
        project_ends.len()
    );
    let mut checked = 0;
    for &p in &project_ends {
        for &s in &stream_ends {
            let at = tempfile::tempdir().expect("scratch");
            copy_cut(&root, at.path(), run, &video, (p, s));
            let store = common::store(at.path());
            if !store.project().state().runs.contains_key(&run) {
                continue;
            }
            let recovered = Recovered::read(&store, run, &video).unwrap_or_else(|e| panic!("cut at {p} and {s}: {e}"));
            recovered.repair(&store).expect("repair");
            let kept = keyframes(&store, run, &video);
            let keys = keys_of(&store, run, &video);
            assert!(keys.iter().all(|k| kept.contains(k)), "cut at {p} and {s}: no key of a packet lost");
            let mut w = match store.reopen(run, common::options(2, 4)) {
                Ok(w) => w,
                // the project file cut before the run's record: a run with nothing to write on
                Err(StoreError::Runs(RunRefused::Unreadable { .. })) => {
                    assert_eq!((recovered.items, kept.len()), (0, 0), "cut at {p} and {s}: an unreadable run holds no packet");
                    continue;
                }
                Err(e) => panic!("reopen after a cut at {p} and {s}: {e:?}"),
            };
            common::resumed(&mut w, &video, &recovered).finish().expect("finish");
            w.close(CloseAs::Closed).expect("close");
            assert_eq!(keys_of(&store, run, &video), kept, "cut at {p} and {s}: a key per keyframe kept");
            checked += 1;
        }
    }
    assert!(checked > stream_ends.len(), "cuts checked: {checked}");
}
