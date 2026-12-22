//! Grid tracks (ww_tape FMT-15): a series with a fixed axis, read by tile. A grid written by ww_tape's mux beside a
//! plain series reads back cell by cell and as each tile's summary nodes, and leaves the series' reads as they were.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_store::{ChainReader, GridBlocks, GridIndex, GridValues, ReadMode, Refused, StoreError};
use shrink_wrap::prelude::*;
use ww_tape::{
    AxisCoords, ChainOptions, ClockNum, ClockOrigin, ClockSpec, CutPolicy, Element, ElementDesc, FixedAxis, GridDef, IndexPolicy, ItemNum,
    Items, Magnitude, MemPieces, OwnerId, PieceTapes, Ratio64, Segment, SeriesGrid, SyncPolicy, TrackKind, TrackRepeat, TrackSpec,
    WriterOptions,
};
use ww_tape_mux::{GridOptions, MuxOptions, TapeMux};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

use crate::common;

const OWNER: OwnerId = OwnerId([0x48; 32]);
/// Ticks of the 1 GHz clock from one time step to the next.
const PERIOD: i64 = 1_000;
/// Cells along the frequency axis, and those a tile holds: tiles of 4, 4 and 2 cells.
const BINS: u32 = 10;
const TILE: u32 = 4;
/// A level-0 summary node holds 2^4 time steps.
const BASE_SHIFT: u8 = 4;
const CHUNK_STEPS: u32 = 64;
/// Time steps written.
pub const STEPS: u64 = 896;

fn clock() -> ClockSpec<'static> {
    ClockSpec {
        key: ww_tape::clock_key(0x48, &[], 1),
        rate: Magnitude::pow10(9).into(),
        resolution: Magnitude::pow10(-9).into(),
        origin: ClockOrigin::Boot,
        label: "host",
    }
}

const AXES: &[FixedAxis<'static>] = &[FixedAxis {
    name: "frequency",
    extent: UNib32(BINS),
    tile_extent: UNib32(TILE),
    unit: None,
    scale: Magnitude::ONE,
    coords: AxisCoords::Regular { origin: 0, step: 100 },
    downsample: true,
}];

