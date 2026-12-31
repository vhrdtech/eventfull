//! A capture that loses its stream: the packet tracks hold a gap from the packets sealed before the outage to the first
//! packet after it. Reads give it as a hole, a seek into it lands after it, and a capture killed around it keeps the
//! gap and every sealed packet, then resumes with a gap of its own.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_core::{RunId, TrackId};
use eventfull_ffmpeg::{
    FfmpegError, MediaSource, Next, PacketKind, PacketSink, PacketSource, Pump, PumpOptions, SourcePacket, StreamParams,
};
use eventfull_packets::{PacketTrackDefs, PacketTrackError, PacketWriter, Recovered, TrackFile};
use eventfull_packets_ffmpeg::PacketTape;
use eventfull_store::{Aborted, CloseAs, Covered, HoleWhy, Store};
use eventfull_time::{Tick, TickSpan};

use crate::common;

/// The stream is lost from this decode tick (1.2 s) ...
const LOST: Tick = Tick(1_200_000_000);
/// ... and comes back at the first packet from here (2.3 s), a video stream at its first keyframe from here.
const BACK: Tick = Tick(2_300_000_000);
/// A capture resumed after a kill takes the live stream from here (4.5 s): past what any kill point sealed.
const RESUMED: Tick = Tick(4_500_000_000);

/// Six seconds of [common::recording]: an IDR picture at each second.
fn recording() -> eventfull_ffmpeg::synth::Recording {
    eventfull_ffmpeg::synth::Recording { length: exact_units::Millis::new(6_000), ..common::recording() }
}

/// What a capture did with one stream's packets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Seen {
    video: bool,
    /// Packets pushed.
    pushed: u64,
    /// The decode tick of the first packet pushed.
    first: Option<Tick>,
    /// The decode tick and dts of the first packet pushed after the outage, and the capture's push count with it.
    back: Option<(Tick, Option<i64>, usize)>,
    /// The writer was told of the outage.
    lost: bool,
}

/// Where a capture stops: after `at` pushes, `stop` is given each stream's sealed packets and never returns.
type Stop<'a> = (usize, Box<dyn FnMut(&BTreeMap<usize, u64>) + 'a>);

/// A capture's sink: drops the packets from `lost` until `back` (video until a keyframe), each writer told of the
/// outage; drops every packet before `from`, video until a keyframe, as a capture that joins a live stream late.
struct Outage<'a, F> {
    tape: PacketTape<F>,
    lost: Tick,
    back: Tick,
    from: Option<Tick>,
    seen: BTreeMap<usize, Seen>,
    pushed: usize,
    stop: Option<Stop<'a>>,
}

impl<F> Outage<'_, F>
where
    F: FnMut(&StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn writer(&mut self, stream: usize) -> &mut PacketWriter {
        self.tape.writers().find(|(i, _)| *i == stream).map(|(_, w)| w).expect("a writer per stream")
    }
}

impl<F> PacketSink for Outage<'_, F>
where
    F: FnMut(&StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.tape.stream(params)
    }

    fn packet(&mut self, p: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let at = p.decode_at().or(p.start()).expect("a tick");
        let stream = p.params().index;
        let video = matches!(p.params().kind, PacketKind::Video);
        let s = self.seen.entry(stream).or_insert_with(|| Seen { video, ..Seen::default() });
        let starts = |from: Tick| at >= from && (!video || p.keyframe());
        if self.from.is_some_and(|f| !starts(f)) && s.pushed == 0 {
            return Ok(());
        }
        let in_outage = s.back.is_none() && at >= self.lost && !starts(self.back);
        let first_back = s.back.is_none() && starts(self.back);
        let tell = (in_outage || first_back) && !s.lost;
        s.lost |= tell;
        if tell {
            self.writer(stream).gap();
        }
        if in_outage {
            return Ok(());
        }
        self.tape.packet(p)?;
        self.pushed += 1;
        let s = self.seen.get_mut(&stream).expect("seen above");
        s.pushed += 1;
        s.first.get_or_insert(at);
        if first_back {
            s.back = Some((at, p.dts(), self.pushed));
        }
        let pushed = self.pushed;
        if let Some((_, stop)) = self.stop.as_mut().filter(|(at, _)| *at == pushed) {
            let sealed = self.tape.writers().map(|(i, w)| (i, w.sealed_items())).collect();
            stop(&sealed);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.tape.finish()
    }
}

