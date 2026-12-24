//! What a track and a run take in memory and on disk (TL-169): counters, kept as chunks are sealed, kept and let go.

use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_store::{ChunkCache, CloseAs, OpenFiles, Rung, SeriesChain, StoreOptions, StoreWriter, StretchKind, TrackBytes};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{Element, ElementDesc, SampleShape};

use crate::common::{self, Backing, HOST, on_both};
use crate::live::{options, track_id};

/// Items of 32 payload bytes, a chunk each 50 of them.
const CHUNK_ITEMS: u32 = 50;

/// A run of the store with the events track `rx` and the series track `adc.v`, its own chain, summary blocks of 512
/// bytes; the series' id.
fn begin(store: &eventfull_store::Store) -> (common::W<StoreWriter>, TrackId) {
    let mut o = options(CHUNK_ITEMS, 0);
    // summary blocks of a few nodes: a series of thousands of samples writes several
    o.summary_block_bytes = 512;
    // pieces cut every few chunks: a piece ends its summaries, so a run being written has them too
    o.cut.chunks = exact_units::Count::new(4);
    let mut w = common::W::new(store.begin_run(&common::run_record(7), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("events");
    w.chain = SeriesChain::Own;
    let def = crate::series::series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ElementDesc::of(Element::I32)),
        exact_units::Ratio64::new(1000, 1).expect("positive"),
        exact_units::Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    (w, eventfull_store::describe::track_def_id(&def))
}

/// Pushes items `from..to` to `rx`.
fn push(w: &mut common::W<StoreWriter>, items: std::ops::Range<i64>) {
    for i in items {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
    }
}

/// The block bytes of the chunks of `rx` `reads` stand on, as their explain counts them.
fn blocks(reads: &eventfull_store::EventReads<'_>) -> u64 {
    let span = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    reads.explain(span, 1).bytes
}

on_both! {
/// A closed run: a file run's chunk blocks are on disk, a memory run's in memory, with no file; the run's total is its
/// files whole, and a chunk read and kept by the cache counts in memory for its track.
fn a_closed_run_counts_its_tracks_in_memory_and_on_disk(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let (mut w, series) = begin(&store);
    push(&mut w, 0..400);
    w.push_samples(10, &(0..5000).collect::<Vec<i32>>()).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");

    let r = store.read_run(run).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let rx = reads.bytes();
    let on_disk = blocks(&reads);
    assert!(on_disk > 400 * 32 / 4, "the chunks hold the items: {on_disk}");
    let memory = b == Backing::Memory;
    assert_eq!(rx.disk, (!memory).then_some(on_disk), "{rx:?}");
    assert_eq!(rx.data_ram >= on_disk, memory, "a memory run's chunks are in memory, a file run's not read yet: {rx:?}");
    assert_eq!(r.chain_of(track_id()).track_bytes(track_id()).expect("the chain reads").disk, rx.disk, "the chain counts the same blocks");

    let adc = r.chain_of(series).track_bytes(series).expect("the chain reads");
    assert!(adc.disk.is_none_or(|d| d > 0), "{adc:?}");
    assert_eq!(adc.disk.is_none(), memory, "{adc:?}");

    // the run's reader counts every block a track owns: its summary blocks too; a stream file of its own whole
    let summaries = r.chain_of(track_id()).summary_block_bytes(track_id()).expect("the chain reads");
    let rx_all = r.track_bytes(track_id()).expect("the chain reads");
    assert_eq!(rx_all.disk, (!memory).then_some(on_disk + summaries), "{rx_all:?}");
    let adc_summaries = r.chain_of(series).summary_block_bytes(series).expect("the chain reads");
    assert!(adc_summaries > 512, "the series' summary blocks: {adc_summaries}");
    assert_eq!(adc.disk.map(|d| d >= adc_summaries), (!memory).then_some(true), "its chain counts them: {adc:?}");
    let adc_all = r.track_bytes(series).expect("the chain reads");
    assert!(adc_all.disk >= adc.disk && adc_all.ram() >= adc.ram(), "the file's index and definitions: {adc_all:?}");
    if !memory {
        let file = eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&common::project_path(root.path())), run, series);
        let len = std::fs::metadata(&file).expect("the stream file").len();
        assert_eq!(adc_all.disk, Some(len), "the stream file, whole");
    }

    let total = r.bytes().expect("the chain reads");
    assert_eq!(total.disk.is_none(), memory, "{total:?}");
    let tracks = rx_all.plus(adc_all);
    assert!(total.ram() > tracks.ram() || !memory, "a run in memory holds its index and definitions: {total:?}");
    assert!(total.disk > tracks.disk || memory, "its files whole: {total:?}");
    if !memory {
        let project = std::fs::metadata(common::project_path(root.path())).expect("the project file").len();
        assert_eq!(total.disk, adc_all.disk.map(|stream| stream + project), "the project file and the stream file");
    }

    let before = reads.bytes().data_ram;
    reads.get(5).expect("an item");
    let after = reads.bytes();
    assert!(after.data_ram > before, "the chunk read is kept: {before} then {after:?}");
    assert_eq!(after.disk, rx.disk, "a read writes nothing");
}
}

