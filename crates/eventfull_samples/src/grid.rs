//! Grid runs: a spectrogram written as a grid track (a series with a frequency axis beside time), read back through
//! the store, for the heat-map lane.

use std::path::Path;
use std::time::Duration;

use eventfull_core::TrackId;
use eventfull_datagen::spectrum::{SPECTRUM_BINS, SPECTRUM_FFT, SPECTRUM_HOP, SPECTRUM_RATE_HZ, spectrum_step};
use eventfull_store::{ChainReader, CloseAs, ProjectPieces, ReadMode, RunOptions, RunReader, RunWriter};
use eventfull_time::{Clock, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    AxisCoordsOwned, DimensionOwned, Element, ElementDesc, FixedAxisOwned, GridDefOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned,
};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::cache::Key;
use crate::{SampleError, ns_clock};

/// The spectrogram's length: the recording's.
pub const SPECTROGRAM: Duration = Duration::from_secs(6);
/// Bins of a tile along the frequency axis.
pub const TILE_BINS: u32 = 4;
/// A level-0 summary node holds 2^this time steps.
const BASE_SHIFT: u8 = 4;
/// Time steps pushed at a time.
const BLOCK_STEPS: u64 = 256;
/// The frequency axis' step is exact at this scale: 187.5 Hz is 1875 tenths.
const AXIS_SCALE: i8 = -1;

/// A finished run of one grid track, opened read-only from the [cache](crate::cache).
pub struct GridRun {
    reader: RunReader,
    track: TrackId,
    clock: Clock,
}

impl GridRun {
    /// The chain holding the track.
    pub fn chain(&self) -> &ChainReader<ProjectPieces> {
        self.reader.chain_of(self.track)
    }

    /// The track's id.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

/// The unit of a frequency axis: hertz, as exact_units names it.
pub fn hz_unit() -> TypeRefOwned {
    TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(0, 1, 0)),
        path: "Hz".to_owned(),
        wire: None,
    }
}

/// Time steps of the spectrogram of [SPECTROGRAM]: every whole window of the recording.
pub fn spectrogram_steps() -> u64 {
    (SPECTROGRAM.as_secs() * u64::from(SPECTRUM_RATE_HZ) - u64::from(SPECTRUM_FFT)) / u64::from(SPECTRUM_HOP) + 1
}

/// The definition of the spectrogram of input `label` on clock number `clock`, a 1 ns clock: linear power per
/// frequency bin, one time step a hop, tiles of [TILE_BINS] bins.
pub(crate) fn def(label: &str, clock: u32) -> TrackDefOwned {
    // a hop of 512 samples at 192 kHz is 8 000 000/3 ns
    let period = Ratio64::new(1_000_000_000 * u64::from(SPECTRUM_HOP), u64::from(SPECTRUM_RATE_HZ)).expect("a hop is a period");
    let step = u64::from(SPECTRUM_RATE_HZ) * 10 / u64::from(SPECTRUM_FFT);
    let axis = FixedAxisOwned {
        name: "frequency".into(),
        extent: UNib32(SPECTRUM_BINS),
        tile_extent: UNib32(TILE_BINS),
        unit: Some(hz_unit()),
        scale: Magnitude::pow10(AXIS_SCALE),
        coords: AxisCoordsOwned::Regular { origin: 0, step: i64::try_from(step).expect("a bin is narrow") },
        downsample: true,
    };
    TrackDefOwned {
        number: ww_tape::TrackNum::MIN,
        key: ww_tape::track_key(0x5a3f, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![
            DimensionOwned { name: "input".into(), value: label.into() },
            DimensionOwned { name: "producer".into(), value: "spectrogram".into() },
        ],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::F32), unit: None },
        label: format!("{label} spectrogram"),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: BASE_SHIFT,
                stats: SeriesStats::all(ElementDesc::of(Element::F32)),
                clip: None,
            }),
            media: None,
            axes: vec![axis],
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Writes the spectrogram of `seed` as a finished run into folder `dir`.
fn write_grid(dir: &Path, clock: &Clock, seed: u64) -> Result<(), SampleError> {
    let mut w = crate::run_file(dir, RunOptions::deterministic())?;
    let number = w.add_clock(clock)?;
    write_spectrogram(&mut w, &def("mic", number), seed, Tick(0))?;
    w.close(CloseAs::Closed)?;
    Ok(())
}

/// Writes the spectrogram of `seed` as grid track `def` of `w`'s run, its clock a 1 ns clock, of a recording starting at
/// `from`; answers the track's id.
pub(crate) fn write_spectrogram(w: &mut RunWriter, def: &TrackDefOwned, seed: u64, from: Tick) -> Result<TrackId, SampleError> {
    // the first window's centre, to the nearest nanosecond
    let first = Tick(from.0 + i64::from(SPECTRUM_FFT / 2) * 1_000_000_000 / i64::from(SPECTRUM_RATE_HZ));
    let mut g = w.add_grid_track::<f32>(def, first, None)?;
    let steps = spectrogram_steps();
    let mut block = Vec::new();
    for from in (0..steps).step_by(BLOCK_STEPS as usize) {
        block.clear();
        for step in from..steps.min(from + BLOCK_STEPS) {
            spectrum_step(seed, step, &mut block);
        }
        g.push(&block)?;
    }
    drop(g);
    Ok(eventfull_store::describe::track_def_id(def))
}

