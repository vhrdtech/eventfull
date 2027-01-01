//! Series of bits written into a store, and the signals of models written so: [Written], [SeriesMaker].

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_signal::{Alphabet, GapCause, Level, SignalRead};
use eventfull_signal_store::{RunSignals, SeriesSignal};
use eventfull_signal_testkit::{Maker, Model, Shape, Slot, Value};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, MemoryBound, RunOptions, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, Ticks};
use exact_units::{Bytes, Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::index::IndexPolicy;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "probe".into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A series of `channels` channels of `element` on the run's clock `clock`.
pub fn series_def(clock: u32, element: Element, channels: u32, period: Ratio64) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x1a),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        label: "probe".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(channels),
            period,
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Where a series is written.
pub enum Place {
    /// A project file, the series in a file of its own.
    File(tempfile::TempDir),
    /// A store in memory of this bound.
    Memory(MemoryBound),
}

impl Place {
    pub fn file() -> Self {
        Self::File(tempfile::tempdir().expect("scratch"))
    }
}

/// Nodes of 16 samples and up.
pub fn summaries() -> SeriesSummarySpec {
    SeriesSummarySpec {
        base_shift: SeriesSummarySpec::BASE_SHIFT_MIN,
        stats: SeriesStats::all(ElementDesc::of(Element::Bool)),
        clip: None,
    }
}

/// A run with one series, still written.
pub struct Written {
    pub series: Option<SeriesWriter>,
    pub writer: Option<StoreWriter>,
    pub store: Store,
    pub run: RunId,
    pub track: TrackId,
    /// Goes last
    pub place: Place,
}

impl Written {
    /// A run on clock `key` whose series of bits begins at tick `start`.
    pub fn begin(place: Place, key: ClockKey, (channels, period): (u32, Ratio64), start: i64) -> Self {
        Self::begin_as(place, (key, Element::Bool), (channels, period), start, RunOptions::deterministic())
    }

    pub fn begin_as(
        place: Place,
        (key, element): (ClockKey, Element),
        (channels, period): (u32, Ratio64),
        start: i64,
        options: RunOptions,
    ) -> Self {
        Self::begin_with(place, (key, element), (channels, period), (start, None), options)
    }

    /// [Self::begin_as], the series keeping `summaries`.
    pub fn begin_with(
        place: Place,
        (key, element): (ClockKey, Element),
        (channels, period): (u32, Ratio64),
        (start, summaries): (i64, Option<SeriesSummarySpec>),
        options: RunOptions,
    ) -> Self {
        let store = match &place {
            Place::File(dir) => Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()),
            Place::Memory(bound) => Store::memory(StoreOptions::deterministic(), *bound),
        };
        let store = store.expect("a store");
        let mut writer = store.begin_run(&record(), options).expect("a run");
        let clock = Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "probe".into());
        let clock = writer.add_clock(&clock.expect("a clock")).expect("a clock");
        let mut def = series_def(clock, element, channels, period);
        if let TrackKindOwned::Series(series) = &mut def.kind {
            series.summaries = summaries;
        }
        let series = writer.add_series_track(&def, Tick(start), None, SeriesChain::Own).expect("a series");
        let (run, track) = (writer.id(), track_def_id(&def));
        Self {
            series: Some(series),
            writer: Some(writer),
            store,
            run,
            track,
            place,
        }
    }

    pub fn series(&mut self) -> &mut SeriesWriter {
        self.series.as_mut().expect("still written")
    }

    pub fn close(&mut self) {
        self.series = None;
        if let Some(mut writer) = self.writer.take() {
            writer.close(CloseAs::Closed).expect("closed");
        }
    }

    pub fn signal(&self) -> SeriesSignal {
        let run = RunSignals::open(&self.store, self.run).expect("the run");
        run.series(&self.store, self.track).expect("a signal")
    }

    fn file(&self) -> PathBuf {
        let Place::File(dir) = &self.place else {
            panic!("a series in a file")
        };
        eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&dir.path().join("p.wwt")), self.run, self.track)
    }

    /// The chunks of the series that begin at the samples `first`, each with a byte `from_end` before its end flipped.
    pub fn damage(&self, first: &[u64], from_end: u64) {
        self.store.project().flush().expect("written");
        let run = self.store.read_run(self.run).expect("the run");
        let chunks = run.chain_of(self.track).chunks(self.track).expect("chunks");
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(self.file()).expect("the series' file");
        for first in first {
            let chunk = chunks.iter().find(|c| c.first_item == *first).expect("a chunk begins there");
            let at = SeekFrom::Start(chunk.offset + u64::from(chunk.len) - from_end);
            let mut byte = [0];
            file.seek(at).expect("in the file");
            file.read_exact(&mut byte).expect("a byte");
            file.seek(at).expect("in the file");
            file.write_all(&[byte[0] ^ 0xff]).expect("damaged");
        }
    }
}

/// Bytes before a chunk's end that lie in its samples: its CRC comes last.
pub const IN_SAMPLES: u64 = 9;

