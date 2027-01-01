//! Samples in a store, given as recorded blocks.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_export_host::{BlockSource, Blocks, Recording, SourceError};
use eventfull_export_module::api::{
    ChannelOwned, Clock, FrameGrid, Parts, Ratio, RecordedInput, RecordedOwned, ShapeOwned, Stored, TrackOwned,
};
use eventfull_export_module::feed::SampleValues;
use eventfull_export_module::{Items, items};
use eventfull_feed_store::{StoreReader, StoreSource, StoreTrack};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, MemoryBound, Pressure, RunOptions, SeriesChain, SeriesWriter, Store, StoreError, StoreOptions};
use eventfull_time::{Clock as StoreClock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::{
    ClockNum, Codec, ElementDesc, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment, TrackDefOwned, TrackKindOwned, TrackNum,
    TrackRepeat,
};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::clip::channel;

/// The ticks a second of the recording's clock.
const TICKS: u64 = 1_000_000_000;

/// Samples to record in a store: runs, each of stretches without a gap.
#[derive(Debug, Clone)]
pub struct Take {
    /// Whether a channel is one number or an I/Q pair.
    pub parts: Parts,
    /// The channels.
    pub channels: u16,
    /// Frames a second.
    pub rate: Ratio,
    /// What a stored number is worth in each run.
    pub scales: Vec<Magnitude>,
    /// How the samples are compressed; none is the store's own choice.
    pub codec: Option<Codec>,
    /// Whether the track gets a file of its own.
    pub is_own_file: bool,
    /// The most frames of a chunk, which is a block of the feed.
    pub chunk: u32,
    /// The runs: the first tick of each stretch, on a clock of 1 GHz, and its numbers. All are of one type.
    pub runs: Vec<Vec<(i64, SampleValues)>>,
}

impl Take {
    /// One run of samples without a gap at `rate` frames a second, in small chunks.
    pub fn of(parts: Parts, channels: u16, rate: u64, values: impl Into<SampleValues>) -> Self {
        Self {
            parts,
            channels,
            rate: Ratio { num: rate, den: 1 },
            scales: vec![Magnitude::ONE],
            codec: None,
            is_own_file: false,
            chunk: 50,
            runs: vec![vec![(0, values.into())]],
        }
    }

    /// Recorded in memory.
    ///
    /// # Panics
    ///
    /// When the store does not take it.
    pub fn in_memory(&self) -> StoredTrack {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store");
        self.record(&Arc::new(store))
    }

    /// Recorded in `store`, and all of it to export.
    ///
    /// # Panics
    ///
    /// When the store does not take it.
    pub fn record(&self, store: &Arc<Store>) -> StoredTrack {
        let scalar = self.runs.iter().flatten().next().expect("a stretch of samples").1.scalar();
        let parts = self.parts.count().expect("parts of the contract");
        let element = ElementDesc::of_scalar(scalar, u32::try_from(parts).expect("one or two"));
        let lanes = usize::from(self.channels) * parts;
        let period = Ratio64::new(TICKS * self.rate.den, self.rate.num).expect("a period");
        let clock = Clock {
            ticks_per_second: Ratio { num: TICKS, den: 1 },
            start: 0,
            wall_zero: Some(1_763_200_000_000_000_000),
        };
        let first = self.runs.iter().flatten().next().expect("a stretch of samples").0;
        let grid = FrameGrid::new(clock.ticks_per_second, self.rate, first).expect("a grid");
        let (mut inputs, mut tracks) = (Vec::new(), Vec::new());
        let (mut next, mut held) = (0_u64, 0_u64);
        for (n, run) in self.runs.iter().enumerate() {
            let scale = self.scales.get(n).or(self.scales.last()).copied().unwrap_or(Magnitude::ONE);
            let def = definition(element, self.channels, period, scale);
            tracks.push(self.write_run(store, n, run, &def));
            let mut items = 0;
            for (tick, values) in run {
                let count = (values.len() / lanes) as u64;
                next = grid.place(*tick, next).expect("a frame") + count;
                items += count;
            }
            held += items;
            inputs.push(RecordedInput { first_item: 0, end_item: items, shift: 0 });
        }
        let track = TrackOwned {
            name: "Antenna 1".to_owned(),
            source: "Bench radio".to_owned(),
            clock,
            facts: Vec::new(),
            shape: ShapeOwned::SampleBlocks {
                channels: (0..self.channels)
                    .map(|n| ChannelOwned { description: String::new(), ..channel(&format!("CH{n}"), "") })
                    .collect(),
                stored: stored(self.runs.iter().flatten().map(|(_, values)| values).next().expect("a stretch of samples")),
                rate: self.rate,
                first,
                frames: Some(next),
                missing: Some(next - held),
                recorded: RecordedOwned {
                    parts: self.parts,
                    held: self.channels,
                    picked: (0..self.channels).collect(),
                    is_scaled: false,
                    inputs,
                },
            },
        };
        StoredTrack { track, store: Arc::clone(store), tracks }
    }

    /// Whether the store cut the run into chunks no longer than asked: else a test of any cut would try one.
    fn assert_cut(&self, store: &Store, track: &StoreTrack, frames: u64) {
        let reader = store.read_run(track.run).expect("the run reads");
        let chunks = reader.chain_of(track.id).chunks(track.id).expect("its chunks").len() as u64;
        assert!(
            chunks * u64::from(self.chunk) >= frames,
            "{frames} frames in {chunks} chunks of at most {}",
            self.chunk
        );
    }

    /// The bytes of a frame as it is held in memory.
    fn frame_bytes(&self) -> usize {
        let number = self.runs.iter().flatten().next().and_then(|(_, values)| stored(values).size());
        number.unwrap_or(1) * usize::from(self.channels) * self.parts.count().unwrap_or(1)
    }

    fn write_run(&self, store: &Store, n: usize, run: &[(i64, SampleValues)], def: &TrackDefOwned) -> StoreTrack {
        let record = RunRecordOwned {
            producer: ProducerOwned {
                id: format!("testkit-{n}"),
                version: FullVersionOwned::new("eventfull_export_testkit".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: vec![],
            covers_parts: vec![],
        };
        // a series is cut by its bytes, never by its items
        let options = RunOptions {
            chunk_bytes: self.chunk as usize * self.frame_bytes(),
            ..RunOptions::deterministic()
        };
        let mut writer = store.begin_run(&record, options).expect("a run begins");
        let clock = StoreClock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        let chain = if self.is_own_file { SeriesChain::Own } else { SeriesChain::Shared };
        let first = run.first().map_or(0, |(tick, _)| *tick);
        let mut series = writer.add_series_track(def, Tick(first), self.codec, chain).expect("a track");
        for (at, (tick, values)) in run.iter().enumerate() {
            if at > 0 {
                series.gap(Tick(*tick)).expect("a new stretch");
            }
            push(&mut series, values).expect("samples");
        }
        drop(series);
        let track = StoreTrack {
            number: TrackNum::new(1),
            run: writer.id(),
            id: track_def_id(def),
            first_item: ItemNum::ZERO,
            known_to: None,
        };
        writer.close(CloseAs::Closed).expect("the run closes");
        let numbers: usize = run.iter().map(|(_, values)| values.len()).sum();
        let lanes = usize::from(self.channels) * self.parts.count().unwrap_or(1);
        self.assert_cut(store, &track, (numbers / lanes) as u64);
        track
    }
}

fn definition(element: ElementDesc, channels: u16, period: Ratio64, scale: Magnitude) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: ww_tape::track_key(0xe4b7, &[Segment::Name("samples")]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items: ItemsOwned::Numbers { element, unit: None },
        label: "samples".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(channels.into()),
            period,
            scale,
            summaries: None,
            media: None,
            axes: vec![],
        }),
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

fn push(series: &mut SeriesWriter, values: &SampleValues) -> Result<(), StoreError> {
    match values {
        SampleValues::I8(v) => series.push_samples(v),
        SampleValues::I16(v) => series.push_samples(v),
        SampleValues::I32(v) => series.push_samples(v),
        SampleValues::I64(v) => series.push_samples(v),
        SampleValues::U8(v) => series.push_samples(v),
        SampleValues::U16(v) => series.push_samples(v),
        SampleValues::U32(v) => series.push_samples(v),
        SampleValues::U64(v) => series.push_samples(v),
        SampleValues::F32(v) => series.push_samples(v),
        SampleValues::F64(v) => series.push_samples(v),
        SampleValues::Bool(_) => panic!("the contract has no samples of one bit"),
    }
}

fn stored(values: &SampleValues) -> Stored {
    match values {
        SampleValues::I8(_) => Stored::I8,
        SampleValues::I16(_) => Stored::I16,
        SampleValues::I32(_) => Stored::I32,
        SampleValues::I64(_) => Stored::I64,
        SampleValues::U8(_) => Stored::U8,
        SampleValues::U16(_) => Stored::U16,
        SampleValues::U32(_) => Stored::U32,
        SampleValues::U64(_) => Stored::U64,
        SampleValues::F32(_) => Stored::F32,
        SampleValues::F64(_) => Stored::F64,
        SampleValues::Bool(_) => panic!("the contract has no samples of one bit"),
    }
}

/// A track of samples in a store: what an app gives a module that takes recorded blocks.
#[derive(Clone)]
pub struct StoredTrack {
    /// What it is. A test changes it: the span, the channels picked, what is said to be missing.
    pub track: TrackOwned,
    /// Where it is.
    pub store: Arc<Store>,
    /// The run of each input and its track.
    pub tracks: Vec<StoreTrack>,
}

impl StoredTrack {
    /// The run and the track of input `input`.
    ///
    /// # Panics
    ///
    /// When there is no such input.
    pub fn run(&self, input: usize) -> (RunId, TrackId) {
        let track = self.tracks.get(input).expect("an input of the track");
        (track.run, track.id)
    }

    /// The fields of its shape that a test changes: the frames, how many are missing, the channels and what is recorded.
    ///
    /// # Panics
    ///
    /// When it was made a track of another shape.
    pub fn shape(&mut self) -> (&mut Option<u64>, &mut Option<u64>, &mut Vec<ChannelOwned>, &mut RecordedOwned) {
        match &mut self.track.shape {
            ShapeOwned::SampleBlocks { frames, missing, channels, recorded, .. } => (frames, missing, channels, recorded),
            other => panic!("not recorded blocks: {other:?}"),
        }
    }

    /// The track of input `input`, from the first item wanted on.
    fn begun_at_first(&self, input: usize) -> Result<StoreTrack, SourceError> {
        let ShapeOwned::SampleBlocks { recorded, .. } = &self.track.shape else {
            return Err("not recorded blocks".into());
        };
        let (Some(track), Some(wanted)) = (self.tracks.get(input), recorded.inputs.get(input)) else {
            return Err("no such input".into());
        };
        Ok(StoreTrack { first_item: ItemNum::new(wanted.first_item), ..*track })
    }
}

impl BlockSource for StoredTrack {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn blocks(&mut self, input: usize) -> Result<Recording, SourceError> {
        let track = self.begun_at_first(input)?;
        let mut source = StoreSource::new(Arc::clone(&self.store), vec![track], Pressure::Everything);
        let input = source.inputs()?.pop().ok_or("the store names no input")?;
        Ok(Recording { input, source: Blocks::new(source) })
    }

    fn items(&mut self, input: usize) -> Result<Items, SourceError> {
        let track = self.begun_at_first(input)?;
        Ok(items(StoreReader::new(&self.store, &[track], Pressure::Everything)?))
    }
}
