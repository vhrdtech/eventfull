//! `remote-look [SCRATCH]`: what a look at a project on another PC fetches (CORE-247): bytes, requests and round trips.
//!
//! It writes a project of 1 GiB (`MIB=`) into SCRATCH and deletes it after: one hour of four series, three events tracks and
//! a packet track, an eighth of the bytes each. The project is then read as one of another PC, through `RemoteStoreFiles`, a
//! new block cache and a link that answers each request after `LATENCY_MS=` (default 20) and takes
//! `RANGES=` ranges in one (default 1024; 1 is a link that knows single ranges alone). The project is closed, as an app leaves
//! it; with `WRITING=1` it is only flushed, as one somebody still writes. `REFINE_KIB=` is what a view may fetch to make its
//! coarse blocks exact (default 4096; 0 measures the pictures alone). The steps go on in one store:
//!
//! - `open`: the project, its run and its tracks.
//! - `whole length`: the timeline widget over all eight tracks, frame by frame, until no lane lacks bytes: the first picture.
//! - `exact`: the same view until the times its coarse blocks lack came, as far as the view's budget goes.
//! - `zoom`: eight windows from a tenth of the recording to a fifth of a second, each until no lane lacks bytes and none is
//!   being made exact.
//! - `pan`: eight windows of a hundredth of the recording, each half a window on, as `zoom`.
//! - `play packets`: a seek into the packet track and 60 s of packets in order.
//! - `copy`: the packet track's file read from its first byte to its last.
//!
//! A request's round trip is one more than the most of the requests answered before it was made, so the count of a step is its
//! longest chain of requests of which each waited for the one before.

use std::ops::Range;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_core::RunId;
use eventfull_ffmpeg::{Next, PacketSource};
use eventfull_packets::synth::Stream;
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketTrackSpec, PacketWriter, TrackIds};
use eventfull_packets_ffmpeg::TapePackets;
use eventfull_remote_store::RemoteStoreFiles;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, Follow, RunOptions, SeriesChain, Store, StoreFiles as _, StoreOptions};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_timeline::widget::TimelineOptions;
use exact_units::{Bytes, Ratio64};
use ww_tape::{Codec, Element, ElementDesc, Ends, EventsDef, SampleShape, TrackKindOwned};
use ww_tape_remote::{
    BlockCache, ChangeMark, Generation, ListedFile, Listing, RANGES_MAX, RemoteOptions, Transport, TransportError, check_ranges,
};

use crate::series_ingest::{noise_i16, record};
use crate::widget::Host;

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type Failed = Box<dyn std::error::Error>;

/// The recording's length.
const SPAN: Duration = Duration::from_hours(1);
const SPAN_TICKS: i64 = 3_600_000_000_000;
const SERIES: u32 = 4;
const EVENTS: u32 = 3;
const TRACKS: u64 = 8;
/// Bytes of an event's payload, and about how many it takes in the file.
const EVENT_BYTES: usize = 32;
/// Packets a second.
const FPS: u32 = 30;
/// The windows zoomed to: where each starts and how long it is, as parts of the recording.
const ZOOMS: [(f64, f64); 8] = [
    (0.4, 0.1),
    (0.43, 0.01),
    (0.434, 1e-3),
    (0.4352, 5e-5),
    (0.8, 0.1),
    (0.85, 0.01),
    (0.853, 1e-3),
    (0.8533, 5e-5),
];
/// The packets played: from this second on, for this long.
const PLAY_FROM: Duration = Duration::from_secs(2_000);
const PLAY: Duration = Duration::from_mins(1);
/// Where the project is shown.
const SHOWN: &str = "/other-pc";
const PROJECT: &str = "project.wwp";
/// Longer than any answer takes.
const WAIT: Duration = Duration::from_secs(60);

/// What a link carried.
#[derive(Default)]
struct Carried {
    /// Requests not answered yet
    open: usize,
    requests: u64,
    ranges: u64,
    bytes: u64,
    /// The most round trips of an answered request
    trips: u64,
}

/// The files of a folder over a link that takes its time.
#[derive(Clone)]
struct Link {
    folder: PathBuf,
    latency: Duration,
    /// The most ranges it takes in one request
    ranges_max: usize,
    carried: Arc<Mutex<Carried>>,
}

