//! The looks at one long run.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_core::RunId;
use eventfull_ffmpeg::{Next, PacketSource};
use eventfull_packets::synth::Stream;
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketTrackSpec, PacketWriter, TrackIds};
use eventfull_packets_ffmpeg::TapePackets;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions, SeriesChain, Store, StoreFiles as _, StoreOptions};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_timeline::widget::TimelineOptions;
use exact_units::Ratio64;
use ww_tape::{Codec, Element, ElementDesc, Ends, EventsDef, SampleShape, TrackKindOwned};

use super::{EVENT_BYTES, FPS, Look, PROJECT, Res, SHOWN, WAIT, number, only_made, random_payload};
use crate::series_ingest::{noise_i16, record};
use crate::widget::Host;

/// The recording's length.
const SPAN: Duration = Duration::from_hours(1);
const SPAN_TICKS: i64 = 3_600_000_000_000;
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
/// Lanes a window of [HEIGHT] shows at once.
const ON_SCREEN: u64 = 8;
const WIDTH: f32 = 1600.0;
const HEIGHT: f32 = 1200.0;
/// Samples a column holds in the view that reads the most raw: a lane reads raw samples of 16 bits up to 256 a column
/// (`SeriesBudget`), and summaries past that.
const FINEST_RAW: f64 = 200.0;
/// Columns of a lane, about: the window's width without the lanes' heads.
const COLUMNS: f64 = 1450.0;

/// The tracks of the recording.
#[derive(Debug, Clone, Copy)]
struct Shape {
    series: u32,
    events: u32,
    packets: bool,
    bytes: u64,
}

impl Shape {
    fn asked() -> Res<Self> {
        let count = |name: &str, default: u64| -> Res<u32> { Ok(u32::try_from(number(name, default)?)?) };
        let shape = Self {
            series: count("SERIES", 4)?,
            events: count("EVENTS", 3)?,
            packets: number("PACKETS", 1)? == 1,
            bytes: number("MIB", 1024)? << 20,
        };
        if shape.tracks() == 0 {
            return Err("no track asked for".into());
        }
        Ok(shape)
    }

    fn tracks(&self) -> u64 {
        u64::from(self.series) + u64::from(self.events) + u64::from(self.packets)
    }
}

fn packet_defs() -> PacketTrackDefs {
    PacketTrackDefs::new(&PacketTrackSpec {
        number: 1000,
        keys_number: Some(1001),
        clock: 1,
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("video")]),
        label: "video".to_owned(),
        dimensions: Vec::new(),
    })
}

