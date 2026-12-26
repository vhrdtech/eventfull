//! Grid tracks written through a run's grid handle: every cell of every time step read back from the project file's
//! tiles, a handle parked and taken again, refusals.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Catalogue, CloseAs, GridValues, ItemRule, Refused, RunOptions, SeriesChain, Store, StoreError, StoreOptions, TrackShape,
};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{
    AxisCoordsOwned, ColumnKind, Element, ElementDesc, FixedAxisOwned, GridDefOwned, SampleShape, TapeReader, TrackDefOwned, TrackKindOwned,
};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

use crate::common::{self, HOST};

/// Cells along the one fixed axis, in tiles of [TILE].
const CELLS: u32 = 10;
const TILE: u32 = 4;
pub(crate) const PERIOD: i64 = 1_000;
const START: i64 = 7_000;

/// A grid of f32 over time and one fixed axis `frequency` of [CELLS] cells, `axes` none for a series.
pub(crate) fn grid(number: u32, axes: Vec<FixedAxisOwned>) -> TrackDefOwned {
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: shrink_wrap::UNib32(1),
            period: Ratio64::new(PERIOD.unsigned_abs(), 1).expect("positive"),
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: 4,
                stats: SeriesStats::all(ElementDesc::of(Element::F32)),
                clip: None,
            }),
            media: None,
            axes,
        }),
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::F32), unit: None },
        ..common::track(number, 1, "spectrum", "s", eventfull_core::EventsDef::INSTANTS)
    }
}

pub(crate) fn frequency() -> Vec<FixedAxisOwned> {
    vec![FixedAxisOwned {
        name: "frequency".to_owned(),
        extent: shrink_wrap::UNib32(CELLS),
        tile_extent: shrink_wrap::UNib32(TILE),
        unit: None,
        scale: Magnitude::pow10(-3),
        coords: AxisCoordsOwned::Regular { origin: 0, step: 187_500 },
        downsample: true,
    }]
}

fn value(step: u64, cell: u32) -> f32 {
    (step * 100 + u64::from(cell)) as f32
}

fn steps(range: Range<u64>) -> Vec<f32> {
    range.flat_map(|t| (0..CELLS).map(move |c| value(t, c))).collect()
}

/// Every cell of grid `def` in the pieces `pieces`, by time step and cell, each read once from its tile's chunk.
fn read_cells(pieces: &[Vec<u8>], def: &TrackDefOwned) -> BTreeMap<(u64, u32), f32> {
    let TrackKindOwned::Series(series) = &def.kind else {
        unreachable!("a grid")
    };
    let bytes = series.to_ww_bytes_owned().expect("encodes");
    let g = ww_tape::GridDef::from_ww_bytes(&bytes).expect("decodes");
    let layout = g.tile_layout().expect("a layout");
    let tiles = layout.tile_box(std::slice::from_ref(&(0..CELLS))).expect("the whole grid");
    let id = ww_tape::TrackId::new(eventfull_store::describe::track_def_id(def).0);
    let shape = SampleShape::scalar(ElementDesc::of(Element::F32));
    let mut cells = BTreeMap::new();
    let mut buf = Vec::new();
    for bytes in pieces {
        let r = TapeReader::open(&bytes[..]).expect("a piece");
        for t in r.grid_tiles(0, id, i64::MIN..i64::MAX, &tiles).expect("tiles") {
            let b = r.read_block(0, &t.entry, &mut buf).expect("block");
            let c = b.chunk().expect("chunk");
            let head = c.head();
            assert_eq!(head.tile, t.tile, "the head names the tile the index found");
            let range = layout.cell_range(0, t.tile.as_slice()[0]).expect("a tile of the axis");
            let per_step = range.len();
            let n = per_step * head.count as usize;
            let col = c.find(ColumnKind::Samples, 0).expect("samples");
            let mut out = vec![0f32; n];
            ww_tape::samples::Samples::of(&col, shape, n).expect("column").decode(0, &mut out).expect("decode");
            for (k, step) in out.chunks(per_step).enumerate() {
                let s = head.first_item.get() + k as u64;
                assert_eq!(head.first_tick, START + head.first_item.get().cast_signed() * PERIOD, "the grid's ticks");
                for (cell, v) in range.clone().zip(step) {
                    assert!(cells.insert((s, cell), *v).is_none(), "step {s} cell {cell} once");
                }
            }
        }
    }
    cells
}