impl Link {
    fn carried(&self) -> MutexGuard<'_, Carried> {
        self.carried.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer one request of `ranges` of the file `name`.
    fn answer(&self, name: &str, ranges: &[Range<u64>], out: &mut Vec<Vec<u8>>) -> std::io::Result<()> {
        let trip = {
            let mut c = self.carried();
            c.open += 1;
            c.trips + 1
        };
        std::thread::sleep(self.latency);
        let read = std::fs::File::open(self.folder.join(name)).and_then(|file| {
            check_ranges(ranges, file.metadata()?.len()).map_err(std::io::Error::other)?;
            ranges.iter().try_for_each(|r| {
                let mut bytes = vec![0; usize::try_from(r.end - r.start).map_err(std::io::Error::other)?];
                file.read_exact_at(&mut bytes, r.start)?;
                out.push(bytes);
                Ok(())
            })
        });
        let mut c = self.carried();
        c.open -= 1;
        c.requests += 1;
        c.ranges += ranges.len() as u64;
        c.bytes += out.iter().map(|b| b.len() as u64).sum::<u64>();
        c.trips = c.trips.max(trip);
        read
    }

    /// What was carried since the last call, once every request is answered.
    fn take(&self) -> Carried {
        loop {
            let mut c = self.carried();
            if c.open == 0 {
                return std::mem::take(&mut *c);
            }
            drop(c);
            std::thread::sleep(self.latency);
        }
    }
}

/// The files under `dir`, named from `prefix` on.
fn files_of(dir: &Path, prefix: &str, found: &mut Vec<ListedFile>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            files_of(&entry.path(), &format!("{name}/"), found)?;
        } else {
            let len = entry.metadata()?.len();
            found.push(ListedFile { name, generation: Generation::new(*b"1"), len, closed: true });
        }
    }
    Ok(())
}

impl Transport for Link {
    fn list(&self) -> Result<Listing, TransportError> {
        let mut files = Vec::new();
        files_of(&self.folder, "", &mut files).map_err(TransportError::refused)?;
        Ok(Listing { files, mark: ChangeMark(1) })
    }

    fn changed(&self, _: ChangeMark, at_most: Duration) -> Result<Option<Listing>, TransportError> {
        std::thread::sleep(at_most);
        Ok(None)
    }

    fn fetch(&self, name: &str, _: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        let mut answer = Vec::new();
        self.answer(name, std::slice::from_ref(&range), &mut answer).map_err(TransportError::refused)?;
        out.extend(answer.into_iter().flatten());
        Ok(())
    }

    fn ranges_max(&self) -> usize {
        self.ranges_max
    }

    fn fetch_ranges(&self, name: &str, _: &Generation, ranges: &[Range<u64>], out: &mut Vec<Vec<u8>>) -> Result<(), TransportError> {
        self.answer(name, ranges, out).map_err(TransportError::refused)
    }
}

/// The project made: its run and its packet track.
struct Made {
    run: RunId,
    packets: TrackIds,
}

fn packet_defs() -> PacketTrackDefs {
    PacketTrackDefs::new(&PacketTrackSpec {
        number: 20,
        keys_number: Some(21),
        clock: 1,
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("video")]),
        label: "video".to_owned(),
        dimensions: Vec::new(),
    })
}

