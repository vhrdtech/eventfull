//! A series track's stretches in pieces of a project whose runs share the track's id (CORE-251): a piece states them by
//! id alone, so a run's timeline takes them where every chunk of the id in the piece is its own, which the rows of the
//! piece's pages say, and builds from its entries and heads where two runs' chunks share the piece. The runs here state
//! no end of their track, as the runs of an older build: a stated end is taken before any of this.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{CloseAs, Damage, Follow, ProjectFile, RunOptions, SeriesChain, Store, StoreOptions, default_codec};
use eventfull_time::Tick;
use ww_tape::{Element, ElementDesc, ItemNum, SeriesGrid};

use crate::common::{self, W};
use crate::gather::{long_run_unstated as long_run, never};
use crate::series::{id, voltage};

/// Samples of each run: several chunks.
const VALUES: i32 = 300_000;

/// What a reader of `run` in the project at `path` builds its series' timeline from.
pub(crate) struct Built {
    pub stretches: Vec<(ItemNum, ItemNum, SeriesGrid)>,
    pub damage: Vec<Damage>,
    /// Pieces and chunks taken into the timeline.
    pub taken: u64,
    pub chunks: u64,
}

pub(crate) fn built(path: &Path, run: RunId) -> Built {
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let held = store.read_run(run).expect("the run opens");
    let track = id(&voltage());
    let chain = held.chain_of(track);
    let before = chain.work();
    let (timeline, damage) = chain.series_timeline(track).expect("a timeline");
    let taken = chain.work().since(&before).series_taken;
    let stretches = timeline.stretches().iter().map(|s| (s.first_item, s.end_item, s.grid)).collect();
    let chunks = chain.chunks(track).expect("chunks").len() as u64;
    Built { stretches, damage, taken, chunks }
}

/// A project of two runs of one series track id, the file cut between them when `cut`; its path and the runs.
fn two_runs(root: &Path, cut: bool) -> (std::path::PathBuf, [RunId; 2]) {
    let project: ProjectFile = common::project_with(root, never());
    let first = long_run(&project, 1, VALUES);
    if cut {
        project.cut().expect("cut");
    }
    let second = long_run(&project, 2, VALUES);
    project.close().expect("closed");
    (common::project_path(root), [first, second])
}

/// The timeline of a run alone in a project: its one piece's stretches.
fn alone(seed: u64) -> Built {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let run = long_run(&project, seed, VALUES);
    project.close().expect("closed");
    let b = built(&common::project_path(root.path()), run);
    assert!(b.chunks >= 2, "{} chunks", b.chunks);
    assert_eq!((b.taken, &b.damage[..]), (1, &[][..]), "the piece's stretches taken, no chunk");
    b
}

/// Two runs of one track id, each in a piece of its own: each run's timeline takes its piece's stretches, no chunk's
/// entry or head, and is the one the run has alone in a project.
#[test]
fn a_piece_of_one_runs_chunks_gives_its_stretches_to_that_run() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = two_runs(root.path(), true);
    for (run, seed) in runs.into_iter().zip([1, 2]) {
        let (b, want) = (built(&path, run), alone(seed));
        assert_eq!(b.stretches, want.stretches, "run {seed}");
        assert_eq!(b.damage, [], "run {seed}");
        assert_eq!(b.chunks, want.chunks, "run {seed}");
        assert_eq!(b.taken, 1, "run {seed}: its piece taken, no chunk of {}", b.chunks);
    }
}

/// Two runs of one track id whose chunks share a piece: the piece's stretches, which join both runs' samples, are
/// refused, and each run's timeline is built from its own chunks, the one it has alone in a project.
#[test]
fn a_piece_of_two_runs_chunks_gives_its_stretches_to_neither() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = two_runs(root.path(), false);
    for (run, seed) in runs.into_iter().zip([1, 2]) {
        let (b, want) = (built(&path, run), alone(seed));
        assert_eq!(b.stretches, want.stretches, "run {seed}");
        assert_eq!(b.damage, [], "run {seed}");
        assert_eq!(b.taken, 1 + b.chunks, "run {seed}: the piece and each of its chunks taken");
    }
}

/// Pieces the long run of [over_pieces] is written over.
const PARTS: i32 = 3;
/// Samples of the long run in each of them: several chunks.
const LONG: i32 = 2 * VALUES;

/// A run of [PARTS] times [LONG] samples of the track, [LONG] at a time, the file cut between them when `cut`.
fn run_in_parts(project: &ProjectFile, seed: u64, cut: bool) -> RunId {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = SeriesChain::Shared;
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
        .expect("a track");
    let noise: Vec<i32> = (0..PARTS * LONG).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed())).collect();
    for (i, part) in noise.chunks(LONG.unsigned_abs() as usize).enumerate() {
        if cut && i > 0 {
            project.cut().expect("cut");
        }
        w.push_samples(10, part).expect("samples");
    }
    w.state_ends(Vec::new()).expect("no ends stated");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// A project of a short run and, after a cut, a long run of the same track id; the long run over [PARTS] pieces when `cut`.
fn over_pieces(root: &Path, cut: bool) -> Built {
    let project: ProjectFile = common::project_with(root, never());
    long_run(&project, 1, VALUES);
    project.cut().expect("cut");
    let run = run_in_parts(&project, 2, cut);
    project.close().expect("closed");
    built(&common::project_path(root), run)
}

/// A long run over several pieces, its track id shared with an older run in a piece before: its timeline takes each
/// of its pieces' stretches and no chunk, and is the one it has in one piece.
#[test]
fn a_long_run_over_pieces_takes_each_pieces_stretches() {
    let (cut, whole) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let (b, want) = (over_pieces(cut.path(), true), over_pieces(whole.path(), false));
    assert_eq!(b.damage, []);
    assert_eq!(b.stretches, want.stretches, "the timeline of the run in one piece");
    assert!(b.chunks > PARTS.unsigned_abs().into(), "{} chunks", b.chunks);
    assert_eq!(b.taken, PARTS.unsigned_abs().into(), "its pieces taken, no chunk of {}", b.chunks);
}