#[test]
fn a_grid_track_reads_back_cell_by_cell_from_its_tiles() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(90), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = grid(1, frequency());
    let mut g = w.add_grid_track::<f32>(&def, Tick(START), None).expect("grid");
    assert_eq!(g.step_len(), CELLS as usize);
    g.push(&steps(0..100)).expect("steps");
    assert!(matches!(g.push(&[1.0; 3]), Err(StoreError::Mux(_))), "a part of a time step is refused");
    // dropped: parked with the run, taken again
    drop(g);
    assert!(w.grid::<i16>(1).is_none(), "another scalar finds no handle");
    let mut g = w.grid::<f32>(1).expect("taken again");
    assert_eq!(g.next_step(), 100);
    g.push(&steps(100..250)).expect("steps");
    g.seal().expect("sealed");
    g.push(&steps(250..300)).expect("steps");
    drop(g);
    w.close(CloseAs::Closed).expect("close");
    let cells = read_cells(&common::project_pieces(root.path()), &def);
    let expected: BTreeMap<(u64, u32), f32> = (0..300).flat_map(|t| (0..CELLS).map(move |c| ((t, c), value(t, c)))).collect();
    assert_eq!(cells, expected);
}

/// The time steps of each chunk of grid `def`'s tiles as written, in the pieces `pieces`.
fn chunk_steps(pieces: &[Vec<u8>], def: &TrackDefOwned) -> Vec<u64> {
    let TrackKindOwned::Series(series) = &def.kind else {
        unreachable!("a grid")
    };
    let bytes = series.to_ww_bytes_owned().expect("encodes");
    let layout = ww_tape::GridDef::from_ww_bytes(&bytes).expect("decodes").tile_layout().expect("a layout");
    let tiles = layout.tile_box(std::slice::from_ref(&(0..CELLS))).expect("the whole grid");
    let id = ww_tape::TrackId::new(eventfull_store::describe::track_def_id(def).0);
    let mut counts = Vec::new();
    let mut buf = Vec::new();
    for bytes in pieces {
        let r = TapeReader::open(&bytes[..]).expect("a piece");
        for t in r.grid_tiles(0, id, i64::MIN..i64::MAX, &tiles).expect("tiles") {
            counts.push(u64::from(r.read_block(0, &t.entry, &mut buf).expect("block").chunk().expect("chunk").head().count));
        }
    }
    counts
}

#[test]
fn the_tiles_of_a_time_step_share_the_runs_chunk_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    // 48 KiB for a time step's three tiles: 16 KiB a tile, a thousand steps of four f32 cells
    let options = RunOptions { chunk_bytes: 48 << 10, ..RunOptions::deterministic() };
    let mut w = common::InProject::create(root.path(), &common::run_record(91), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = grid(1, frequency());
    let mut g = w.add_grid_track::<f32>(&def, Tick(START), None).expect("grid");
    g.push(&steps(0..3000)).expect("steps");
    drop(g);
    w.close(CloseAs::Closed).expect("close");
    let counts = chunk_steps(&common::project_pieces(root.path()), &def);
    assert_eq!(counts.iter().sum::<u64>(), 3 * 3000, "every step of every tile");
    let longest = counts.iter().max().copied().expect("chunks");
    assert!((512..=1024).contains(&longest), "a tile's chunk holds a third of the run's bytes: {longest} steps");
}

#[test]
fn a_grid_is_added_as_a_grid_and_a_series_as_a_series() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(91), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    assert!(matches!(w.add_grid_track::<f32>(&grid(1, Vec::new()), Tick(0), None), Err(StoreError::Codec(_))));
    assert!(matches!(
        w.add_series_track(&grid(2, frequency()), Tick(0), None, SeriesChain::Shared),
        Err(StoreError::Codec(_))
    ));
    assert!(
        matches!(
            w.add_grid_track::<i32>(&grid(3, frequency()), Tick(0), None),
            Err(StoreError::Refused(Refused::BadItem { track: 3, why: ItemRule::WrongSampleType }))
        ),
        "values of another scalar"
    );
    w.add_grid_track::<f32>(&grid(3, frequency()), Tick(0), None).expect("a refused grid is not added");
}

/// A closed run's grid track is in the catalogue as a grid: its fixed axes and channels, no series value type.
#[test]
fn the_catalogue_lists_a_grid_track_as_a_grid() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let mut w = store.begin_run(&common::run_record(92), RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = grid(3, frequency());
    let mut g = w.add_grid_track::<f32>(&def, Tick(START), None).expect("grid");
    g.push(&steps(0..40)).expect("steps");
    drop(g);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    let f = cat.tracks().get(track_def_id(&def)).expect("the grid is listed");
    assert_eq!(f.kind, TrackShape::Grid { axes: 1, channels: 1 });
    assert!(f.values.is_none(), "a grid's levels share no series' value range");
}