/// The video's or the sound's track definitions.
fn defs_of(video: bool) -> PacketTrackDefs {
    let (v, a) = common::defs();
    if video { v } else { a }
}

/// Capture the file at `path` onto a new run of `store` through an outage, stopping as `stop` says.
fn capture(store: &Store, path: &Path, stop: Option<Stop<'_>>) -> (RunId, BTreeMap<usize, Seen>) {
    let mut w = common::begin(store, common::options(16, 4));
    let run = w.id();
    let seen = {
        let tape = PacketTape::new(|p: &StreamParams| Ok(common::writer_for(&mut w, p)));
        let mut sink = Outage {
            tape,
            lost: LOST,
            back: BACK,
            from: None,
            seen: BTreeMap::new(),
            pushed: 0,
            stop,
        };
        Pump::open(path, PumpOptions::default())
            .expect("open")
            .run(&mut [&mut sink], &mut [], &AtomicBool::new(false))
            .expect("onto the tape");
        sink.seen
    };
    w.close(CloseAs::Closed).expect("close");
    (run, seen)
}

/// The first packet's dts of each stream `source` gives from where it stands.
fn first_dts(source: &mut dyn PacketSource) -> BTreeMap<usize, Option<i64>> {
    let mut out = BTreeMap::new();
    while out.len() < source.streams().len() {
        match source.next().expect("next") {
            Next::Packet(p) => {
                out.entry(p.stream).or_insert(p.dts);
            }
            Next::Params(_) => {}
            Next::Pending | Next::End => break,
        }
    }
    out
}

fn span(a: Tick, b: Tick) -> TickSpan {
    TickSpan::new(a, b).expect("ordered")
}

/// Where the sealed packets of `track` end: past the latest end and the last start; None with none.
fn sealed_end(store: &Store, run: RunId, track: TrackId) -> Option<Tick> {
    let mut f = TrackFile::open(store, run, track).expect("the track");
    let last = f.items().checked_sub(1).map(|n| f.item(n).expect("read").expect("sealed").start)?;
    Some(Tick(f.latest_end().expect("an end").max(last + 1)))
}

#[test]
fn a_gap_in_a_capture_is_a_hole_and_a_seek_into_it_lands_after_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &recording());
    let store = common::store(&dir.path().join("project"));
    let (run, seen) = capture(&store, &path, None);
    store.set_current(run).expect("current");
    let t = store.timeline().expect("timeline");
    for s in seen.values() {
        let defs = defs_of(s.video);
        let (back, _, _) = s.back.expect("the stream came back");
        let gaps = store.gaps(run, defs.packets_id());
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        let g = gaps[0];
        assert_eq!(g.end(), back, "the gap ends at the first packet after the outage");
        assert!(g.start() < back, "{g:?}");
        let cover = t.coverage(defs.packets_id(), g).expect("coverage");
        assert_eq!(cover, [Covered { span: g, owner: None }], "no layer owns the gap");
        let holes = t.track(defs.packets_id()).expect("track").items(Some(g)).expect("items").holes;
        assert_eq!(holes.iter().map(|h| (h.span, h.why)).collect::<Vec<_>>(), [(g, HoleWhy::Gap)]);
        if let Some(keys) = defs.keys_id() {
            let k = store.gaps(run, keys);
            assert!(k.len() == 1 && k[0].end() == g.end() && k[0].start() >= g.start(), "keys' gap {k:?} within {g:?}");
        }
    }

    let mut tape = common::tape(&store, run);
    let given = common::given(&mut tape);
    for (stream, s) in &seen {
        let packets = given[stream].iter().filter(|g| matches!(g, common::Given::Packet { .. })).count() as u64;
        assert_eq!(packets, s.pushed, "stream {stream}: every packet pushed, each once");
    }
    let mid = Tick(i64::midpoint(LOST.0, BACK.0));
    tape.seek(mid).expect("seek into the gap");
    let after: BTreeMap<usize, Option<i64>> = seen.iter().map(|(i, s)| (*i, s.back.expect("back").1)).collect();
    assert_eq!(first_dts(&mut tape), after, "a seek into the gap lands after it");
    let (video, v) = seen.iter().find(|(_, s)| s.video).expect("a video stream");
    tape.seek(Tick(v.back.expect("back").0.0 + 100_000_000)).expect("seek after the gap");
    assert_eq!(first_dts(&mut tape)[video], v.back.expect("back").1, "a seek after the gap never starts before it");
    tape.seek(Tick(500_000_000)).expect("seek before the gap");
    assert!(first_dts(&mut tape)[video] < v.back.expect("back").1, "a seek before the gap starts before it");

    let (frames, sound) = common::decode(MediaSource::Packets(Box::new(common::tape(&store, run))));
    assert!(!frames.is_empty() && !sound.is_empty(), "the tape decodes across the gap");
}

