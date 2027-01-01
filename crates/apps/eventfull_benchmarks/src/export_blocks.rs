//! What an export of recorded blocks carries through a module, and how fast (MOD-24).
//!
//! The module is `export_trial` of `eventfull_export_trial`, started and confined as an app does it.
//! `cargo build --release -p eventfull_export_trial --bin export_trial` puts it beside this binary. A recorded run of
//! complex i16 samples goes from the project file into a file of the same bytes, which is synced, and is compared then:
//!
//! - **no module**: this process reads the samples and writes them.
//! - **columns**: the format `wav`, whose samples go in and whose bytes come out by calls.
//! - **blocks**: the format `sigmf`, whose samples go in over the feed; its bytes come out by two calls under way.
//!
//! The peak memory of both programs is given beside the rate: it stays the same for a longer recording. A recording is in
//! the page cache.

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use eventfull_export_client::ExportProgram;
use eventfull_export_host::{Exporter, Output, Source, SourceError};
use eventfull_export_module::api::{
    ChannelOwned, Clock as TrackClock, DataOwned, Parts, Ratio, RecordedInput, RecordedOwned, ShapeOwned, Stored, TrackOwned, ValuesOwned,
};
use eventfull_export_testkit::{StoredTrack, on, order};
use eventfull_export_trial::trial;
use eventfull_feed::{News, ReadItems as _, SampleValues};
use eventfull_feed_store::{StoreReader, StoreTrack};
use eventfull_program_testkit::Bench;
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, Pressure, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use wire_weaver::CallContext;
use ww_tape::{Codec, Element, ElementDesc, ItemNum, SampleShape, TrackNum};

use crate::memory_run::{reset_peak, status_bytes};
use crate::series_ingest::{def, record};

const PROGRAM: &str = "export_trial";
/// Bytes of samples of the shorter recording. The other one is [LONGER] times as long.
const MIB_DEFAULT: usize = 512;
const LONGER: usize = 4;
const ROUNDS: usize = 3;
/// Complex samples a driver hands over at a time.
const BATCH_FRAMES: usize = 32 * 1024;
/// Bytes of a complex i16 sample.
const FRAME_BYTES: usize = 4;
/// Numbers of a block of columns.
const COLUMN_NUMBERS: usize = 1 << 19;
/// Wanted: from a recording to a file through a module, in MB/s.
const RATE_MIN: f64 = 200.0;

type Failed = Box<dyn Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    NoModule,
    Columns,
    Blocks,
}

/// Runs the three ways in folder `scratch`, over `mib` MiB of samples and over [LONGER] times as many.
pub(crate) fn run(scratch: &str, mib: Option<usize>) -> Result<(), Failed> {
    let mut program = std::env::current_exe()?;
    let relay = program.clone();
    program.set_file_name(format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX));
    if !program.is_file() {
        return Err(format!("{} is missing: build {PROGRAM} with the same profile", program.display()).into());
    }
    let scratch = tempfile::tempdir_in(scratch)?;
    let batch = noise();
    for (codec, stored) in [(Some(Codec::RAW), "raw"), (None, "compressed")] {
        for mib in [1, LONGER].map(|times| mib.unwrap_or(MIB_DEFAULT) * times) {
            let recording = Recording::write(scratch.path(), &batch, mib << 20, codec)?;
            println!("== {mib} MiB of complex i16, {stored}, {:.2} of their size", recording.stored_part()?);
            for way in [Way::NoModule, Way::Columns, Way::Blocks] {
                let mut done = Vec::new();
                for _ in 0..ROUNDS {
                    done.push(recording.export(way, &program, &relay)?);
                }
                report(way, done);
            }
            std::fs::remove_dir_all(&recording.folder)?;
        }
    }
    Ok(())
}

/// The rate of one export in MB/s, and the most memory this program and the module held.
struct Measured {
    rate: f64,
    app: Option<u64>,
    module: Option<u64>,
}

fn report(way: Way, mut done: Vec<Measured>) {
    done.sort_by(|a, b| a.rate.total_cmp(&b.rate));
    let mib = |bytes: Option<u64>| bytes.map_or_else(|| "-".to_owned(), |b| format!("{} MiB", b >> 20));
    let most = |of: fn(&Measured) -> Option<u64>| mib(done.iter().filter_map(of).max());
    let middle = done.get(done.len() / 2).map_or(0.0, |m| m.rate);
    let wanted = match way {
        Way::Blocks if middle >= RATE_MIN => ", wanted 200: met",
        Way::Blocks => ", wanted 200: MISSED",
        Way::NoModule | Way::Columns => "",
    };
    println!(
        "{:<10} {middle:>6.0} MB/s, peak {} here and {} in the module{wanted}",
        format!("{way:?}"),
        most(|m| m.app),
        most(|m| m.module)
    );
}