/// The cells of overview `level` of the grid `id` a held run's reader finds, by time step and cell; each once.
fn held_cells(held: &eventfull_store::HeldRun, id: eventfull_core::TrackId, level: u8) -> BTreeMap<(u64, u32), Vec<f32>> {
    let chain = held.chain_of(id);
    let index = chain.grid_index(id).expect("a grid");
    let mut cells = BTreeMap::new();
    let whole = std::slice::from_ref(&(0..CELLS));
    let read = chain.grid_cells::<f32>(&index, i64::MIN..i64::MAX, whole, level, |tile| {
        assert_eq!(tile.first_tick, START + tile.first_item.cast_signed() * PERIOD, "the grid's ticks");
        let across = tile.cells.first().expect("one axis").clone();
        let columns: Vec<&[f32]> = match &tile.values {
            GridValues::Cells(cells) => vec![cells],
            GridValues::Overview { min, max, mean } => vec![min, max, mean],
        };
        for step in 0..tile.count {
            for (k, cell) in across.clone().enumerate() {
                let at = step as usize * across.len() + k;
                let values = columns.iter().map(|c| c[at]).collect();
                assert!(cells.insert((tile.first_item + step, cell), values).is_none(), "a cell is read once");
            }
        }
    });
    read.expect("reads");
    cells
}

/// A reader of the store sees a grid's time steps as they are pushed, and the same cells and overviews once they are
/// sealed (CORE-206).
#[test]
fn a_grids_open_time_steps_are_read_before_a_seal() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let mut w = store.begin_run(&common::run_record(93), RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = grid(1, frequency());
    let id = track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, Tick(START), None).expect("grid");
    let mut held = store.read_run(w.id()).expect("read while written");
    assert!(held_cells(&held, id, 0).is_empty(), "no time step yet");
    let expected = |end: u64| -> BTreeMap<(u64, u32), Vec<f32>> {
        (0..end).flat_map(|t| (0..CELLS).map(move |c| ((t, c), vec![value(t, c)]))).collect()
    };
    for (from, to) in [(0, 1), (1, 40)] {
        g.push(&steps(from..to)).expect("steps");
        assert!(store.refresh_held(&mut held).failed.is_none());
        assert_eq!(held_cells(&held, id, 0), expected(to), "every step pushed");
    }
    let open = held_cells(&held, id, 1);
    assert!(!open.is_empty(), "an overview of the open steps");
    g.seal().expect("sealed");
    assert_eq!(held_cells(&held, id, 0), expected(40), "a reader that took the steps open keeps them");
    assert!(store.refresh_held(&mut held).failed.is_none());
    assert_eq!(held_cells(&held, id, 0), expected(40), "sealed, each still once");
    assert_eq!(held_cells(&held, id, 1), open, "the overview the writer made");
    g.push(&steps(40..60)).expect("steps");
    assert!(store.refresh_held(&mut held).failed.is_none());
    assert_eq!(held_cells(&held, id, 0), expected(60), "open steps after sealed ones");
}

/// A rerun whose grid has other axes shares the piece and the track's identity: each run reads its own cells, live and from
/// the file.
#[test]
fn a_rerun_with_other_axes_reads_beside_the_first() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let axes = |cells: u32| {
        let axis = frequency().remove(0);
        vec![FixedAxisOwned {
            extent: shrink_wrap::UNib32(cells),
            tile_extent: shrink_wrap::UNib32(cells),
            ..axis
        }]
    };
    // the cells of the one axis
    let all = |cells: u32| vec![std::ops::Range { start: 0, end: cells }];
    let sizes = [CELLS, 3, 7];
    let id = eventfull_store::describe::track_def_id(&grid(1, axes(3)));
    let open = || Store::open(&path, StoreOptions::deterministic()).expect("open");
    let assert_cells = |store: &Store, runs: &[eventfull_core::RunId], what: &str| {
        for (run, cells) in runs.iter().zip(sizes) {
            let run = store.read_run(*run).expect("the run");
            let chain = run.chain_of(id);
            let index = chain.grid_index(id).expect("the grid");
            assert_eq!(index.items(), 0..1, "{what}: {cells} cells");
            let mut read = Vec::new();
            chain
                .grid_cells::<f32>(&index, i64::MIN..i64::MAX, &all(cells), 0, |c| {
                    let GridValues::Cells(values) = c.values else {
                        panic!("the cells as written")
                    };
                    read.extend_from_slice(values);
                })
                .expect("read");
            assert_eq!(read, (0..cells).map(|c| value(0, c)).collect::<Vec<_>>(), "{what}: {cells} cells");
        }
    };
    let store = open();
    let mut runs = Vec::new();
    for (n, cells) in (90..).zip(sizes) {
        let mut w = store.begin_run(&common::run_record(n), RunOptions::deterministic()).expect("begin");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let mut g = w.add_grid_tiles::<f32>(&grid(1, axes(cells)), Tick(START), None).expect("grid");
        g.write(&all(cells), &(0..cells).map(|c| value(0, c)).collect::<Vec<_>>()).expect("the tile");
        g.finish().expect("whole");
        runs.push(w.id());
        w.close(CloseAs::Closed).expect("close");
        assert_cells(&store, &runs, "live");
    }
    drop(store);
    assert_cells(&open(), &runs, "from the file");
}