/// A capture's sink that tells each writer of an outage before each of its packets from `at`, in every phase of the
/// rounding of its ticks to nanoseconds, and drops no packet: a stream that went on without a loss.
struct NoLoss<F> {
    tape: PacketTape<F>,
    at: Tick,
    told: BTreeMap<usize, u64>,
}

impl<F> PacketSink for NoLoss<F>
where
    F: FnMut(&StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.tape.stream(params)
    }

    fn packet(&mut self, p: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let stream = p.params().index;
        if p.decode_at().or(p.start()).expect("a tick") >= self.at {
            *self.told.entry(stream).or_default() += 1;
            let w = self.tape.writers().find(|(i, _)| *i == stream).map(|(_, w)| w).expect("a writer per stream");
            w.gap();
        }
        self.tape.packet(p)
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.tape.finish()
    }
}

/// A gap said before a packet that goes on from the last one says nothing: the rounding of its ticks to nanoseconds
/// is no loss.
#[test]
fn a_gap_before_the_next_packet_of_the_stream_is_none() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &recording());
    let store = common::store(&dir.path().join("project"));
    let mut w = common::begin(&store, common::options(16, 4));
    let run = w.id();
    let told = {
        let tape = PacketTape::new(|p: &StreamParams| Ok(common::writer_for(&mut w, p)));
        let mut sink = NoLoss { tape, at: LOST, told: BTreeMap::new() };
        Pump::open(&path, PumpOptions::default())
            .expect("open")
            .run(&mut [&mut sink], &mut [], &AtomicBool::new(false))
            .expect("onto the tape");
        sink.told
    };
    w.close(CloseAs::Closed).expect("close");
    assert!(told.len() == 2 && told.values().all(|n| *n > 30), "video and sound told often: {told:?}");
    for video in [true, false] {
        let defs = defs_of(video);
        assert_eq!(store.gaps(run, defs.packets_id()), [], "video {video}: no packet lost, no gap");
        if let Some(keys) = defs.keys_id() {
            assert_eq!(store.gaps(run, keys), [], "keys: no gap");
        }
    }
}

const CHILD: &str = "EVENTFULL_TEST_CAPTURE_CHILD";

/// The child of the kill test: captures `rec` onto the project at `project` through the outage and, after `stop`
/// pushes, prints each stream's sealed packets and waits to be killed. Its argument is `project|rec|stop`.
#[test]
#[ignore = "the child of the kill test; does nothing when run alone"]
fn capture_child() {
    let Some(arg) = std::env::var_os(CHILD) else { return };
    let arg = arg.into_string().expect("utf-8");
    let [project, rec, stop] = arg.split('|').collect::<Vec<_>>()[..] else {
        panic!("{arg}")
    };
    let store = common::store(Path::new(project));
    let at: usize = stop.parse().expect("a count");
    let stop: Stop<'_> = (
        at,
        Box::new(|sealed: &BTreeMap<usize, u64>| {
            let counts: Vec<String> = sealed.iter().map(|(i, n)| format!("{i}={n}")).collect();
            // past libtest's capture of print!
            let mut out = std::io::stdout().lock();
            writeln!(out, "sealed {} ready", counts.join(" ")).expect("stdout");
            out.flush().expect("stdout");
            drop(out);
            // until killed
            let mut line = String::new();
            loop {
                line.clear();
                std::io::stdin().lock().read_line(&mut line).expect("stdin");
            }
        }),
    );
    capture(&store, Path::new(rec), Some(stop));
    panic!("killed before the capture ends");
}