/// Write `bytes` of recording into a project in `folder`, closed or only flushed.
fn write(folder: &Path, bytes: u64, closed: bool) -> Res<Made> {
    let each = bytes / TRACKS;
    let store = Store::open(&folder.join(PROJECT), StoreOptions::deterministic())?;
    let mut w = store.begin_run(&record(1), RunOptions::deterministic())?;
    w.add_clock(&eventfull_samples::ns_clock()?)?;

    let mut tracks = Vec::new();
    let samples = usize::try_from(each / 2)?;
    let period = SPAN_TICKS / i64::try_from(samples)?;
    let noise = noise_i16(1 << 16);
    for n in 0..SERIES {
        let label = format!("series {n}");
        let mut def = crate::series_ingest::def(SampleShape::scalar(ElementDesc::of(Element::I16)), true);
        def.number = ww_tape::TrackNum::new(1 + n);
        def.key = ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name(&label)]);
        def.label = label;
        def.dimensions = Vec::new();
        if let TrackKindOwned::Series(grid) = &mut def.kind {
            grid.period = Ratio64::new(period.unsigned_abs(), 1).ok_or("a period")?;
        }
        tracks.push(track_def_id(&def));
        let mut s = w.add_series_track(&def, Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
        let mut left = samples;
        while left > 0 {
            let batch = noise.get(..left.min(noise.len())).ok_or("a batch")?;
            s.push_samples(batch)?;
            left -= batch.len();
        }
    }

    let events = i64::try_from(each)? / i64::try_from(EVENT_BYTES)?;
    let step = SPAN_TICKS / events;
    for n in 0..EVENTS {
        let def = crate::event_reads::def(10 + n, &format!("events {n}"), EventsDef { ends: Ends::Instants, flags: true });
        tracks.push(track_def_id(&def));
        let mut h = w.add_events_track(&def)?;
        let mut payload = [0; EVENT_BYTES];
        let mut x = 0x2545_f491_4f6c_dd1d_u64 + u64::from(n);
        for i in 0..events {
            // as good as random: no codec makes the file shorter
            for word in payload.as_chunks_mut::<8>().0 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *word = x.to_le_bytes();
            }
            h.push(Tick(i * step), Tick(i * step), 0, &payload)?;
        }
    }

    let defs = packet_defs();
    let packets = w.add_events_track_with(&defs.packets, PACKETS)?;
    let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS)).transpose()?;
    let mut pw = PacketWriter::new(w.id(), packets, keys);
    let frames = SPAN.as_secs() * u64::from(FPS);
    let stream = Stream {
        b_frames: 2,
        seed: 1,
        ..Stream::at_fps(frames, i32::try_from(FPS)?, 60)
    };
    stream.write(&mut pw, usize::try_from(each / frames)?)?;
    pw.finish()?;
    drop(pw);
    let run = w.id();
    w.close(CloseAs::Closed)?;
    // a timeline shows what is current
    tracks.push(defs.packets_id());
    tracks.extend(defs.keys_id());
    store.put(run, &tracks, None, Aborted::Refuse)?;
    if closed {
        store.close()?;
    } else {
        store.project().flush()?;
    }
    Ok(Made {
        run,
        packets: TrackIds { packets: defs.packets_id(), keys: defs.keys_id() },
    })
}

/// Frames until the timeline lacks no byte and rests.
fn complete(host: &mut Host, store: &Store) -> Res<()> {
    let mut told = store.subscribe();
    let since = Instant::now();
    loop {
        host.frame()?;
        if host.timeline().settled() && host.timeline().missed().is_none() && !host.timeline().refining() {
            let lanes = host.timeline().lane_times().len() as u64;
            if lanes < TRACKS || host.shapes() == 0 {
                return Err(format!("{lanes} lanes of {TRACKS} tracks, {} shapes: nothing was looked at", host.shapes()).into());
            }
            return Ok(());
        }
        if since.elapsed() > WAIT {
            return Err("the lanes were not complete in time".into());
        }
        if host.timeline().missed().is_some() || host.timeline().refining() {
            told.wait(Duration::from_millis(5));
        }
    }
}

/// The windows of the pan: where each starts and how long it is, as parts of the recording.
fn pans() -> impl Iterator<Item = (f64, f64)> {
    (0..8).map(|k| (0.6 + 0.005 * f64::from(k), 0.01))
}

/// The windows `views` one after another, each complete before the next.
fn look_at(host: &mut Host, store: &Store, views: impl IntoIterator<Item = (f64, f64)>) -> Res<()> {
    for (from, len) in views {
        host.zoom(FloatSecs::of(from * SPAN.as_secs_f64()), FloatSecs::of(len * SPAN.as_secs_f64()))?;
        complete(host, store)?;
    }
    Ok(())
}