/// Noise that a codec makes about half as large.
fn noise() -> Vec<i16> {
    let (mut x, mut level) = (0x2545_f491_4f6c_dd1d_u64, 0_i16);
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        level = level.wrapping_add((x & 0xff) as i16 - 128) / 2;
        level
    };
    (0..BATCH_FRAMES * 2).map(next).collect()
}

/// A recording in a folder of its own.
struct Recording {
    folder: PathBuf,
    track: StoreTrack,
    batch: Vec<u8>,
    bytes: usize,
}

impl Recording {
    fn write(scratch: &Path, batch: &[i16], bytes: usize, codec: Option<Codec>) -> Result<Self, Failed> {
        let folder = scratch.join("recording");
        std::fs::create_dir(&folder)?;
        let store = Store::open(&folder.join("run.wwt"), StoreOptions::deterministic())?;
        let mut writer = store.begin_run(&record(1), RunOptions::deterministic())?;
        writer.add_clock(&Clock::with_tick_resolution(
            ClockKey(1),
            ClockOrigin::Boot,
            Rate::new(Magnitude::pow10(9)),
            "host".into(),
        )?)?;
        let def = def(SampleShape::scalar(ElementDesc::of(Element::ComplexI16)), false);
        let mut series = writer.add_series_track(&def, Tick(0), codec, SeriesChain::Shared)?;
        let batches = bytes / (size_of_val(batch));
        for _ in 0..batches {
            series.push_samples(batch)?;
        }
        drop(series);
        let track = StoreTrack {
            number: TrackNum::new(1),
            run: writer.id(),
            id: track_def_id(&def),
            first_item: ItemNum::ZERO,
            known_to: None,
        };
        writer.close(CloseAs::Closed)?;
        let batch: Vec<u8> = batch.iter().flat_map(|v| v.to_le_bytes()).collect();
        Ok(Self { folder, track, bytes: batches * batch.len(), batch })
    }

    /// The bytes on the disk for each byte of samples.
    fn stored_part(&self) -> Result<f64, Failed> {
        Ok(size(&self.folder)? as f64 / self.bytes as f64)
    }

    fn export(&self, way: Way, program: &Path, relay: &Path) -> Result<Measured, Failed> {
        let store = Arc::new(Store::open(&self.folder.join("run.wwt"), StoreOptions::deterministic())?);
        let path = |n: usize| self.folder.join(format!("out-{n}"));
        let module = (way != Way::NoModule).then(|| {
            let text = |path: &Path| path.to_str().map(str::to_owned).ok_or("a path that is no text");
            Ok::<_, Failed>(Bench::new(&text(program)?, &text(relay)?, ExportProgram::start))
        });
        let module = module.transpose()?;
        let _ = reset_peak();
        let start = Instant::now();
        match &module {
            None => self.direct(&store, &path(0))?,
            Some(bench) => self.through(&bench.program, way, &store, &[path(0), path(1)])?,
        }
        for n in 0..if way == Way::Blocks { 2 } else { 1 } {
            File::open(path(n))?.sync_all()?;
        }
        let measured = Measured {
            rate: self.bytes as f64 / start.elapsed().as_secs_f64() / 1e6,
            app: status_bytes("VmHWM:"),
            module: module.as_ref().and_then(|_| peak_of_child()),
        };
        self.compare(&path(0))?;
        std::fs::remove_file(path(0))?;
        Ok(measured)
    }

    fn direct(&self, store: &Arc<Store>, path: &Path) -> Result<(), Failed> {
        let mut columns = Columns {
            track: self.columns(),
            reader: StoreReader::new(store, &[self.track], Pressure::Everything)?,
            rest: vec![],
        };
        let mut file = File::create(path)?;
        while let Some(DataOwned::Samples { values: ValuesOwned::I16(values), .. }) = columns.next()? {
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            file.write_all(&bytes)?;
        }
        Ok(())
    }

    fn through(&self, program: &ExportProgram, way: Way, store: &Arc<Store>, paths: &[PathBuf; 2]) -> Result<(), Failed> {
        let cx = CallContext::local();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
        let exporter = Exporter::new(program, &cx);
        if way == Way::Columns {
            let reader = StoreReader::new(store, &[self.track], Pressure::Everything)?;
            let source = Columns { track: self.columns(), reader, rest: vec![] };
            let outputs: Vec<Box<dyn Output>> = vec![Box::new(File::create(&paths[0])?)];
            runtime.block_on(exporter.export_to(&order(&trial(), "wav", "Bench"), &mut [Box::new(source)], outputs, &on))?;
            return Ok(());
        }
        let source = StoredTrack {
            track: self.blocks(),
            store: Arc::clone(store),
            tracks: vec![self.track],
        };
        let outputs: Vec<Box<dyn Output>> = vec![Box::new(File::create(&paths[0])?), Box::new(File::create(&paths[1])?)];
        let order = order(&trial(), "sigmf", "Bench");
        runtime.block_on(exporter.over_blocks(program).export_to(&order, &mut [Box::new(source)], outputs, &on))?;
        Ok(())
    }