/// The note on the empty grid track of [SampleStore::with_noted_grid](crate::store::SampleStore::with_noted_grid).
pub const NOTED_TEXT: &str = "shorter than one frame: 1000 of 4096 samples";

/// The ticks of the host clock the note of [NOTED_TEXT] is over: from 0.5 s to 1 s.
///
/// # Panics
///
/// Never: 0.5 s comes before 1 s.
pub fn noted_span() -> TickSpan {
    TickSpan::new(Tick(500_000_000), Tick(1_000_000_000)).expect("0.5 s comes before 1 s")
}

/// Writes grid track `def` of `w`'s run without a time step, with the note [NOTED_TEXT] over [noted_span]: a
/// spectrogram of a sound shorter than one frame. Answers the track's id.
pub(crate) fn write_noted(w: &mut RunWriter, def: &TrackDefOwned) -> Result<TrackId, SampleError> {
    let id = eventfull_store::describe::track_def_id(def);
    let mut g = w.add_grid_track::<f32>(def, noted_span().start(), None)?;
    g.seal()?;
    drop(g);
    w.note(id, noted_span(), NOTED_TEXT)?;
    Ok(id)
}

/// The spectrogram of `seed`, [SPECTROGRAM] of a 192 kHz microphone ([eventfull_datagen::spectrum]), as a finished
/// run of one grid track on a 1 ns clock: from the [cache](crate::cache), written when it is not there yet.
pub fn chirp_run(seed: u64) -> Result<GridRun, SampleError> {
    let clock = ns_clock()?;
    let key = Key::new("chirp_grid").u64(seed).u64(SPECTROGRAM.as_secs()).u64(u64::from(TILE_BINS));
    let dir = crate::cache::folder(&key, |dir| write_grid(dir, &clock, seed))?;
    let (project, run) = crate::cache::project_run(&dir)?;
    let reader = RunReader::open(&project, run, ReadMode::Prefix)?;
    // a grid lives in the project file, never a stream file of its own: found by its definition
    let track = eventfull_store::describe::track_def_id(&def("mic", 1));
    Ok(GridRun { reader, track, clock })
}

/// Where the second recording of a [LayeredGrid] starts: 2 s past the first's end.
pub const SECOND_FROM: Tick = Tick(8_000_000_000);

/// Two recordings' spectrograms on one grid track (TL-255).
///
/// As with a spectrogram of each file placed on a lane, the first starts at tick 0 and the second at [SECOND_FROM].
/// Each is a run of its own, put over its recording's ticks, with nothing between them.
pub struct LayeredGrid {
    /// The store, shared with what reads it.
    pub store: std::sync::Arc<eventfull_store::Store>,
    /// The grid track.
    pub track: TrackId,
    /// The runs, the first recording's first.
    pub runs: [eventfull_core::RunId; 2],
    _dir: tempfile::TempDir,
}

impl LayeredGrid {
    /// Both spectrograms of `seed`, in a scratch folder of their own.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, false)
    }

    /// [Self::new] with the second recording on [FILE_CLOCK](crate::FILE_CLOCK) from its tick 0, a file's own clock
    /// that a manual map places at [SECOND_FROM] on the host's (TL-263): the same picture on the host's clock.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn placed(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, true)
    }

    /// Both spectrograms of `seed`; the second on a file's clock where `placed`.
    fn build(seed: u64, placed: bool) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir().map_err(SampleError::Io)?;
        let options = eventfull_store::StoreOptions::deterministic();
        let store = eventfull_store::Store::open(&dir.path().join("grid.wwt"), options)?;
        if placed {
            crate::place_file(&store, SECOND_FROM, Ratio64::ONE)?;
        }
        let mut runs = Vec::new();
        let mut track = None;
        // a put without a range hides the layers below it: the file's run goes first
        let order = if placed { [1, 0] } else { [0, 1] };
        for nonce in order {
            let on_file = placed && nonce == 1;
            let from = if nonce == 1 { SECOND_FROM } else { Tick(0) };
            let clock = if on_file { crate::file_clock()? } else { ns_clock()? };
            let mut w = store.begin_run(&crate::record(), RunOptions { nonce, ..RunOptions::deterministic() })?;
            let number = w.add_clock(&clock)?;
            let at = if on_file { Tick(0) } else { from };
            let id = write_spectrogram(&mut w, &def("mic", number), seed.wrapping_add(nonce), at)?;
            let run = w.id();
            w.close(CloseAs::Closed)?;
            // a few seconds of nanoseconds
            let length: i64 = SPECTROGRAM.as_nanos().try_into().ok().ok_or(SampleError::Empty)?;
            let end = Tick(from.0 + length);
            let span = eventfull_time::TickSpan::new(from, end).ok_or(SampleError::Empty)?;
            // the file's run is put whole: its map places it
            let range = (!on_file).then_some(eventfull_core::ClockSpan { clock: crate::HOST, span });
            store.put(run, &[id], range, eventfull_store::Aborted::Refuse)?;
            runs.push((nonce, run));
            track = Some(id);
        }
        runs.sort_by_key(|(nonce, _)| *nonce);
        let runs: Vec<_> = runs.into_iter().map(|(_, run)| run).collect();
        let [first, second] = runs.as_slice() else {
            return Err(SampleError::Empty);
        };
        Ok(Self {
            store: std::sync::Arc::new(store),
            track: track.ok_or(SampleError::Empty)?,
            runs: [*first, *second],
            _dir: dir,
        })
    }
}