/// A run being written: its chunk blocks on disk grow at each seal, its open items count in memory until sealed, and
/// a run in memory never has a file.
#[test]
fn a_live_run_s_bytes_grow_as_it_is_written() {
    for b in [Backing::File, Backing::Memory] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let (mut w, adc) = begin(&store);
        let cache = Arc::new(ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX)));
        let bytes = |w: &common::W<StoreWriter>| -> TrackBytes {
            let snap = w.live().snapshot();
            snap.tracks[&track_id()].reads(Arc::clone(&cache)).expect("reads").bytes()
        };
        let disk = |t: TrackBytes| match b {
            Backing::File => t.disk.expect("a file run's chunks are on disk"),
            Backing::Memory => {
                assert_eq!(t.disk, None, "a run in memory has no file: {t:?}");
                t.data_ram
            }
        };
        push(&mut w, 0..100);
        let first = bytes(&w);
        assert!(disk(first) > 0, "two chunks sealed: {first:?}");
        push(&mut w, 100..110);
        let open = bytes(&w);
        assert!(open.data_ram >= first.data_ram + 10 * 32, "ten open items: {first:?} then {open:?}");
        push(&mut w, 110..300);
        let more = bytes(&w);
        assert!(disk(more) > disk(open), "more chunks sealed: {open:?} then {more:?}");
        let snap = w.live().snapshot();
        let reads = snap.tracks[&track_id()].reads(Arc::clone(&cache)).expect("reads");
        if b == Backing::File {
            assert_eq!(more.disk, Some(blocks(&reads)), "the chunks sealed");
        }

        // a reader following the run counts what each refresh finds
        let mut run = store.read_run(w.id()).expect("follow");
        let held = |r: &eventfull_store::RunReader| disk(r.track_bytes(track_id()).unwrap());
        let (before, run_before) = (held(&run), disk(run.bytes().unwrap()));
        let summaries = |r: &eventfull_store::RunReader| r.chain_of(adc).summary_block_bytes(adc).unwrap();
        let summaries_before = summaries(&run);
        push(&mut w, 300..600);
        // a chunk each seal: past a cut, the old piece holds the series' summaries
        for _ in 0..6 {
            w.push_samples(10, &(0..1000).collect::<Vec<i32>>()).expect("samples");
            w.seal_all().expect("seal");
        }
        run.events.refresh().expect("refresh");
        for chain in run.streams.values_mut() {
            chain.refresh().expect("refresh its stream");
        }
        let again = store.read_run(w.id()).expect("again");
        assert!(summaries(&run) > summaries_before, "summed again after a refresh: {summaries_before}");
        assert_eq!(summaries(&run), summaries(&again), "followed or opened again, the same summary blocks");
        assert!(held(&run) > before, "the chunks sealed since: {before} then {}", held(&run));
        assert!(disk(run.bytes().unwrap()) > run_before, "the run grew");
        let fresh = store.read_run(w.id()).expect("open again");
        assert_eq!(held(&run), held(&fresh), "followed or opened again, the same blocks");
        w.close(CloseAs::Closed).expect("close");
    }
}

/// A grid of f32 over time, a `frequency` axis and an `antenna` axis of three cells.
fn grid_of_two_axes() -> ww_tape::TrackDefOwned {
    let mut axes = crate::grid_tracks::frequency();
    axes.push(ww_tape::FixedAxisOwned {
        name: "antenna".to_owned(),
        extent: shrink_wrap::UNib32(3),
        tile_extent: shrink_wrap::UNib32(2),
        unit: None,
        scale: exact_units::Magnitude::ONE,
        coords: ww_tape::AxisCoordsOwned::Regular { origin: 0, step: 1 },
        downsample: false,
    });
    crate::grid_tracks::grid(1, axes)
}

/// Pushes `steps` time steps to grid track 1 of `w`, sealed after each 64, and returns the bytes of a step's cells.
fn push_steps(w: &mut common::W<StoreWriter>, steps: usize) -> u64 {
    let mut g = w.grid::<f32>(1).expect("the grid's handle");
    let len = g.step_len();
    for from in (0..steps).step_by(64) {
        let cells: Vec<f32> = (from * len..steps.min(from + 64) * len).map(|i| i as f32).collect();
        g.push(&cells).expect("steps");
        g.seal().expect("sealed");
    }
    (len * size_of::<f32>()) as u64
}

