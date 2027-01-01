//! Tracks made for a test.

use std::future::poll_fn;
use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned};
use eventfull_feed::{FeedSample, Pump, Runs as _};
use eventfull_feed_api::HowOwned;
use eventfull_feed_store::{StoreRuns, StoreTrack};
use eventfull_pipeline::{Item, When};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    BankOptions, BankWriter, CloseAs, EventsOptions, MemoryBound, Pressure, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use futures_lite::future::block_on;
use shrink_wrap::prelude::*;
use ww_tape::bank::LevelsDefOwned;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, FullVersionOwned, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment,
    TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};
use ww_version::VersionOwned;

use crate::gaps::Lossy;

/// Items of a chunk and bytes of a chunk, small so that a short run has many.
const CHUNK_ITEMS: u32 = 64;
const CHUNK_BYTES: usize = 4096;

/// A recording in a store in memory, on one clock of 1 ns: the tracks that go into a job, in the order they are added.
pub struct Tape {
    store: Arc<Store>,
    writer: StoreWriter,
    tracks: Vec<StoreTrack>,
    chunks: Chunks,
}

/// How long the chunks of a run are.
#[derive(Debug, Clone, Copy)]
enum Chunks {
    /// Short: a short run has many
    Short,
    /// As in an app
    Usual,
}

impl Default for Tape {
    fn default() -> Self {
        Self::new()
    }
}

/// A run of the producer `name` in `store`.
fn begin(store: &Store, name: &str, chunks: Chunks) -> Result<StoreWriter, eventfull_store::StoreError> {
    // equal records are one run in a store that gives the same ids each time: a job done again needs another
    let before = store.project().state().runs.len();
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_pipeline_testkit".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{before:040x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    };
    let options = match chunks {
        Chunks::Short => RunOptions {
            chunk_items: CHUNK_ITEMS,
            chunk_bytes: CHUNK_BYTES,
            ..RunOptions::deterministic()
        },
        Chunks::Usual => RunOptions::deterministic(),
    };
    store.begin_run(&record, options)
}

impl Tape {
    /// A recording without tracks. Its chunks are short, and so are those of what a job makes of it.
    ///
    /// # Panics
    ///
    /// When the store does not begin a run.
    pub fn new() -> Self {
        Self::with(Chunks::Short)
    }

    /// The same with the chunks of an app, for a measurement.
    ///
    /// # Panics
    ///
    /// As [new](Self::new).
    pub fn long() -> Self {
        Self::with(Chunks::Usual)
    }

    fn with(chunks: Chunks) -> Self {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store in memory");
        let store = Arc::new(store);
        let mut writer = begin(&store, "recorder", chunks).expect("a run begins");
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        let number = writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        assert_eq!(number, 1, "the number the tracks name");
        Self { store, writer, tracks: Vec::new(), chunks }
    }

    fn def(&self, name: &str, items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
        TrackDefOwned {
            number: TrackNum::new(u32::try_from(self.tracks.len()).expect("few tracks") + 1),
            key: track_key(0xfeed, &[Segment::Name(name)]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items,
            label: name.into(),
            repeat: TrackRepeat::Stream,
            kind,
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        }
    }

    fn add(&mut self, def: &TrackDefOwned) {
        self.tracks.push(StoreTrack {
            // another number than in the run
            number: TrackNum::new(def.number.get() + 10),
            run: self.writer.id(),
            id: track_def_id(def),
            first_item: ItemNum::ZERO,
            known_to: None,
        });
    }

    /// With a track of `items`, in order of their start.
    ///
    /// # Panics
    ///
    /// When the store does not take them.
    #[must_use]
    pub fn items<T: Item, W: Into<When>>(self, name: &str, items: impl IntoIterator<Item = (W, T)>) -> Self {
        self.items_as::<T, T, W>(name, items, [])
    }

    /// The same with `wrong` after them: items of another type in the same track, which do not read as `T`.
    ///
    /// # Panics
    ///
    /// When the store does not take them.
    #[must_use]
    pub fn items_as<T: Item, U: Item, W: Into<When>>(
        mut self,
        name: &str,
        items: impl IntoIterator<Item = (W, T)>,
        wrong: impl IntoIterator<Item = (W, U)>,
    ) -> Self {
        let ty = T::ty();
        self.writer.add_bundle(ty.hash, ty.bundle).expect("the definition of the items");
        let kind = TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false });
        let def = self.def(name, ItemsOwned::ShrinkWrap(ty.reference()), kind);
        // the items come in order: each is final at once
        let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
        let mut track = self.writer.add_events_track_with(&def, in_order).expect("a track");
        let right = items.into_iter().map(|(when, item)| (when, item.to_ww_bytes_owned()));
        let wrong = wrong.into_iter().map(|(when, item)| (when, item.to_ww_bytes_owned()));
        for (when, payload) in right.chain(wrong) {
            let When { start, end } = when.into();
            track.push(start, end, 0, &payload.expect("an item as bytes")).expect("an item");
        }
        self.add(&def);
        self
    }

    /// With a track of samples `period` ticks apart, of `parts` numbers each: 2 for IQ. Each of `stretches` begins at a tick.
    ///
    /// # Panics
    ///
    /// When the store does not take them.
    #[must_use]
    pub fn samples<T: FeedSample>(mut self, name: &str, parts: u8, period: Ratio64, stretches: &[(Tick, Vec<T>)]) -> Self {
        let grid = GridDefOwned {
            channels: UNib32(1),
            period,
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        let items = ItemsOwned::Numbers {
            element: ElementDesc::of_scalar(T::SCALAR, parts.into()),
            unit: None,
        };
        let def = self.def(name, items, TrackKindOwned::Series(grid));
        let first = stretches.first().map_or(Tick(0), |(at, _)| *at);
        let mut track = self.writer.add_series_track(&def, first, None, SeriesChain::Shared).expect("a track");
        for (n, (at, values)) in stretches.iter().enumerate() {
            if n > 0 {
                track.gap(*at).expect("a new stretch");
            }
            track.push_samples(values).expect("samples");
        }
        drop(track);
        self.add(&def);
        self
    }

    /// With a bank of digital signals, which `write` writes, its first levels at tick 0. It is known up to where the last
    /// [advance](BankWriter::advance) says.
    ///
    /// # Panics
    ///
    /// When the store does not take it.
    #[must_use]
    pub fn bank(mut self, name: &str, signals: LevelsDefOwned, write: impl FnOnce(&mut BankWriter)) -> Self {
        let def = self.def(name, ItemsOwned::RawBytes, TrackKindOwned::Levels(signals));
        let mut bank = self.writer.add_bank_track(&def, Tick(0), BankOptions::default()).expect("a bank");
        write(&mut bank);
        drop(bank);
        self.add(&def);
        self
    }

    /// Closes the recording.
    ///
    /// # Panics
    ///
    /// When the run does not close.
    #[must_use]
    pub fn closed(mut self) -> Recording {
        self.writer.close(CloseAs::Closed).expect("the run closes");
        Recording { store: self.store, tracks: self.tracks, chunks: self.chunks }
    }
}