/// Write the recording into a project in `folder`, closed or only flushed.
fn write(folder: &Path, shape: Shape, closed: bool) -> Res<()> {
    let each = shape.bytes / shape.tracks();
    let store = Store::open(&folder.join(PROJECT), StoreOptions::deterministic())?;
    let mut w = store.begin_run(&record(1), RunOptions::deterministic())?;
    w.add_clock(&eventfull_samples::ns_clock()?)?;

    let mut tracks = Vec::new();
    let samples = usize::try_from(each / 2)?;
    let period = SPAN_TICKS / i64::try_from(samples)?;
    let noise = noise_i16(1 << 16);
    for n in 0..shape.series {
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
    for n in 0..shape.events {
        let def = crate::event_reads::def(100 + n, &format!("events {n}"), EventsDef { ends: Ends::Instants, flags: true });
        tracks.push(track_def_id(&def));
        let mut h = w.add_events_track(&def)?;
        let mut payload = [0; EVENT_BYTES];
        let mut x = 0x2545_f491_4f6c_dd1d_u64 + u64::from(n);
        for i in 0..events {
            random_payload(&mut x, &mut payload);
            h.push(Tick(i * step), Tick(i * step), 0, &payload)?;
        }
    }

    let defs = packet_defs();
    if shape.packets {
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
    }
    let run = w.id();
    w.close(CloseAs::Closed)?;
    // a timeline shows what is current
    if shape.packets {
        tracks.push(defs.packets_id());
        tracks.extend(defs.keys_id());
    }
    store.put(run, &tracks, None, Aborted::Refuse)?;
    if closed {
        store.close()?;
    } else {
        store.project().flush()?;
    }
    Ok(())
}

/// Frames until the timeline of `tracks` lanes at least lacks no byte and rests.
pub(super) fn complete_of(host: &mut Host, store: &Store, tracks: u64) -> Res<()> {
    let mut told = store.subscribe();
    let since = Instant::now();
    loop {
        host.frame()?;
        if host.timeline().settled() && host.timeline().missed().is_none() && !host.timeline().refining() {
            let lanes = host.timeline().lane_times().len() as u64;
            if lanes < tracks || host.shapes() == 0 {
                return Err(format!("{lanes} lanes of {tracks} tracks, {} shapes: nothing was looked at", host.shapes()).into());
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

/// The windows of the pan: where each starts and how long it is, as parts of the recording; half a window on each.
fn pans() -> impl Iterator<Item = (f64, f64)> {
    (0..9).map(|k| (0.6 + 0.005 * f64::from(k), 0.01))
}

/// The windows `views` one after another, each complete before the next.
fn look_at(host: &mut Host, store: &Store, tracks: u64, views: impl IntoIterator<Item = (f64, f64)>) -> Res<()> {
    for (from, len) in views {
        host.zoom(FloatSecs::of(from * SPAN.as_secs_f64()), FloatSecs::of(len * SPAN.as_secs_f64()))?;
        complete_of(host, store, tracks)?;
    }
    Ok(())
}

/// The looks at one long run.
pub(super) fn look(dir: tempfile::TempDir) -> Res<()> {
    let shape = Shape::asked()?;
    let folder = std::env::var_os("KEEP").map_or_else(|| dir.path().join("project"), PathBuf::from);
    let closed = number("WRITING", 0)? == 0;
    if !folder.join(PROJECT).exists() {
        std::fs::create_dir_all(&folder)?;
        write(&folder, shape, closed)?;
    }
    if only_made()? {
        return Ok(());
    }
    let tracks = shape.tracks();
    let said = format!(
        "{} series, {} events, {} packet tracks, {}",
        shape.series,
        shape.events,
        u32::from(shape.packets),
        if closed { "closed" } else { "still written" }
    );
    let mut look = Look::new(dir, folder, &said)?;
    let (_files, store) = look.open("cache")?;
    let run = *store.snapshot()?.closed.iter().next().ok_or("no run")?;
    look.step("open");

    let whole = TickSpan::new(Tick(0), Tick(SPAN_TICKS)).ok_or("a span")?;
    // every lane in the window for the whole length, the screen's alone for the first look
    let size = vec2(WIDTH, HEIGHT.max(150.0 * tracks as f32));
    let screen = vec2(WIDTH, HEIGHT);
    let options = |refine_bytes: u64| TimelineOptions { refine_bytes, ..TimelineOptions::default() };
    let refine = number("REFINE_KIB", 4096)? << 10;
    if tracks > ON_SCREEN {
        let mut host = Host::with_options((&store, options(0)), whole, screen)?;
        complete_of(&mut host, &store, 1)?;
        look.step("first screen");
        println!("the first screen laid out {} lanes, {} shapes", host.timeline().lane_times().len(), host.shapes());
    }
    complete_of(&mut Host::with_options((&store, options(0)), whole, size)?, &store, tracks)?;
    look.step("whole length");
    let mut host = Host::with_options((&store, options(refine)), whole, size)?;
    complete_of(&mut host, &store, tracks)?;
    look.step("exact");

    look_at(&mut host, &store, tracks, ZOOMS)?;
    look.step("zoom after it");

    // each of these with a cache of its own, open already: what was read before tells nothing of what it costs
    let (_files, store) = look.open("cache of the zoom")?;
    look.step("open again");
    #[expect(clippy::cast_possible_truncation, reason = "ticks of a window inside the recording")]
    let tick = |part: f64| Tick((part * SPAN_TICKS as f64) as i64);
    let span = |(from, len): (f64, f64)| TickSpan::new(tick(from), tick(from + len)).ok_or("a span");
    look_at(&mut Host::with_options((&store, options(refine)), span(ZOOMS[0])?, size)?, &store, tracks, ZOOMS)?;
    look.step("zoom");

    let (_files, store) = look.open("cache of the pan")?;
    look.step("open again");
    let first = pans().next().ok_or("a window")?;
    let mut host = Host::with_options((&store, options(refine)), span(first)?, size)?;
    look_at(&mut host, &store, tracks, [first])?;
    look.step("pan view");
    look_at(&mut host, &store, tracks, pans().skip(1))?;
    look.step("pan x8");

    if shape.series > 0 {
        let (_files, store) = look.open("cache of the raw view")?;
        look.step("open again");
        let samples = (shape.bytes / shape.tracks() / 2) as f64;
        let view = (0.2, FINEST_RAW * COLUMNS / samples);
        look_at(&mut Host::with_options((&store, options(refine)), span(view)?, size)?, &store, tracks, [view])?;
        look.step("finest raw");
    }

    if shape.packets {
        play_and_copy(&mut look, run)?;
    }
    Ok(())
}

/// A seek into the packet track and a minute of its packets, then its whole file.
fn play_and_copy(look: &mut Look, run: RunId) -> Res<()> {
    let defs = packet_defs();
    let track = TrackIds { packets: defs.packets_id(), keys: defs.keys_id() };
    let (_files, store) = look.open("cache of the packets")?;
    look.step("open again");
    let mut source = TapePackets::open(Arc::clone(&store), run, &[track])?;
    source
        .seek(Tick(i64::try_from(PLAY_FROM.as_nanos())?))
        .map_err(|e| -> Box<dyn std::error::Error> { e })?;
    for _ in 0..PLAY.as_secs() * u64::from(FPS) {
        if matches!(source.next().map_err(|e| -> Box<dyn std::error::Error> { e })?, Next::End) {
            return Err("the packets ended early".into());
        }
    }
    drop(source);
    look.step("play packets");

    let (files, _store) = look.open("cache of the copy")?;
    look.step("open again");
    let project = Path::new(SHOWN).join(PROJECT);
    let path = eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&project), run, track.packets);
    let mut reader = files.reader(&path)?;
    std::io::copy(&mut reader, &mut std::io::sink())?;
    look.step("copy");
    Ok(())
}