/// The lengths of the blocks of track `id` the project file under `root` lists: its cells' chunks, and its summary
/// levels, the space overviews and the tiles' nodes over time.
fn listed_blocks(root: &std::path::Path, id: TrackId) -> (Vec<u64>, Vec<u64>) {
    let (mut cells, mut summaries) = (Vec::new(), Vec::new());
    for piece in common::project_pieces(root) {
        let t = ww_tape::TapeReader::open(&piece[..]).expect("a piece");
        for e in t.track_entries(0, ww_tape::TrackId::new(id.0)).expect("its index") {
            match (e.kind, e.level) {
                (ww_tape::BlockKind::Series, 0) => cells.push(u64::from(e.len)),
                (ww_tape::BlockKind::Series | ww_tape::BlockKind::TileSummary, _) => summaries.push(u64::from(e.len)),
                _ => {}
            }
        }
    }
    (cells, summaries)
}

/// A closed grid counts its blocks' lengths, its cells apart from its summary levels, whatever its axes: on disk in a
/// file, in memory in a store kept there; the run's total holds them once (CORE-214).
#[test]
fn a_grids_bytes_are_its_blocks_lengths() {
    let one = crate::grid_tracks::grid(1, crate::grid_tracks::frequency());
    for def in [one, grid_of_two_axes()] {
        let id = eventfull_store::describe::track_def_id(&def);
        let mut stored = (0, 0);
        // the file first: its index gives the lengths both hold
        for b in [Backing::File, Backing::Memory] {
            let root = common::At::new(b);
            let store = root.store(StoreOptions::deterministic());
            let mut o = eventfull_store::RunOptions::deterministic();
            // several pieces: a piece ends its summaries
            o.cut.chunks = exact_units::Count::new(40);
            let mut w = common::W::new(store.begin_run(&common::run_record(94), o).expect("begin"));
            w.add_clock(&common::clock(HOST, "host")).expect("clock");
            drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
            push_steps(&mut w, 900);
            let run = w.id();
            w.close(CloseAs::Closed).expect("close");
            if b == Backing::File {
                let (cells, summaries) = listed_blocks(root.path(), id);
                assert!(cells.len() > 3 && summaries.len() > 3, "chunks and summary levels: {cells:?} {summaries:?}");
                stored = (cells.iter().sum::<u64>(), summaries.iter().sum::<u64>());
            }

            let r = store.read_run(run).expect("open");
            let bytes = r.track_bytes(id).expect("the grid's bytes");
            let expected = match b {
                Backing::File => TrackBytes { data_ram: 0, summaries_ram: 0, disk: Some(stored.0 + stored.1) },
                Backing::Memory => TrackBytes { data_ram: stored.0, summaries_ram: stored.1, disk: None },
            };
            assert_eq!(bytes, expected, "{b:?}: the blocks' lengths");
            assert_eq!(
                r.chain_of(id).summary_block_bytes(id).expect("its levels"),
                stored.1,
                "{b:?}: the summary levels alone"
            );
            let total = r.bytes().expect("the run's bytes");
            assert_eq!(total.summaries_ram, bytes.summaries_ram, "{b:?}: the run's only summaries");
            assert_eq!(total.ram() + total.disk.unwrap_or(0), r.events.file_bytes(), "{b:?}: every block of the run once");
        }
    }
}

/// Two runs of one grid track in one project file count their own blocks alone.
#[test]
fn a_rerun_grid_counts_its_own_blocks() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let def = crate::grid_tracks::grid(1, crate::grid_tracks::frequency());
    let id = eventfull_store::describe::track_def_id(&def);
    let mut runs = Vec::new();
    for (nonce, steps) in [(0, 300), (1, 900)] {
        let o = eventfull_store::RunOptions { nonce, ..eventfull_store::RunOptions::deterministic() };
        let mut w = common::W::new(store.begin_run(&common::run_record(95), o).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
        push_steps(&mut w, steps);
        runs.push(w.id());
        w.close(CloseAs::Closed).expect("close");
    }
    let disk: Vec<u64> = runs
        .iter()
        .map(|run| store.read_run(*run).expect("open").track_bytes(id).expect("bytes").disk.expect("a file"))
        .collect();
    let (cells, summaries) = listed_blocks(root.path(), id);
    assert!(disk[0] > 0 && disk[1] > disk[0], "the longer run holds more: {disk:?}");
    assert_eq!(disk.iter().sum::<u64>(), cells.iter().chain(&summaries).sum::<u64>(), "each block in one run");
}

