//! A recording watched while it is written, and single steps on a project of small tracks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, Follow, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_timeline::widget::TimelineOptions;
use exact_units::Ratio64;
use ww_tape::{Codec, Element, ElementDesc, Ends, EventsDef, SampleShape, TrackKindOwned};

use super::one_run::complete_of;
use super::{EVENT_BYTES, Look, PROJECT, Res, WAIT, number, random_payload};
use crate::series_ingest::{noise_i16, record};
use crate::widget::Host;

/// Series and events tracks of the live recording, each the same bytes a second.
const LIVE_SERIES: u32 = 4;
const LIVE_EVENTS: u32 = 4;
/// Bytes of a chunk, as an app sets them whose lanes are to show up soon after they are recorded.
const CHUNK_BYTES: usize = 64 << 10;
/// The writer flushes this often: as often as a view is to be brought up to date.
const FLUSH: Duration = Duration::from_millis(50);
/// What of the recording the window shows, its newest end at the right.
const SHOWN_SPAN: Duration = Duration::from_secs(10);
/// Before it is measured: the first picture and what follows it.
const WARM: Duration = Duration::from_secs(3);
/// A frame of the window.
const FRAME: Duration = Duration::from_millis(16);
/// Items a small track holds, a millisecond apart.
const SMALL_ITEMS: i64 = 1000;

/// What the writer says: ticks written up to, and that it is to stop.
#[derive(Default)]
struct Writing {
    up_to: AtomicI64,
    stop: AtomicBool,
}

/// Record into `folder` at `mbps` MB a second until told to stop; says when the first of it is in the file.
fn record_live(folder: &Path, mbps: u64, writing: &Writing, ready: &mpsc::Sender<()>) -> Res<()> {
    let store = Store::open(&folder.join(PROJECT), StoreOptions::deterministic())?;
    let options = RunOptions { chunk_bytes: CHUNK_BYTES, ..RunOptions::deterministic() };
    let mut w = store.begin_run(&record(1), options)?;
    w.add_clock(&eventfull_samples::ns_clock()?)?;
    let each = mbps * 1_000_000 / u64::from(LIVE_SERIES + LIVE_EVENTS);
    let sample_ticks = i64::try_from(2_000_000_000 / each)?;
    let event_ticks = i64::try_from(EVENT_BYTES as u64 * 1_000_000_000 / each)?;

    let mut tracks = Vec::new();
    let mut series = Vec::new();
    for n in 0..LIVE_SERIES {
        let label = format!("series {n}");
        let mut def = crate::series_ingest::def(SampleShape::scalar(ElementDesc::of(Element::I16)), true);
        def.number = ww_tape::TrackNum::new(1 + n);
        def.key = ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name(&label)]);
        def.label = label;
        def.dimensions = Vec::new();
        if let TrackKindOwned::Series(grid) = &mut def.kind {
            grid.period = Ratio64::new(sample_ticks.unsigned_abs(), 1).ok_or("a period")?;
        }
        tracks.push(track_def_id(&def));
        series.push(w.add_series_track(&def, Tick(0), Some(Codec::RAW), SeriesChain::Own)?);
    }
    let mut events = Vec::new();
    for n in 0..LIVE_EVENTS {
        let def = crate::event_reads::def(100 + n, &format!("events {n}"), EventsDef { ends: Ends::Instants, flags: true });
        tracks.push(track_def_id(&def));
        events.push(w.add_events_track(&def)?);
    }

    let noise = noise_i16(1 << 16);
    let mut payload = [0; EVENT_BYTES];
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let (mut samples, mut items) = (0_i64, 0_i64);
    let mut put = false;
    let since = Instant::now();
    let mut next = since;
    while !writing.stop.load(Ordering::Relaxed) {
        next += FLUSH;
        let now = i64::try_from(since.elapsed().as_nanos())?;
        let upto = now / sample_ticks;
        while samples < upto {
            let n = usize::try_from(upto - samples)?.min(noise.len());
            let batch = noise.get(..n).ok_or("a batch")?;
            for s in &mut series {
                s.push_samples(batch)?;
            }
            samples += i64::try_from(n)?;
        }
        let upto = now / event_ticks;
        while items < upto {
            random_payload(&mut x, &mut payload);
            for e in &mut events {
                e.push(Tick(items * event_ticks), Tick(items * event_ticks), 0, &payload)?;
            }
            items += 1;
        }
        store.project().flush()?;
        writing.up_to.store(now, Ordering::Relaxed);
        if !put && samples > 0 && items > 0 {
            store.put(w.id(), &tracks, None, Aborted::Refuse)?;
            store.project().flush()?;
            put = true;
            ready.send(())?;
        }
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    drop((series, events));
    w.close(CloseAs::Closed)?;
    store.close()?;
    Ok(())
}

/// Bytes of the files under `dir`.
fn bytes_of(dir: &Path) -> std::io::Result<u64> {
    let mut sum = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        sum += if entry.file_type()?.is_dir() {
            bytes_of(&entry.path())?
        } else {
            entry.metadata()?.len()
        };
    }
    Ok(sum)
}

/// Frames of `host` for `long`, its window on the newest of the recording; the frames drawn.
fn watch(host: &mut Host, writing: &Writing, long: Duration) -> Res<u32> {
    let since = Instant::now();
    let mut frames = 0;
    while since.elapsed() < long {
        let frame = Instant::now();
        let end = Duration::from_nanos(u64::try_from(writing.up_to.load(Ordering::Relaxed))?);
        let from = end.saturating_sub(SHOWN_SPAN);
        host.zoom(FloatSecs::of(from.as_secs_f64()), FloatSecs::of(SHOWN_SPAN.as_secs_f64()))?;
        host.frame()?;
        frames += 1;
        std::thread::sleep(FRAME.saturating_sub(frame.elapsed()));
    }
    Ok(frames)
}