    fn frames(&self) -> u64 {
        (self.bytes / FRAME_BYTES) as u64
    }

    fn track_of(shape: ShapeOwned) -> TrackOwned {
        let clock = TrackClock {
            ticks_per_second: Ratio { num: 1_000_000_000, den: 1 },
            start: 0,
            wall_zero: None,
        };
        TrackOwned {
            name: "iq".into(),
            source: String::new(),
            clock,
            facts: vec![],
            shape,
        }
    }

    /// The two parts of a sample as channels of their own.
    fn columns(&self) -> TrackOwned {
        Self::track_of(ShapeOwned::Samples {
            channels: vec![channel("I"), channel("Q")],
            stored: Stored::I16,
            rate: Ratio { num: 125_000_000, den: 1 },
            first: 0,
            frames: Some(self.frames()),
            missing: Some(0),
        })
    }

    fn blocks(&self) -> TrackOwned {
        Self::track_of(ShapeOwned::SampleBlocks {
            channels: vec![channel("RX")],
            stored: Stored::I16,
            rate: Ratio { num: 125_000_000, den: 1 },
            first: 0,
            frames: Some(self.frames()),
            missing: Some(0),
            recorded: RecordedOwned {
                parts: Parts::Iq,
                held: 1,
                picked: vec![0],
                is_scaled: false,
                inputs: vec![RecordedInput { first_item: 0, end_item: self.frames(), shift: 0 }],
            },
        })
    }

    /// Fails unless the file at `path` ends in the samples: a WAV file has a head before them.
    fn compare(&self, path: &Path) -> Result<(), Failed> {
        let mut file = File::open(path)?;
        let head = file.metadata()?.len().checked_sub(self.bytes as u64).ok_or("a file shorter than its samples")?;
        file.seek(SeekFrom::Start(head))?;
        let mut file = BufReader::with_capacity(1 << 20, file);
        let mut got = vec![0; self.batch.len()];
        for at in 0..self.bytes / self.batch.len() {
            file.read_exact(&mut got)?;
            if got != self.batch {
                return Err(format!("batch {at} of {} differs", path.display()).into());
            }
        }
        Ok(())
    }
}

fn channel(name: &str) -> ChannelOwned {
    ChannelOwned {
        name: name.into(),
        unit: String::new(),
        description: String::new(),
        scale: None,
    }
}

/// The samples of the recording in blocks of columns.
struct Columns {
    track: TrackOwned,
    reader: StoreReader,
    /// Numbers of a stored chunk that did not fit the block before, the last ones first.
    rest: Vec<Vec<i16>>,
}

impl Source for Columns {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        loop {
            if let Some(values) = self.rest.pop() {
                return Ok(Some(DataOwned::Samples { missing: 0, values: ValuesOwned::I16(values) }));
            }
            match self.reader.poll_next(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(Ok(Some(News::Samples(batch)))) => {
                    let SampleValues::I16(values) = batch.values else {
                        return Err("samples of another type".into());
                    };
                    self.rest = values.chunks(COLUMN_NUMBERS).rev().map(<[i16]>::to_vec).collect();
                }
                Poll::Ready(Ok(Some(_))) => {}
                Poll::Ready(Ok(None)) => return Ok(None),
                Poll::Ready(Err(e)) => return Err(e.into()),
                Poll::Pending => return Err("a closed run that is still written".into()),
            }
        }
    }
}

/// The bytes of all files below `folder`.
fn size(folder: &Path) -> Result<u64, Failed> {
    let mut sum = 0;
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        sum += if path.is_dir() { size(&path)? } else { path.metadata()?.len() };
    }
    Ok(sum)
}

/// The most memory a program held that this one started; None where the system does not say.
fn peak_of_child() -> Option<u64> {
    let me = std::process::id().to_string();
    let of = |status: &str, key: &str| status.lines().find_map(|l| Some(l.strip_prefix(key)?.split_whitespace().next()?.to_owned()));
    let mut found = None;
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        if of(&status, "PPid:").as_deref() == Some(&me) {
            let kib: Option<u64> = of(&status, "VmHWM:").and_then(|kib| kib.parse().ok());
            found = found.max(kib.map(|kib| kib << 10));
        }
    }
    found
}