/// The capture killed after `stop` pushes: each stream's packets sealed at the kill.
fn killed_at(project: &Path, rec: &Path, stop: usize) -> BTreeMap<usize, u64> {
    let mut cmd = Command::new(std::env::current_exe().expect("the test binary"));
    cmd.args(["gap::capture_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST")) {
            cmd.env_remove(k);
        }
    }
    let arg = format!("{}|{}|{stop}", project.display(), rec.display());
    cmd.env(CHILD, arg).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn the child");
    let _stdin = child.stdin.take().expect("piped");
    let lines = std::io::BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut sealed = None;
    for line in lines {
        let line = line.expect("stdout");
        // libtest prints the test's name first, on the same line
        if let Some(rest) = line.split_once("sealed ").and_then(|(_, l)| l.strip_suffix(" ready")) {
            let counts = rest.split_whitespace().map(|c| {
                let (i, n) = c.split_once('=').expect("i=n");
                (i.parse().expect("a stream"), n.parse().expect("a count"))
            });
            sealed = Some(counts.collect());
            break;
        }
    }
    // SIGKILL: no core dump, no chance to finish
    child.kill().expect("kill");
    let out = child.wait_with_output().expect("reaped");
    sealed.unwrap_or_else(|| panic!("the child stopped at {stop}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// A sink that joins the live stream at `RESUMED`, each writer told of the outage first.
fn resume(store: &Arc<Store>, run: RunId, path: &Path, recovered: &BTreeMap<bool, Recovered>) -> BTreeMap<usize, Seen> {
    let mut w = store.reopen(run, common::options(16, 4)).expect("reopen");
    let seen = {
        let tape = PacketTape::new(|p: &StreamParams| {
            Ok(common::defs_of(p.kind).map(|d| {
                let video = matches!(p.kind, PacketKind::Video);
                let mut writer = common::resumed(&mut w, &d, &recovered[&video]);
                writer.gap();
                writer
            }))
        });
        let mut sink = Outage {
            tape,
            lost: Tick(i64::MAX),
            back: Tick(i64::MAX),
            from: Some(RESUMED),
            seen: BTreeMap::new(),
            pushed: 0,
            stop: None,
        };
        Pump::open(path, PumpOptions::default())
            .expect("open")
            .run(&mut [&mut sink], &mut [], &AtomicBool::new(false))
            .expect("onto the tape");
        sink.seen
    };
    w.close(CloseAs::Closed).expect("close");
    seen
}

/// The packets of `track` as items: start and bytes, the first `n`.
fn packets(store: &Store, run: RunId, track: TrackId, n: u64) -> Vec<(i64, Vec<u8>)> {
    let mut f = TrackFile::open(store, run, track).expect("the track");
    (f.first_item()..n)
        .map(|i| f.item(i).expect("read").map(|p| (p.start, p.bytes.to_vec())).expect("sealed"))
        .collect()
}

/// Spans joined where they touch or overlap, in order.
fn joined(mut spans: Vec<TickSpan>) -> Vec<TickSpan> {
    spans.sort_by_key(|s| s.start());
    let mut out: Vec<TickSpan> = Vec::new();
    for s in spans {
        match out.last_mut() {
            Some(l) if s.start() <= l.end() => *l = l.hull(s),
            _ => out.push(s),
        }
    }
    out
}

/// A capture killed at points around its gap, chosen by a fixed seed: recovered, it keeps every packet it had sealed,
/// the same as a capture that ran through, and the gap once its entry was written; resumed from the live stream, it
/// adds a gap from its sealed end, and reads with both as holes.
#[test]
fn a_capture_killed_around_a_gap_keeps_the_gap_and_every_sealed_packet() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &recording());
    let whole = common::store(&dir.path().join("whole"));
    let (whole_run, whole_seen) = capture(&whole, &path, None);
    let back_at = whole_seen.values().map(|s| s.back.expect("back").2).min().expect("streams");
    let mut points = vec![back_at - 1, back_at, back_at + 1];
    let mut x: u64 = 0x2644_d0f4;
    for _ in 0..7 {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        points.push(back_at - 40 + usize::try_from((x >> 33) % 80).expect("small"));
    }
    points.sort_unstable();
    points.dedup();
    // kills that came before and after each stream's gap entry was written
    let mut cases = BTreeMap::<bool, usize>::new();
    for stop in points {
        let root = dir.path().join(format!("killed-{stop}"));
        let sealed = killed_at(&root, &path, stop);
        let store = common::store(&root);
        let run = *store.project().state().runs.keys().next().expect("the run");
        let mut recovered = BTreeMap::new();
        for (stream, s) in &whole_seen {
            let defs = defs_of(s.video);
            let r = Recovered::read(&store, run, &defs).expect("read what was kept");
            r.repair(&store).expect("repair");
            assert!(r.items >= sealed.get(stream).copied().unwrap_or(0), "stop {stop}: every sealed packet kept");
            assert_eq!(
                packets(&store, run, defs.packets_id(), r.items),
                packets(&whole, whole_run, defs.packets_id(), r.items),
                "stop {stop}: the packets of a capture that ran through"
            );
            let gaps = store.gaps(run, defs.packets_id());
            let written = stop >= s.back.expect("back").2;
            *cases.entry(written).or_default() += 1;
            let want = if written {
                whole.gaps(whole_run, defs.packets_id())
            } else {
                Vec::new()
            };
            assert_eq!(gaps, want, "stop {stop}: the gap kept once written");
            recovered.insert(s.video, r);
        }

        let ends: BTreeMap<bool, Option<Tick>> =
            recovered.keys().map(|v| (*v, sealed_end(&store, run, defs_of(*v).packets_id()))).collect();
        let before: BTreeMap<bool, Vec<TickSpan>> = recovered.keys().map(|v| (*v, store.gaps(run, defs_of(*v).packets_id()))).collect();
        let again = resume(&store, run, &path, &recovered);
        let tracks: Vec<TrackId> = recovered.keys().map(|v| defs_of(*v).packets_id()).collect();
        // a recovered run is shown only when asked
        store.put(run, &tracks, None, Aborted::Allow).expect("put");
        let t = store.timeline().expect("timeline");
        let given = common::given(&mut common::tape(&store, run));
        for (stream, s) in &again {
            let defs = defs_of(s.video);
            let first = s.first.expect("the stream taken again");
            let resumed_gap = span(ends[&s.video].expect("packets kept"), first);
            let want = joined(before[&s.video].iter().copied().chain([resumed_gap]).collect());
            assert_eq!(store.gaps(run, defs.packets_id()), want, "stop {stop}: the resumed capture's gap added");
            let holes = t.track(defs.packets_id()).expect("track").items(None).expect("items").holes;
            assert_eq!(
                holes.iter().map(|h| (h.span, h.why)).collect::<Vec<_>>(),
                want.iter().map(|g| (*g, HoleWhy::Gap)).collect::<Vec<_>>()
            );
            let n = given[stream].iter().filter(|g| matches!(g, common::Given::Packet { .. })).count() as u64;
            assert_eq!(n, recovered[&s.video].items + s.pushed, "stop {stop}: the kept packets, then the resumed ones");
        }
    }
    assert!(
        cases.get(&false) > Some(&2) && cases.get(&true) > Some(&2),
        "kills on both sides of a gap: {cases:?}"
    );
}