/// The models as series of bits: closed or still written, in a file or in memory, a gap as a new grid or as a damaged
/// chunk.
#[derive(Default)]
pub struct SeriesMaker {
    /// With bit summaries, a node for each 16 samples
    summaries: bool,
    /// The runs of the signals made: a signal reads its files as it goes
    kept: Mutex<Vec<Written>>,
}

fn bits(value: &Value) -> impl Iterator<Item = bool> + '_ {
    value.iter().map(|level| *level == Level::ALL[1])
}

/// Samples at a tick of `model`.
fn per_tick(model: &Model) -> u64 {
    model.several().max(1) as u64
}

fn period(model: &Model) -> Ratio64 {
    let several = per_tick(model);
    assert!(several == 1 || model.step == 1, "several samples in a tick lie closer than one");
    Ratio64::new(model.step as u64, several).expect("a period")
}

/// Pushes the samples of `model` from its first level on, and gives the first samples of the chunks to be damaged.
fn push(series: &mut SeriesWriter, model: &Model, start: usize) -> Vec<u64> {
    let several = per_tick(model) as usize;
    let mut level: Value = Vec::new();
    let (mut samples, mut damaged) = (0, Vec::new());
    let mut is_known = true;
    for tick in (start..model.slots.len()).step_by(model.step as usize) {
        let values = match &model.slots[tick] {
            Slot::Known(values) => values.as_slice(),
            Slot::Gap { cause: GapCause::Damaged, .. } => &[],
            Slot::Gap { .. } => {
                is_known = false;
                continue;
            }
        };
        let is_lost = !model.is_known(tick as i64);
        if !is_known {
            series.gap(Tick(tick as i64)).expect("a gap");
            is_known = true;
        }
        // a damaged chunk holds nothing but what is lost
        if is_lost != (tick > start && matches!(&model.slots[tick - model.step as usize], Slot::Gap { cause: GapCause::Damaged, .. })) {
            series.seal().expect("a chunk ends");
            if is_lost {
                damaged.push(samples);
            }
        }
        for i in 0..several {
            if let Some(value) = values.get(i) {
                level.clone_from(value);
            }
            let sample: Vec<bool> = bits(&level).collect();
            series.push_samples(&sample).expect("a sample");
            samples += 1;
        }
    }
    if !damaged.is_empty() {
        // the block behind a chunk brings the index that lists it
        series.seal().expect("a chunk ends");
    }
    damaged
}

impl SeriesMaker {
    /// Series that keep bit summaries.
    pub fn summed() -> Self {
        Self { summaries: true, ..Self::default() }
    }
}

impl Maker for SeriesMaker {
    fn make(&self, model: &Model) -> Arc<dyn SignalRead> {
        let start = model.slots.iter().position(|s| matches!(s, Slot::Known(_))).expect("a level");
        let is_damaged = model.slots.iter().any(|s| matches!(s, Slot::Gap { cause: GapCause::Damaged, .. }));
        let place = if is_damaged {
            Place::file()
        } else {
            Place::Memory(MemoryBound::dropping(1 << 30))
        };
        let shape = (model.info.width.get(), period(model));
        // an index after each chunk: what follows a damaged one that no index lists is not read
        let index = IndexPolicy { bytes: Bytes::new(1), ..IndexPolicy::default() };
        let options = RunOptions { index, ..RunOptions::deterministic() };
        let spec = self.summaries.then(summaries);
        let mut written = Written::begin_with(place, (model.info.clock, Element::Bool), shape, (start as i64, spec), options);
        let damaged = push(written.series(), model, start);
        if model.is_ended {
            written.close();
        }
        if !damaged.is_empty() {
            written.damage(&damaged, IN_SAMPLES);
        }
        let signal = written.signal();
        self.kept.lock().expect("no test panicked").push(written);
        Arc::new(signal)
    }

    fn shapes(&self) -> Vec<Shape> {
        let base = Shape {
            width: 1,
            alphabet: Alphabet::Two,
            ticks: 30,
            several: 1,
            step: 1,
            gap_every: 9,
        };
        vec![
            base,
            Shape { width: 5, step: 3, ..base },
            Shape { width: 2, several: 2, ticks: 20, ..base },
            Shape { width: 70, ticks: 20, ..base },
        ]
    }

    fn alphabet(&self) -> Alphabet {
        Alphabet::Two
    }

    fn cause(&self, cause: GapCause, is_last: bool) -> GapCause {
        match cause {
            // samples of it lie up to where the series ends
            _ if is_last => GapCause::Damaged,
            GapCause::NotRecorded | GapCause::Dropped => GapCause::NotRecorded,
            _ => GapCause::Damaged,
        }
    }

    fn early(&self, model: &Model) -> Ticks {
        // a period, rounded up to whole ticks
        Ticks(model.step)
    }

    fn may_grow_from_gap(&self) -> bool {
        // no index lists the last chunk before the run closes, and a damaged one is not told of then
        false
    }

    fn models_per_shape(&self) -> u64 {
        12
    }
}