/// What a window that watches a recording fetches: `LIVE_S=` seconds of it at `LIVE_MBPS=`.
pub(super) fn tail(dir: tempfile::TempDir) -> Res<()> {
    let long = Duration::from_secs(number("LIVE_S", 20)?);
    let mbps = number("LIVE_MBPS", 10)?;
    let folder: PathBuf = dir.path().join("project");
    std::fs::create_dir(&folder)?;
    let writing = Arc::new(Writing::default());
    let (ready, is_ready) = mpsc::channel();
    let writer = {
        let (folder, writing) = (folder.clone(), Arc::clone(&writing));
        std::thread::spawn(move || record_live(&folder, mbps, &writing, &ready).map_err(|e| e.to_string()))
    };
    is_ready.recv()?;

    let mut look = Look::new(dir, folder.clone(), &format!("a recording of {mbps} MB/s over 8 lanes"))?;
    look.link.growing = true;
    let (_files, store) = look.open_following("cache", Follow::Watched { poll: FLUSH })?;
    look.step("open");
    // the window's clock starts at the recording's start; its run span is past anything the bench records
    let run = TickSpan::new(Tick(0), Tick(3_600_000_000_000)).ok_or("a span")?;
    let size = vec2(1600.0, 1200.0);
    let mut host = Host::with_options((&store, TimelineOptions::default()), run, size)?;
    watch(&mut host, &writing, WARM)?;
    if host.timeline().lane_times().len() < 8 || host.shapes() == 0 {
        return Err("the lanes of the recording are not shown".into());
    }
    look.step("first look");
    let (before, since) = (bytes_of(&folder)?, Instant::now());
    let frames = watch(&mut host, &writing, long)?;
    let (grown, secs) = (bytes_of(&folder)? - before, since.elapsed().as_secs_f64());
    look.step("tail");
    println!(
        "`tail` was {secs:.1} s and {frames} frames; the recording grew by {:.2} MB/s",
        grown as f64 / 1e6 / secs
    );
    writing.stop.store(true, Ordering::Relaxed);
    writer.join().map_err(|_panic| "the writer panicked")??;
    Ok(())
}

/// The definition of small track `n`.
fn small(n: u32) -> ww_tape::TrackDefOwned {
    crate::event_reads::def(100 + n, &format!("events {n}"), EventsDef { ends: Ends::Instants, flags: true })
}

/// A project of `tracks` events tracks of [SMALL_ITEMS] items each in one closed run, in `folder`.
fn write_small(folder: &Path, tracks: u32) -> Res<()> {
    let store = Store::open(&folder.join(PROJECT), StoreOptions::deterministic())?;
    let mut w = store.begin_run(&record(1), RunOptions::deterministic())?;
    w.add_clock(&eventfull_samples::ns_clock()?)?;
    let mut ids = Vec::new();
    let mut payload = [0; EVENT_BYTES];
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    for n in 0..tracks {
        let def = small(n);
        ids.push(track_def_id(&def));
        let mut h = w.add_events_track(&def)?;
        for i in 0..SMALL_ITEMS {
            random_payload(&mut x, &mut payload);
            h.push(Tick(i * 1_000_000), Tick(i * 1_000_000), 0, &payload)?;
        }
    }
    let run = w.id();
    w.close(CloseAs::Closed)?;
    store.put(run, &ids, None, Aborted::Refuse)?;
    store.close()?;
    Ok(())
}

/// What `STEPS=` steps of a project of small tracks fetch, each a track's data withdrawn or put back.
pub(super) fn steps(dir: tempfile::TempDir) -> Res<()> {
    let steps = number("STEPS", 8)?;
    let tracks = u32::try_from(number("TRACKS", 200)?)?;
    let folder: PathBuf = dir.path().join("project");
    std::fs::create_dir(&folder)?;
    write_small(&folder, tracks)?;
    let writer = Store::open(&folder.join(PROJECT), StoreOptions::deterministic())?;
    let run = *writer.snapshot()?.closed.iter().next().ok_or("no run")?;
    let first: Vec<TrackId> = vec![track_def_id(&small(0))];
    writer.project().flush()?;

    let mut look = Look::new(dir, folder, &format!("{tracks} tracks of {SMALL_ITEMS} items, one step at a time"))?;
    look.link.growing = true;
    let (_files, store) = look.open_following("cache", Follow::Watched { poll: FLUSH })?;
    look.step("open");
    let whole = TickSpan::new(Tick(0), Tick(SMALL_ITEMS * 1_000_000)).ok_or("a span")?;
    let size = vec2(1600.0, 100.0 * tracks as f32);
    let mut host = Host::with_options((&store, TimelineOptions::default()), whole, size)?;
    complete_of(&mut host, &store, u64::from(tracks))?;
    look.step("all lanes");
    let mut told = store.subscribe();
    let mut withdrawn = None;
    for step in 0..steps {
        // one track's data taken from what is shown, then put back
        match withdrawn.take() {
            None => {
                let put = writer.put(run, &first, None, Aborted::Refuse)?;
                writer.withdraw(put, &first)?;
                withdrawn = Some(());
            }
            Some(()) => {
                writer.undo()?;
            }
        }
        writer.project().flush()?;
        let since = Instant::now();
        while told.wait(Duration::from_millis(5)).is_empty() {
            if since.elapsed() > WAIT {
                return Err("the step did not reach the window".into());
            }
        }
        std::thread::sleep(FLUSH);
        complete_of(&mut host, &store, 1)?;
        look.step(&format!("step {}", step + 1));
    }
    Ok(())
}