/// An environment variable's number, else `default`.
fn number(name: &str, default: u64) -> Res<u64> {
    std::env::var(name).map_or(Ok(default), |v| Ok(v.parse()?))
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    let bytes = number("MIB", 1024)? << 20;
    let latency = Duration::from_millis(number("LATENCY_MS", 20)?);
    let dir = tempfile::tempdir_in(scratch)?;
    let folder = dir.path().join("project");
    std::fs::create_dir(&folder)?;
    let since = Instant::now();
    let closed = number("WRITING", 0)? == 0;
    let made = write(&folder, bytes, closed)?;
    let ranges_max = usize::try_from(number("RANGES", RANGES_MAX as u64)?)?;
    let link = Link {
        folder: folder.clone(),
        latency,
        ranges_max,
        carried: Arc::default(),
    };
    let listed = link.list()?;
    println!(
        "== remote-look: {} tracks, {:.0} MB in {} files (written in {:.1} s), {}, a link of {} ms and {} ranges a request",
        TRACKS,
        listed.files.iter().map(|f| f.len).sum::<u64>() as f64 / 1e6,
        listed.files.len(),
        since.elapsed().as_secs_f64(),
        if closed { "closed" } else { "still written" },
        latency.as_millis(),
        ranges_max
    );
    println!("{:<14} {:>10} {:>9} {:>8} {:>12} {:>9}", "step", "MB", "requests", "ranges", "round trips", "ms");
    let mut since = Instant::now();
    let mut step = |name: &str| {
        let took = since.elapsed();
        let c = link.take();
        println!(
            "{name:<14} {:>10.2} {:>9} {:>8} {:>12} {:>9.0}",
            c.bytes as f64 / 1e6,
            c.requests,
            c.ranges,
            c.trips,
            took.as_secs_f64() * 1e3
        );
        since = Instant::now();
    };

    let open = |cache: &str| -> Res<(Arc<RemoteStoreFiles>, Arc<Store>)> {
        let cache = BlockCache::open(&dir.path().join(cache), Bytes::new(4 << 30))?;
        let files = RemoteStoreFiles::open(link.clone(), &cache, RemoteOptions::default(), Path::new(SHOWN), WAIT)?;
        let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&Path::new(SHOWN).join(PROJECT), options, Follow::OnRefresh)?;
        Ok((files, Arc::new(store)))
    };
    let (_files, store) = open("cache")?;
    step("open");

    let whole = TickSpan::new(Tick(0), Tick(SPAN_TICKS)).ok_or("a span")?;
    let size = vec2(1600.0, 1200.0);
    let options = |refine_bytes: u64| TimelineOptions { refine_bytes, ..TimelineOptions::default() };
    let refine = number("REFINE_KIB", 4096)? << 10;
    complete(&mut Host::with_options((&store, options(0)), whole, size)?, &store)?;
    step("whole length");
    let mut host = Host::with_options((&store, options(refine)), whole, size)?;
    complete(&mut host, &store)?;
    step("exact");

    look_at(&mut host, &store, ZOOMS)?;
    step("zoom after it");

    // each of these with a cache of its own, open already: what was read before tells nothing of what it costs
    let (_files, store) = open("cache of the zoom")?;
    step("open again");
    #[expect(clippy::cast_possible_truncation, reason = "ticks of a window inside the recording")]
    let tick = |part: f64| Tick((part * SPAN_TICKS as f64) as i64);
    let span = |(from, len): (f64, f64)| TickSpan::new(tick(from), tick(from + len)).ok_or("a span");
    look_at(&mut Host::with_options((&store, options(refine)), span(ZOOMS[0])?, size)?, &store, ZOOMS)?;
    step("zoom");

    let (_files, store) = open("cache of the pan")?;
    step("open again");
    let first = pans().next().ok_or("a window")?;
    look_at(&mut Host::with_options((&store, options(refine)), span(first)?, size)?, &store, pans())?;
    step("pan");

    let (_files, store) = open("cache of the packets")?;
    step("open again");
    let mut source = TapePackets::open(store, made.run, &[made.packets])?;
    source.seek(Tick(i64::try_from(PLAY_FROM.as_nanos())?)).map_err(|e| -> Failed { e })?;
    for _ in 0..PLAY.as_secs() * u64::from(FPS) {
        if matches!(source.next().map_err(|e| -> Failed { e })?, Next::End) {
            return Err("the packets ended early".into());
        }
    }
    drop(source);
    step("play packets");

    let (files, _store) = open("cache of the copy")?;
    step("open again");
    let project = Path::new(SHOWN).join(PROJECT);
    let path = eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&project), made.run, made.packets.packets);
    let mut reader = files.reader(&path)?;
    std::io::copy(&mut reader, &mut std::io::sink())?;
    step("copy");
    Ok(())
}