/// A grid being written: a reader following it counts what each refresh finds as a fresh one does, and its open time
/// steps in memory until they are sealed.
#[test]
fn a_live_grids_bytes_grow_as_it_is_written() {
    for b in [Backing::File, Backing::Memory] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let def = crate::grid_tracks::grid(1, crate::grid_tracks::frequency());
        let id = eventfull_store::describe::track_def_id(&def);
        let mut o = eventfull_store::RunOptions::deterministic();
        o.cut.chunks = exact_units::Count::new(40);
        let mut w = common::W::new(store.begin_run(&common::run_record(96), o).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
        let mut held = store.read_run(w.id()).expect("follow");
        let blocks = |t: TrackBytes| t.disk.unwrap_or_else(|| t.ram());
        let mut before = 0;
        for batch in 0..12 {
            let step = push_steps(&mut w, 64);
            assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
            let sealed = held.track_bytes(id).expect("bytes");
            let fresh = store.read_run(w.id()).expect("a fresh reader").track_bytes(id).expect("bytes");
            assert_eq!(sealed, fresh, "{b:?} batch {batch}: followed or opened again, the same blocks");
            assert!(blocks(sealed) > before, "{b:?} batch {batch}: {before} then {sealed:?}");
            before = blocks(sealed);

            let mut g = w.grid::<f32>(1).expect("the grid's handle");
            let cells = vec![1.0; 5 * g.step_len()];
            g.push(&cells).expect("steps");
            drop(g);
            assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
            let open = held.track_bytes(id).expect("bytes");
            assert_eq!(open.data_ram, sealed.data_ram + 5 * step, "{b:?} batch {batch}: five open steps in memory");
            assert_eq!(open.disk, sealed.disk, "{b:?} batch {batch}: open steps are in no file");
            assert_eq!(open.summaries_ram, sealed.summaries_ram, "{b:?} batch {batch}: nor in a summary");
            let e = held.chain_of(id).explain_grid(id, 0..u64::MAX, 8).expect("an explain");
            assert_eq!(e.open.map(|o| o.0), Some(5), "{b:?} batch {batch}: the open steps apart from the chunks'");
        }
        w.close(CloseAs::Closed).expect("close");
    }
}

/// Asserts that `e`, over every step of a grid of `steps` steps, counts the blocks `stored`, the cells' and the summary
/// levels' lengths, each once.
fn adds_up(e: &eventfull_store::ChunksExplain, steps: u64, stored: &(Vec<u64>, Vec<u64>), case: &str) {
    let (cells, summaries) = stored;
    assert_eq!((e.total, e.items), (cells.len(), steps), "{case}: every chunk, each step once");
    assert_eq!(e.bytes, cells.iter().sum::<u64>(), "{case}: the cells' bytes");
    assert_eq!(e.largest, *cells.iter().max().expect("chunks"), "{case}: the largest chunk");
    assert!(e.groups.len() <= e.columns, "{case}: a group a column at most");
    assert_eq!(e.groups.iter().map(|g| g.items).sum::<u64>(), steps, "{case}: the groups add up");
    assert_eq!(e.levels.iter().map(|l| l.total).sum::<usize>(), summaries.len(), "{case}: every summary block");
    assert_eq!(e.levels[0].rung, Rung::Overview(1), "{case}: the space overview first");
    assert!(e.levels.iter().any(|l| l.rung == Rung::Series(0)), "{case}: the tiles' summary levels");
    assert_eq!((e.lost, e.lost_stretches, e.dropped, e.open), (0, 0, 0, None), "{case}: nothing missing");
    let stretches: Vec<_> = e.stretches.iter().map(|s| (s.kind, s.ordinals.clone())).collect();
    assert_eq!(stretches, [(StretchKind::Unread, 0..steps)], "{case}: one stretch, no block checked");
}