fn spec(clock: ClockNum, name: &'static str, axes: &'static [FixedAxis<'static>]) -> TrackSpec<'static> {
    let mut def = GridDef::of::<f32>(1, Ratio64::int(PERIOD as u64).expect("a period"));
    def.axes = RefVec::Slice { slice: axes };
    def.summaries = Some(SeriesSummarySpec {
        base_shift: BASE_SHIFT,
        stats: SeriesStats::all(ElementDesc::of(Element::F32)),
        clip: None,
    });
    TrackSpec {
        key: ww_tape::track_key(0x48, &[Segment::Name(name)]),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::numbers::<f32>(None),
        label: name,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Series(def),
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// The value of bin `f` at time step `t`: a chirp's line, 1 on the bin it crosses and 0.01 beside it.
pub fn value(t: u64, f: u32) -> f32 {
    if u64::from(f) == (t / 16) % u64::from(BINS) { 1.0 } else { 0.01 }
}

/// The grid's tile of cells `cells` at time steps `steps`, row-major.
fn tile_steps(steps: Range<u64>, cells: &Range<u32>) -> Vec<f32> {
    steps.flat_map(|t| cells.clone().map(move |f| value(t, f))).collect()
}

/// The pieces of a run holding grid track `spectrum` and series track `level` (the sum of each step's bins), and
/// their ids. `cut` chunks make a piece.
pub fn run(cut: u64) -> (Vec<Vec<u8>>, eventfull_core::TrackId, eventfull_core::TrackId) {
    let mem = MemPieces::new();
    let options = ChainOptions {
        cut: CutPolicy { chunks: exact_units::Count::new(cut), ..CutPolicy::default() },
        writer: WriterOptions {
            sync: SyncPolicy::None,
            index: IndexPolicy { interval: None, ..IndexPolicy::default() },
            ..WriterOptions::default()
        },
        tapes: PieceTapes::Each,
    };
    let mux = TapeMux::create(mem.clone(), OWNER, 0, &[], options, MuxOptions::default()).expect("a mux");
    let c = mux.define_clock(clock()).expect("the clock");
    let grid = spec(c, "spectrum", AXES);
    let series = spec(c, "level", &[]);
    let ids = (grid.key.id(), series.key.id());
    let grid = mux.define_track(grid).expect("the grid");
    let series = mux.define_track(series).expect("the series");
    let options = GridOptions {
        chunk_steps: CHUNK_STEPS,
        latency: None,
        summaries: true,
        first_item: ItemNum::new(0),
        first_tick: 0,
        ..GridOptions::default()
    };
    let mut tiles: Vec<_> = (0..BINS.div_ceil(TILE))
        .map(|k| {
            let cells = k * TILE..((k + 1) * TILE).min(BINS);
            let mut h = mux.grid_box::<f32>(grid, std::slice::from_ref(&cells), options).expect("a tile's handle");
            h.regrid(SeriesGrid::start(0, 0, Magnitude::ONE)).expect("the grid");
            (h, cells)
        })
        .collect();
    let mut level = mux.grid::<f32>(series, options).expect("the series' handle");
    level.regrid(SeriesGrid::start(0, 0, Magnitude::ONE)).expect("the grid");
    for b in (0..STEPS).step_by(128) {
        let steps = b..(b + 128).min(STEPS);
        for (h, cells) in &mut tiles {
            h.push(&tile_steps(steps.clone(), cells)).expect("pushed");
        }
        let sums: Vec<f32> = steps.map(|t| (0..BINS).map(|f| value(t, f)).sum()).collect();
        level.push(&sums).expect("pushed");
    }
    for (h, _) in tiles {
        h.finish().expect("finished");
    }
    level.finish().expect("finished");
    mux.close().expect("closed");
    let pieces = (0..)
        .map_while(|seq| mem.get(&seq).expect("a piece"))
        .map(|t| t.to_vec().expect("its bytes"))
        .collect();
    (pieces, eventfull_core::TrackId(ids.0.get()), eventfull_core::TrackId(ids.1.get()))
}

/// Every cell `r` reads of grid `grid` at overview level `level` over `time`, by time step and cell, each once: the
/// value, or at an overview level its (min, max, mean).
fn cells_of<P: eventfull_store::PieceSources>(
    r: &ChainReader<P>,
    grid: eventfull_core::TrackId,
    time: Range<i64>,
    level: u8,
) -> BTreeMap<(u64, u32), (f32, f32, f32)> {
    let index = r.grid_index(grid).expect("a grid");
    let mut cells = BTreeMap::new();
    let visit = r
        .grid_cells::<f32>(&index, time, std::slice::from_ref(&(0..BINS)), level, |c| {
            let range = c.cells[0].clone();
            let per_step = range.len();
            for k in 0..c.count {
                for (j, cell) in range.clone().enumerate() {
                    let at = k as usize * per_step + j;
                    let v = match c.values {
                        GridValues::Cells(v) => (v[at], v[at], v[at]),
                        GridValues::Overview { min, max, mean } => (min[at], max[at], mean[at]),
                    };
                    assert!(cells.insert((c.first_item + k, cell), v).is_none(), "step {} cell {cell} once", c.first_item + k);
                }
            }
        })
        .expect("cells");
    assert_eq!(visit.unread, 0, "every block reads: {:?}", visit.first_unread);
    cells
}

/// The cells as written, by time step and cell.
fn expected(steps: Range<u64>) -> BTreeMap<(u64, u32), (f32, f32, f32)> {
    steps
        .flat_map(|t| (0..BINS).map(move |f| ((t, f), (value(t, f), value(t, f), value(t, f)))))
        .collect()
}

#[test]
fn a_grid_reads_back_cell_by_cell_across_pieces() {
    // 4 chunks a piece: the tiles' chunks of one time stretch fall in several pieces
    let (pieces, grid, _) = run(4);
    assert!(pieces.len() > 4, "several pieces: {}", pieces.len());
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    let index = r.grid_index(grid).expect("a grid");
    assert!(index.unlisted().is_empty(), "every piece lists: {:?}", index.unlisted());
    assert_eq!(index.items(), 0..STEPS);
    assert_eq!(index.ticks(), Some((0, (STEPS.cast_signed() - 1) * PERIOD)));
    assert_eq!(index.tick_of(100), Some(100 * PERIOD));
    assert_eq!(index.item_at(100 * PERIOD + PERIOD / 2), Some(100));
    assert_eq!(index.item_at(-1), None);
    assert_eq!(cells_of(&r, grid, i64::MIN..i64::MAX, 0), expected(0..STEPS));
}

#[test]
fn a_grid_piece_without_its_final_index_takes_its_steps_grid_from_the_heads() {
    let (mut pieces, grid, _) = run(1_000);
    // the last byte is the final index's: the piece is read by a scan, which states no stretch rows
    let last = pieces.last_mut().expect("a piece");
    last.pop();
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    let index = r.grid_index(grid).expect("a grid");
    assert!(index.unlisted().is_empty(), "every piece lists: {:?}", index.unlisted());
    assert_eq!(index.items(), 0..STEPS);
    assert_eq!(index.tick_of(STEPS - 1), Some((STEPS.cast_signed() - 1) * PERIOD));
    assert_eq!(cells_of(&r, grid, i64::MIN..i64::MAX, 0), expected(0..STEPS));
}

#[test]
fn a_grid_read_over_a_time_range_gives_the_chunks_meeting_it() {
    let (pieces, grid, _) = run(1_000);
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    // steps 100 to 199 lie in the chunks of steps 64 to 255
    let got = cells_of(&r, grid, 100 * PERIOD..200 * PERIOD, 0);
    assert_eq!(got, expected(64..256));
}

#[test]
fn a_grid_overview_halves_the_frequency_axis() {
    let (pieces, grid, _) = run(1_000);
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    let index = r.grid_index(grid).expect("a grid");
    assert_eq!(index.levels().collect::<Vec<_>>(), vec![0, 1, 2], "tiles of 4 halve twice");
    let got = cells_of(&r, grid, i64::MIN..i64::MAX, 1);
    let want: BTreeMap<(u64, u32), (f32, f32, f32)> = (0..STEPS)
        .flat_map(|t| {
            (0..BINS / 2).map(move |c| {
                let (a, b) = (value(t, 2 * c), value(t, 2 * c + 1));
                ((t, c), (a.min(b), a.max(b), f32::midpoint(a, b)))
            })
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn a_grid_tiles_summary_nodes_cover_each_tile() {
    let (pieces, grid, _) = run(1_000);
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    let index = r.grid_index(grid).expect("a grid");
    let levels: Vec<(u8, u8)> = index.summary_levels().collect();
    assert_eq!(levels.first(), Some(&(0, BASE_SHIFT)), "level 0 nodes of 16 steps");
    let mut covered: BTreeMap<u32, u64> = BTreeMap::new();
    let visit = r
        .grid_nodes(&index, i64::MIN..i64::MAX, std::slice::from_ref(&(0..BINS)), 0, |n| {
            let cells = n.cells[0].clone();
            let want = (n.first_item..n.first_item + n.items)
                .flat_map(|t| cells.clone().map(move |f| value(t, f)))
                .fold(f32::MIN, f32::max);
            let ww_tape_summary::Value::F64(max) = n.stats.channels[0].max[0] else {
                panic!("a float maximum")
            };
            assert_eq!(max as f32, want, "tile {:?} steps {}+{}", n.tile, n.first_item, n.items);
            *covered.entry(n.tile.as_slice()[0]).or_default() += n.items;
        })
        .expect("nodes");
    assert_eq!(visit.unread, 0, "{:?}", visit.first_unread);
    assert_eq!(covered, (0..BINS.div_ceil(TILE)).map(|k| (k, STEPS)).collect(), "every step of every tile once");
}

#[test]
fn a_grid_leaves_the_series_beside_it_whole() {
    let (pieces, grid, series) = run(1_000);
    let r = common::from_bytes(pieces, ReadMode::Prefix).expect("open");
    assert!(r.damage().is_empty(), "no damage: {:?}", r.damage());
    let samples = r.samples::<f32>(series, None).expect("the series' samples");
    let got: Vec<f32> = samples.runs.iter().flat_map(|run| run.values.iter().copied()).collect();
    let want: Vec<f32> = (0..STEPS).map(|t| (0..BINS).map(|f| value(t, f)).sum()).collect();
    assert_eq!(got, want, "every step of the series");
    assert!(
        matches!(r.samples::<f32>(grid, None), Err(StoreError::Refused(Refused::WrongKind { .. }))),
        "a grid is no series of samples"
    );
    assert!(
        matches!(r.grid_index(series), Err(StoreError::Refused(Refused::WrongKind { .. }))),
        "a series is no grid"
    );
}

#[test]
fn a_grid_written_to_a_project_reads_through_its_run() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w =
        common::InProject::create(root.path(), &common::run_record(92), eventfull_store::RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = owned_def(1);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, eventfull_time::Tick(0), None).expect("grid");
    g.push(&tile_steps(0..STEPS, &(0..BINS))).expect("steps");
    drop(g);
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    let runs = common::project(root.path()).state().runs.keys().copied().collect::<Vec<_>>();
    let r = common::run_reader(root.path(), runs[0]);
    let chain = r.chain_of(id);
    assert_eq!(cells_of(chain, id, i64::MIN..i64::MAX, 0), expected(0..STEPS));
}

/// Track `number` in a project: the grid of [AXES] as the store's writer takes it.
fn owned_def(number: u32) -> ww_tape::TrackDefOwned {
    let axes = vec![ww_tape::FixedAxisOwned {
        name: "frequency".to_owned(),
        extent: UNib32(BINS),
        tile_extent: UNib32(TILE),
        unit: None,
        scale: Magnitude::ONE,
        coords: ww_tape::AxisCoordsOwned::Regular { origin: 0, step: 100 },
        downsample: true,
    }];
    ww_tape::TrackDefOwned {
        repeat: TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::int(PERIOD as u64).expect("a period"),
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: BASE_SHIFT,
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

/// A rerun of a grid in the same project: its index holds its own chunks alone, not those of the earlier run's grid
/// of the same identity, though their pieces interleave and its chunks end at other steps.
#[test]
fn a_rerun_grid_reads_its_own_chunks_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project(root.path());
    let options = eventfull_store::RunOptions::deterministic;
    let mut first = common::W::begin_in(&project, &common::run_record(93), options()).expect("first run");
    let mut rerun = common::W::begin_in(&project, &common::run_record(94), options()).expect("rerun");
    let def = owned_def(1);
    let id = eventfull_store::describe::track_def_id(&def);
    let half = STEPS / 2;
    for w in [&mut first, &mut rerun] {
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    }
    let mut a = first.add_grid_track::<f32>(&def, eventfull_time::Tick(0), None).expect("grid");
    let mut b = rerun.add_grid_track::<f32>(&def, eventfull_time::Tick(0), None).expect("grid");
    // the rerun seals at other steps than the first run, both writing at once: their chunks share pieces
    for (from, to) in [(0, 100), (100, 300), (300, STEPS)] {
        a.push(&tile_steps(from..to, &(0..BINS))).expect("steps");
        a.seal().expect("seal");
    }
    for (from, to) in [(0, 37), (37, 250), (250, half)] {
        b.push(&tile_steps(from..to, &(0..BINS))).expect("steps");
        b.seal().expect("seal");
    }
    drop((a, b));
    let ids = (first.id(), rerun.id());
    first.close(eventfull_store::CloseAs::Closed).expect("close");
    rerun.close(eventfull_store::CloseAs::Closed).expect("close");
    let reader = common::run_reader(root.path(), ids.1);
    let chain = reader.chain_of(id);
    let index = chain.grid_index(id).expect("a grid");
    assert_eq!(index.items(), 0..half, "the rerun's steps alone");
    assert!(
        index
            .stretches()
            .collect::<Vec<_>>()
            .windows(2)
            .all(|w| w[0].first_item + w[0].count <= w[1].first_item),
        "stretches one after another"
    );
    assert_eq!(cells_of(chain, id, i64::MIN..i64::MAX, 0), expected(0..half));
    let reader = common::run_reader(root.path(), ids.0);
    assert_eq!(cells_of(reader.chain_of(id), id, i64::MIN..i64::MAX, 0), expected(0..STEPS));
}

common::on_both! {
/// A reader in the writer's process sees time steps as soon as they are pushed, before any chunk holds them: every
/// cell once and at every overview level, held or fresh, across chunks cut when full, a seal and a gap.
fn a_grids_open_time_steps_read_before_a_seal(b) {
    let root = common::At::new(b);
    let store = root.store(eventfull_store::StoreOptions::deterministic());
    // small chunks: several are cut on the way
    let options = eventfull_store::RunOptions { chunk_bytes: 12 << 10, ..eventfull_store::RunOptions::deterministic() };
    let mut w = store.begin_run(&common::run_record(95), options).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = owned_def(1);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, eventfull_time::Tick(0), None).expect("grid");
    let mut held = store.read_run(w.id()).expect("held");
    let all = i64::MIN..i64::MAX;
    let mut written = 0;
    let mut placed = Vec::new();
    // the gap's first step lies 10 periods later than it would
    let gap_at = 700;
    let tick = |step: u64| (step.cast_signed() + if step >= gap_at { 10 } else { 0 }) * PERIOD;
    for (n, steps) in [1u64, 2, 37, 200, 5, 455, 90, 3].into_iter().enumerate() {
        if written == gap_at {
            g.gap(eventfull_time::Tick(tick(gap_at))).expect("a gap");
        }
        g.push(&tile_steps(written..written + steps, &(0..BINS))).expect("steps");
        written += steps;
        if n == 4 {
            g.seal().expect("sealed");
        }
        assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
        let fresh = store.read_run(w.id()).expect("a fresh reader");
        for r in [&held, &fresh] {
            let chain = r.chain_of(id);
            let index = chain.grid_index(id).expect("a grid");
            assert_eq!(index.items(), 0..written, "{b:?} push {n}: every step pushed");
            assert_eq!(index.ticks(), Some((0, tick(written - 1))), "{b:?} push {n}");
            for step in [0, written / 2, written - 1] {
                assert_eq!(index.tick_of(step), Some(tick(step)), "{b:?} push {n}: step {step}");
                assert_eq!(index.item_at(tick(step)), Some(step), "{b:?} push {n}: step {step}");
            }
            let stretches: Vec<_> = index.stretches().collect();
            assert!(stretches.windows(2).all(|w| w[0].first_item + w[0].count == w[1].first_item), "{b:?} push {n}: {stretches:?}");
            for level in 0..3 {
                assert_eq!(index.whole_end(GridBlocks::Cells(level)), written, "{b:?} push {n}: level {level}");
            }
            assert_eq!(cells_of(chain, id, all.clone(), 0), expected(0..written), "{b:?} push {n}");
            let last = cells_of(chain, id, tick(written - 1)..tick(written), 0);
            assert!((0..BINS).all(|f| last.contains_key(&(written - 1, f))), "{b:?} push {n}: the last step alone");
        }
        placed.push(held.chain_of(id).grid_index(id).expect("a grid").stretches().count());
    }
    assert!(placed.last() > placed.first(), "chunks were cut on the way: {placed:?}");
    // an overview of open steps is the one their chunks hold
    let open: Vec<_> = (1..3).map(|l| cells_of(held.chain_of(id), id, all.clone(), l)).collect();
    g.seal().expect("sealed");
    assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
    let sealed: Vec<_> = (1..3).map(|l| cells_of(held.chain_of(id), id, all.clone(), l)).collect();
    assert_eq!(open, sealed, "{b:?}: the overviews");
    drop(g);
    drop(held);
    w.close(eventfull_store::CloseAs::Closed).expect("close");
}

}

common::on_both! {
/// A reader held beside a grid being written lists each refresh's blocks into its kept index, past those it holds:
/// its index reads as a fresh open's, and a refresh costs the blocks it added, whatever the grid holds before them.
fn a_held_grid_index_lists_only_the_blocks_a_refresh_added(b) {
    let root = common::At::new(b);
    let store = root.store(eventfull_store::StoreOptions::deterministic());
    let mut w = store.begin_run(&common::run_record(93), eventfull_store::RunOptions::deterministic()).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = owned_def(1);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, eventfull_time::Tick(0), None).expect("grid");
    let mut held = store.read_run(w.id()).expect("held");
    let mut written = 0;
    for batch in 0..24 {
        g.push(&tile_steps(written..written + 64, &(0..BINS))).expect("steps");
        g.seal().expect("sealed");
        written += 64;
        let before = held.chain_of(id).work();
        assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
        let kept = held.chain_of(id).grid_index(id).expect("a grid");
        let listed = held.chain_of(id).work().since(&before).grid_listed;
        let fresh = store.read_run(w.id()).expect("a fresh reader");
        let made = fresh.chain_of(id).grid_index(id).expect("a grid");
        assert_eq!(kept.items(), made.items(), "{b:?} batch {batch}: the steps");
        assert_eq!(kept.stretches().collect::<Vec<_>>(), made.stretches().collect::<Vec<_>>(), "{b:?} batch {batch}");
        let kinds = (kept.levels().map(GridBlocks::Cells)).chain(kept.summary_levels().map(|(l, _)| GridBlocks::Nodes(l)));
        for of in kinds {
            let meeting = |i: &GridIndex| i.blocks_meeting(of, i64::MIN..i64::MAX, std::slice::from_ref(&(0..BINS)));
            assert_eq!(meeting(&kept), meeting(&made), "{b:?} batch {batch}: blocks of {of:?}");
            assert_eq!(kept.whole_end(of), made.whole_end(of), "{b:?} batch {batch}: {of:?} whole");
        }
        assert_eq!(cells_of(held.chain_of(id), id, i64::MIN..i64::MAX, 0), expected(kept.items()), "{b:?} batch {batch}");
        if batch > 0 {
            assert!(listed <= 24, "{b:?} batch {batch}: {listed} blocks listed, at most those one batch added");
        }
    }
    drop(g);
    drop(held);
    w.close(eventfull_store::CloseAs::Closed).expect("close");
}
}
