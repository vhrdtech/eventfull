//! A series lane over runs of many lengths, those just before and after each summary level gets its first block among them
//! (CORE-272): a level a lane could use is there only from then on, and until then a finer one, the reader's own fold or raw
//! samples have to reach the newest sample within the lane's bounds.

use eventfull_core::{RunId, TrackId};
use eventfull_samples::ns_clock;
use eventfull_store::{CloseAs, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use eventfull_view::Orientation;
use eventfull_view::series::{self, Channels, FOLD_LEN_MIN_PX, SeriesBudget, SeriesLane, SeriesLaneInput, SeriesTrack};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};

use crate::series_runs::axis;

const RATE_HZ: u32 = 10_000;
/// Samples of a node of level 0, and nodes of a level under one of the next.
const NODE: usize = 64;
const FANOUT: usize = 16;

/// What a run holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    One,
    Three,
    Eight,
    Bits,
}

impl Kind {
    fn channels(self) -> usize {
        match self {
            Self::Three => 3,
            Self::Eight => 8,
            Self::One | Self::Bits => 1,
        }
    }
}

fn def(clock: u32, kind: Kind) -> TrackDefOwned {
    let element = ElementDesc::of(if kind == Kind::Bits { Element::Bool } else { Element::I32 });
    let channels = u32::try_from(kind.channels()).expect("few");
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xadc),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label: "adc".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(channels),
            period: Ratio64::int(1_000_000_000 / u64::from(RATE_HZ)).expect("positive"),
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec { base_shift: 6, stats: SeriesStats::all(element), clip: None }),
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A run of `samples` samples in a project that stays open.
struct Run {
    store: Store,
    /// None once it is closed, else what keeps the run being written.
    _writer: Option<StoreWriter>,
    of: (RunId, TrackId),
    _dir: tempfile::TempDir,
}

impl Run {
    fn new(options: RunOptions, (samples, kind): (usize, Kind), (chain, closed): (SeriesChain, bool)) -> Self {
        let dir = tempfile::tempdir().expect("scratch");
        let store = Store::open(&dir.path().join("lengths.wwt"), StoreOptions::deterministic()).expect("a store");
        let mut w = store.begin_run(&crate::heatmap_levels::record("adc"), options).expect("a run");
        let clock = w.add_clock(&ns_clock().expect("a clock")).expect("added");
        let d = def(clock, kind);
        let mut s = w.add_series_track(&d, Tick(0), None, chain).expect("a series");
        let value = |i: usize| i32::try_from((i * 37) % 20_011).expect("small") - 10_000;
        let values: Vec<i32> = (0..samples * kind.channels()).map(value).collect();
        // chunks of no common size with a node or a block
        for part in values.chunks(kind.channels() * 3_001) {
            if kind == Kind::Bits {
                s.push_samples(&part.iter().map(|v| *v > 0).collect::<Vec<bool>>()).expect("samples");
            } else {
                s.push_samples(part).expect("samples");
            }
            s.seal().expect("sealed");
        }
        drop(s);
        let of = (w.id(), eventfull_store::describe::track_def_id(&d));
        let mut writer = Some(w);
        if closed && let Some(mut w) = writer.take() {
            w.close(CloseAs::Closed).expect("closed");
        }
        store.project().flush().expect("flushed");
        Self { store, _writer: writer, of, _dir: dir }
    }

    /// The first frame of the whole run over `len` points, by a reader that has read nothing; and the raw samples a point
    /// that bound it.
    fn first_frame(&self, samples: usize, len: f64) -> (SeriesLane, f64) {
        let run = self.store.read_run(self.of.0).expect("read");
        let chain = run.chain_of(self.of.1);
        let track = SeriesTrack::open(chain, self.of.1).expect("a track");
        let c = ns_clock().expect("the clock");
        #[expect(clippy::cast_precision_loss, reason = "a few million samples")]
        let seconds = samples as f64 / f64::from(RATE_HZ);
        let input = SeriesLaneInput {
            budget: SeriesBudget::default(),
            digits: series::Digits::DEFAULT,
            digits_from: series::DigitsFrom::Span,
            width: series::NumberWidth::Natural,
            readout: series::CursorReadout::Held,
            end: None,
            axis: &axis(&c, 0.0, seconds, len),
            clock: &c,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: 72.0,
            channels: Channels::Overlay,
            unit: "".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
        };
        let raw_max = SeriesBudget::default().raw_samples_per_px(&track);
        (series::layout(chain, &track, &input).expect("a lane"), raw_max)
    }
}

/// The first frame of a run of any length draws as far as it does with 2 KiB summary blocks, whether the newest samples
/// are in a block of level 0 or not yet, in the project file and in a stream file: while the run is written and after its close, before its piece ends.
#[test]
fn a_run_of_any_length_draws_as_far_as_with_small_blocks() {
    let runs = [Kind::One, Kind::Three, Kind::Eight, Kind::Bits]
        .into_iter()
        .flat_map(|kind| [SeriesChain::Shared, SeriesChain::Own].map(|chain| (kind, chain)))
        .flat_map(|(kind, chain)| [false, true].map(|closed| (kind, chain, closed)));
    std::thread::scope(|scope| {
        for (kind, chain, closed) in runs {
            scope.spawn(move || {
                for samples in lengths() {
                    let of = |options| Run::new(options, (samples, kind), (chain, closed));
                    let small = of(RunOptions { summary_block_bytes: 2 << 10, ..RunOptions::deterministic() });
                    let run = of(RunOptions::deterministic());
                    for len in LENS {
                        let what = format!("{kind:?}, {chain:?}, closed {closed}, {samples} samples, {len} points");
                        let (lane, raw) = run.first_frame(samples, len);
                        let (of_small, _) = small.first_frame(samples, len);
                        let to = |lane: &SeriesLane| lane.truncated_at.unwrap_or(f64::INFINITY);
                        assert!(to(&lane) >= to(&of_small), "{what}: {:?}, else {:?}", lane.truncated_at, of_small.truncated_at);
                        #[expect(clippy::cast_precision_loss, reason = "a few thousand")]
                        let (read, folded) = (lane.samples_read as f64, lane.samples_folded as f64);
                        // a bound may end within a node or a sample at each end of a stretch
                        assert!(read <= raw * len + 6.0, "{what}: {read} samples read");
                        assert!(folded <= (raw * len.max(FOLD_LEN_MIN_PX)).ceil(), "{what}: {folded} samples folded");
                    }
                }
            });
        }
    });
}

/// Points of a lane, from a thumbnail's to a narrow window's.
const LENS: [f64; 6] = [20.0, 40.0, 60.0, 100.0, 200.0, 400.0];

/// Lengths of a run in samples: just before and after a level gets its first block, of 16 to 1,024 nodes, and between.
fn lengths() -> Vec<usize> {
    let level0 = [16, 32, 64, 128, 256, 512, 1024].map(|nodes| nodes * NODE);
    let above = [16, 32, 64, 128]
        .map(|nodes| nodes * NODE * FANOUT)
        .into_iter()
        .chain([16, 32, 64].map(|nodes| nodes * NODE * FANOUT * FANOUT));
    let around = level0
        .into_iter()
        .chain(above)
        .flat_map(|first| [first - 1, first + 1, first + first / 3, 2 * first - 1]);
    let mut all: Vec<usize> = around.chain([500, 1_500, 6_000, 1_500_000]).collect();
    all.sort_unstable();
    all.dedup();
    all
}