/// The explain of a grid tells the chunks, bytes and summary levels the piece's index lists, whatever the columns, and
/// adds up to its track's bytes; it reads no block (CORE-214).
#[test]
fn a_grids_explain_adds_up_to_its_blocks() {
    let steps = 900;
    let mut stored = (Vec::new(), Vec::new());
    for b in [Backing::File, Backing::Memory] {
        let root = common::At::new(b);
        let store = root.store(StoreOptions::deterministic());
        let def = grid_of_two_axes();
        let id = eventfull_store::describe::track_def_id(&def);
        let mut o = eventfull_store::RunOptions::deterministic();
        o.cut.chunks = exact_units::Count::new(40);
        let mut w = common::W::new(store.begin_run(&common::run_record(97), o).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
        push_steps(&mut w, steps);
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        if b == Backing::File {
            stored = listed_blocks(root.path(), id);
        }
        let r = store.read_run(run).expect("open");
        let chain = r.chain_of(id);
        for columns in [1, 7, 4096] {
            let e = chain.explain_grid(id, 0..steps as u64, columns).expect("an explain");
            adds_up(&e, steps as u64, &stored, &format!("{b:?} {columns}"));
            let held = r.track_bytes(id).expect("bytes").ram();
            assert_eq!((e.held_bytes, e.track_held_bytes), (held, held), "{b:?} {columns}: what the track holds in memory");
            let states = (e.states.ram as usize, e.states.unread as usize);
            let expected = if b == Backing::File { (0, e.total) } else { (e.total, 0) };
            assert_eq!(states, expected, "{b:?} {columns}: the chunks' states");
        }
        let all = chain.explain_grid(id, 0..steps as u64, 4096).expect("an explain");
        let stored_levels: u64 = stored.1.iter().sum();
        let listed: u64 = all.levels.iter().flat_map(|l| &l.blocks).filter_map(|x| x.stored).sum();
        assert_eq!(listed, stored_levels, "{b:?}: the summary blocks' lengths");
        // the steps are sealed 64 at a time: one stretch of chunks meets 70..80
        let part = chain.explain_grid(id, 70..80, 1).expect("an explain");
        assert_eq!((part.items, part.total), (64, 6), "{b:?}: a chunk a tile");
        assert_eq!(part.groups[0].ordinals, (64, 128), "{b:?}: the chunks reaching in, whole");
    }
}

/// What reads found of a grid's blocks is in the explain of any reader of its run: read ones are on disk, and a block of
/// the cells, of an overview or of a summary that does not read has a stretch naming its place. Its file made good again, the
/// block still answers damage, as a chunk's does (CORE-214).
#[test]
fn a_grids_explain_names_the_blocks_reads_found_damaged() {
    use std::os::unix::fs::FileExt;
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let def = grid_of_two_axes();
    let id = eventfull_store::describe::track_def_id(&def);
    let mut w = common::W::new(
        store
            .begin_run(&common::run_record(98), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
    push_steps(&mut w, 256);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");

    // another reader, its index made before the damage: the piece has none stored yet, so one made later ends there
    let other = store.read_run(run).expect("open");
    let explained = || other.chain_of(id).explain_grid(id, 0..256, 1).expect("an explain");
    let before = explained();
    assert_eq!((before.unread, before.damaged), (before.total, 0), "nothing read them yet");
    let r = store.read_run(run).expect("open");
    let chain = r.chain_of(id);
    let index = chain.grid_index(id).expect("its index");
    let bad = *index
        .cell_chunks()
        .map(|(_, c)| c)
        .find(|c| c.first_item == 64)
        .expect("a chunk of the second steps");
    let boxed: Vec<_> = index.shape().axes.iter().map(|a| 0..a.extent.0).collect();
    let read = |level| {
        let all = i64::MIN..i64::MAX;
        chain.grid_cells::<f32>(&index, all, &boxed, level, |_| ()).expect("cells").unread
    };
    let source = chain.pieces().get(bad.piece).expect("its piece").source;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&chain.sources().paths()[source])
        .expect("its file");
    let at = bad.offset + u64::from(bad.len) / 2;
    let mut byte = [0];
    file.read_exact_at(&mut byte, at).expect("a byte");
    file.write_all_at(&[byte[0] ^ 0x20], at).expect("damaged");

    assert_eq!(read(0), 1, "read around it");
    for case in ["found", "made good again"] {
        let e = explained();
        assert_eq!((e.unread, e.damaged, e.states.damaged), (0, 1, 1), "{case}");
        assert_eq!(e.states.disk as usize, e.total - 1, "{case}: the others read well");
        let [s] = e.stretches.as_slice() else {
            panic!("{case}: one stretch: {:?}", e.stretches)
        };
        assert_eq!((s.kind, s.ordinals.clone()), (StretchKind::Damaged, 64..128), "{case}");
        assert_eq!(
            s.place.map(|d| (d.offset, d.len)),
            Some((bad.offset, u64::from(bad.len))),
            "{case}: the chunk itself"
        );
        file.write_all_at(&byte, at).expect("made good");
        assert_eq!(read(0), 1, "{case}: every read answers the same");
    }
    assert_eq!(read(1), 0, "the overview's chunks are judged apart");
}