/// A closed recording.
pub struct Recording {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    chunks: Chunks,
}

impl Recording {
    /// The recording as the inputs of a job, whose output goes into `into`.
    pub fn runs(&self, into: &Arc<Store>) -> StoreRuns {
        let (output, chunks) = (Arc::clone(into), self.chunks);
        StoreRuns::new(Arc::clone(&self.store), self.tracks.clone(), Pressure::Everything, move || {
            Ok(begin(&output, "pipeline", chunks)?)
        })
        .with_output(Arc::clone(into))
    }

    /// A copy that misses items at places that `seed` chooses, as after a store that fell behind. The same seed gives the
    /// same copy. Every track misses some, but for one of a few items or samples that all came at once.
    ///
    /// # Panics
    ///
    /// When the copy cannot be written.
    #[must_use]
    pub fn with_gaps(&self, seed: u64) -> Self {
        let store = output();
        let runs = self.runs(&store);
        let (run, mut writer) = runs.begin().expect("a run begins");
        let mut reader = Lossy::new(runs.reader().expect("the recording reads"), seed);
        let mut pump = Pump::default();
        let copied = block_on(poll_fn(|cx| pump.poll(cx, &mut reader, &mut writer)));
        copied.expect("the recording copies");
        runs.end(writer, &HowOwned::Finished).expect("the copy closes");
        let run = stored(run);
        let tracks = self.tracks.iter().map(|track| StoreTrack { run, first_item: ItemNum::ZERO, ..*track }).collect();
        Self { store, tracks, chunks: self.chunks }
    }

    /// The store that holds it, and each of its tracks.
    pub fn stored(&self) -> (&Arc<Store>, &[StoreTrack]) {
        (&self.store, &self.tracks)
    }

    /// How many tracks it has.
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// Whether it has none.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
}

/// A store in memory for what comes out.
///
/// # Panics
///
/// The store does not open.
pub fn output() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store in memory"))
}

/// The id of a run as the store has it.
pub fn stored(run: eventfull_feed_api::RunId) -> RunId {
    RunId { record: run.record, nonce: run.nonce }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::held::held;

    #[test]
    fn a_copy_with_gaps_misses_samples_of_every_track() {
        let ten = Ratio64::new(10, 1).expect("a period");
        let tape = Tape::new()
            .samples("long", 1, ten, &[(Tick(0), vec![7_i16; 5000])])
            .samples("short", 2, ten, &[(Tick(0), vec![7_i16; 40])])
            .closed();
        for seed in 0..20 {
            let copy = tape.with_gaps(seed);
            let run = copy.tracks.first().expect("two tracks").run;
            let counts: Vec<_> = held(&copy.store, run).iter().map(|track| track.samples.len()).collect();
            assert!(matches!(counts[..], [1..5000, 1..40]), "seed {seed}: {counts:?} numbers");
        }
    }
}
