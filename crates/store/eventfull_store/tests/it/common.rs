//! A run of three event tracks on two clocks, written from seeded workloads.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{
    ChainReader, CloseAs, EventItem, OpenFiles, PieceFiles, ProjectFile, ProjectOptions, ReadMode, RunClosed, RunOptions, RunReader,
    RunWriter, TrackOwner,
};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick, Ticks};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub const HOST: ClockKey = ClockKey(0x4057);
pub const DEV: ClockKey = ClockKey(0xde7);

pub fn run_record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 4, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// As [run_record], with `pad` bytes more that no codec makes small: the blocks behind the record lie elsewhere.
pub fn padded_record(seed: u64, pad: usize) -> RunRecordOwned {
    let mut record = run_record(seed);
    let mut x = 0x9e37_79b9_u32;
    record.producer.git_sha.extend((0..pad).map(|_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        char::from(b'!' + (x % 90) as u8)
    }));
    record
}

/// A 1 GHz clock.
pub fn clock(key: ClockKey, label: &str) -> Clock {
    let rate = Rate::new(Magnitude::pow10(9));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, label.into()).expect("a clock")
}

pub fn track(number: u32, clock: u32, label: &str, input: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: input.into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(kind),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// One track's items as written.
pub struct Written {
    pub def: TrackDefOwned,
    pub items: Vec<EventItem>,
}

/// The tracks of [write]: bursty instants with flags, spans, periodic instants on the device clock.
pub fn workloads(n: usize, seed: u64) -> Vec<(TrackDefOwned, Vec<EventItem>)> {
    let bursty = eventfull_datagen::bursty(n, seed);
    let spans = eventfull_datagen::bursty_spans(n, seed + 1);
    let periodic = eventfull_datagen::periodic_jitter(n, seed + 2, Ticks(1000), Ticks(100));
    let items = |w: &eventfull_datagen::Workload, flags: bool| -> Vec<EventItem> {
        w.starts
            .iter()
            .enumerate()
            .map(|(i, s)| EventItem {
                ordinal: i as u64,
                start: *s,
                end: w.ends.as_ref().map_or(*s, |e| e[i]),
                flags: if flags && i % 7 == 0 { 1 << (i % 3) } else { 0 },
                payload: (0..(i % 11)).map(|b| (b * 31 + i) as u8).collect(),
                suspect: false,
            })
            .collect()
    };
    vec![
        (track(1, 1, "rx.frames", "a", EventsDef { ends: Ends::Instants, flags: true }), items(&bursty, true)),
        (
            track(2, 1, "rx.transfers", "a", EventsDef { ends: Ends::Spans, flags: false }),
            items(&spans, false),
        ),
        (track(3, 2, "dev.tick", "b", EventsDef::INSTANTS), items(&periodic, false)),
    ]
}

/// The project file of the tests' runs under scratch folder `root`.
pub fn project_path(root: &Path) -> std::path::PathBuf {
    root.join("p.wwt")
}

/// The project under `root`, deterministic: opened when it is there, else created.
pub fn project(root: &Path) -> ProjectFile {
    project_cut(root, ProjectOptions::deterministic().cut)
}

/// [project], its pieces cut as `cut` says.
pub fn project_cut(root: &Path, cut: ww_tape::CutPolicy) -> ProjectFile {
    project_with(root, ProjectOptions { cut, ..ProjectOptions::deterministic() })
}

/// [project] with `options`.
pub fn project_with(root: &Path, options: ProjectOptions) -> ProjectFile {
    let path = project_path(root);
    if path.exists() {
        ProjectFile::open(&path, options).expect("open the project")
    } else {
        ProjectFile::create(&path, options).expect("create the project")
    }
}

/// Run `run` of the project under `root`, its tracks in the project file read by owner.
pub fn read_run(root: &Path, run: RunId) -> ChainReader<PieceFiles> {
    read_run_as(root, run, ReadMode::Prefix)
}

/// [read_run] in `mode`.
pub fn read_run_as(root: &Path, run: RunId, mode: ReadMode) -> ChainReader<PieceFiles> {
    open_run(root, run, mode).expect("open")
}

/// Run `run` of the project under `root` read in `mode`, its tracks in the project file read by owner.
pub fn open_run(root: &Path, run: RunId, mode: ReadMode) -> Result<ChainReader<PieceFiles>, eventfull_store::StoreError> {
    let files = PieceFiles::new(vec![project_path(root)], OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    ChainReader::open_as(files, mode, TrackOwner::Of(run.to_tape()))
}

/// Where track `track` of run `run` of the project under `root` has a chain of its own: its stream file, in a folder of its own the
/// newest of its piece files.
pub fn stream_path(root: &Path, run: RunId, track: eventfull_core::TrackId) -> std::path::PathBuf {
    stream_paths(root, run, track).pop().expect("a file")
}

/// Every file of the chain at [stream_path], oldest first.
pub fn stream_paths(root: &Path, run: RunId, track: eventfull_core::TrackId) -> Vec<std::path::PathBuf> {
    use eventfull_store::layout;
    let files = layout::files_dir(&project_path(root));
    if !in_folders() {
        return vec![layout::stream_file(&files, run, track)];
    }
    let folder = layout::stream_folder(&files, run, track);
    let listed = std::fs::read_dir(&folder).into_iter().flatten().map(|f| f.expect("a file").path());
    let mut pieces: Vec<_> = listed.collect();
    pieces.sort();
    // where its first piece goes, for a track without one
    if pieces.is_empty() {
        vec![folder.join("00000000.wwt")]
    } else {
        pieces
    }
}

/// Where track `track` of run `run` lies: its stream file, or its folder.
pub fn stream_place(root: &Path, run: RunId, track: eventfull_core::TrackId) -> std::path::PathBuf {
    use eventfull_store::layout;
    let files = layout::files_dir(&project_path(root));
    if in_folders() {
        layout::stream_folder(&files, run, track)
    } else {
        layout::stream_file(&files, run, track)
    }
}

/// The file that holds piece `piece` of the chain of its own of track `track`.
pub fn stream_path_of(root: &Path, run: RunId, track: eventfull_core::TrackId, piece: usize) -> std::path::PathBuf {
    let paths = stream_paths(root, run, track);
    if in_folders() { paths[piece].clone() } else { paths[0].clone() }
}

/// The bytes of each piece of the chain of its own of track `track`.
pub fn stream_pieces(root: &Path, run: RunId, track: eventfull_core::TrackId) -> Vec<Vec<u8>> {
    stream_paths(root, run, track).iter().flat_map(|p| pieces_of(p)).collect()
}

/// Copy the files of folder `from`, and of those in it, into folder `to`, made where it is missing.
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for e in std::fs::read_dir(from).expect("a folder") {
        let e = e.expect("an entry");
        let to = to.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).expect("copied");
        }
    }
}

/// The files of folder `dir` and of those in it.
pub fn files_in(dir: &Path) -> Vec<std::path::PathBuf> {
    let listed = std::fs::read_dir(dir).expect("a folder").map(|e| e.expect("an entry").path());
    listed.flat_map(|p| if p.is_dir() { files_in(&p) } else { vec![p] }).collect()
}

/// The stream file of series `track` of run `run` read in `mode`.
pub fn open_stream(
    root: &Path,
    run: RunId,
    track: eventfull_core::TrackId,
    mode: ReadMode,
) -> Result<ChainReader<PieceFiles>, eventfull_store::StoreError> {
    let files = PieceFiles::new(stream_paths(root, run, track), OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    ChainReader::open_as(files, mode, TrackOwner::Of(run.to_tape()))
}

/// Run `run` as the entries of the project under `root` say.
pub fn run_state(root: &Path, run: RunId) -> eventfull_core::RunState {
    let p = project(root);
    let state = p.state().runs.get(&run).cloned().expect("the run is in the project");
    p.close().expect("closed");
    state
}

/// Every chain of run `run` of the project under `root`: the project file and its stream files.
pub fn run_reader(root: &Path, run: RunId) -> RunReader {
    RunReader::open(&project_path(root), run, ReadMode::Prefix).expect("open")
}

/// Write the [workloads] as one run under `root`, interleaving the tracks by item.
pub fn write(root: &Path, n: usize, seed: u64, options: RunOptions) -> (RunClosed, Vec<Written>) {
    let mut w = start(root, seed, options);
    let written = push_events(&mut w, n, seed);
    (w.close(CloseAs::Closed).expect("close"), written)
}

/// A run of `run_record(seed)` with the host and device clocks and the map between them.
pub fn start(root: &Path, seed: u64, options: RunOptions) -> W {
    let mut w = W::create(root, &run_record(seed), options).expect("create");
    add_clocks(&mut w);
    w
}

/// Add the host and device clocks and the map between them to a run that has no clock yet.
pub fn add_clocks<R: Closes>(w: &mut W<R>) {
    assert_eq!(w.add_clock(&clock(HOST, "host")).expect("clock"), 1);
    assert_eq!(w.add_clock(&clock(DEV, "dev")).expect("clock"), 2);
    let map = ClockMap::new(DEV, HOST, vec![MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment")]).expect("map");
    w.add_map(&map).expect("map");
}

/// Add the [workloads] as events tracks and push their items, interleaved by item.
pub fn push_events<R: Closes>(w: &mut W<R>, n: usize, seed: u64) -> Vec<Written> {
    let tracks = workloads(n, seed);
    for (def, _) in &tracks {
        w.add_events_track(def).expect("track");
    }
    for i in 0..n {
        for (def, items) in &tracks {
            let it = &items[i];
            w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        }
    }
    tracks.into_iter().map(|(def, items)| Written { def, items }).collect()
}

/// Every item of every written track read back equals what was written.
pub fn assert_items<P: eventfull_store::PieceSources>(r: &ChainReader<P>, written: &[Written]) {
    for w in written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        assert_eq!(r.items(id, None).expect("items").items, w.items, "track {}", w.def.label);
    }
}

/// A writer that closes as a [RunWriter] does: a [RunWriter] or a store's [StoreWriter](eventfull_store::StoreWriter).
pub trait Closes: Sized {
    fn get(&self) -> &RunWriter;
    fn get_mut(&mut self) -> &mut RunWriter;
    fn end(self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError>;
}

/// A run writer with the project it writes into, which closes with it when no other writer holds it.
pub struct InProject {
    pub w: RunWriter,
    pub project: ProjectFile,
}

impl InProject {
    /// A run of `run` in the project under `root`, which it opens or creates and closes with the run: its pieces cut
    /// as the run's options say.
    pub fn create(root: &Path, run: &RunRecordOwned, options: RunOptions) -> Result<Self, eventfull_store::StoreError> {
        // the run's cut and index policy are the project's: its tracks share the project file's pieces
        let project = project_with(
            root,
            ProjectOptions {
                cut: options.cut,
                index: options.index,
                ..ProjectOptions::deterministic()
            },
        );
        let w = RunWriter::begin_in(&project, run, options)?;
        Ok(Self { w, project })
    }

    /// Run `id` of the project under `root` reopened to write on, the project opened for it and closed with the run.
    pub fn reopen(root: &Path, id: RunId, options: RunOptions) -> Result<Self, eventfull_store::StoreError> {
        let project = project(root);
        match RunWriter::reopen_in(&project, id, options) {
            Ok(w) => Ok(Self { w, project }),
            Err(e) => {
                project.close().expect("a refused reopen holds no run");
                Err(e)
            }
        }
    }

    /// Close the run, then the project when no other writer holds it.
    pub fn close(self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        Closes::end(self, how)
    }
}

/// A run of `run` in a new project kept in memory, bounded at `bound`, deterministic.
pub fn in_memory(
    run: &RunRecordOwned,
    options: RunOptions,
    bound: eventfull_store::MemoryBound,
) -> Result<InProject, eventfull_store::StoreError> {
    in_memory_on(run, options, ProjectOptions::deterministic(), bound)
}

/// [in_memory] in a project of `project`'s options.
pub fn in_memory_on(
    run: &RunRecordOwned,
    options: RunOptions,
    project: ProjectOptions,
    bound: eventfull_store::MemoryBound,
) -> Result<InProject, eventfull_store::StoreError> {
    let project = ProjectFile::memory(project, bound)?;
    let w = RunWriter::begin_in(&project, run, options)?;
    Ok(InProject { w, project })
}

impl std::ops::Deref for InProject {
    type Target = RunWriter;
    fn deref(&self) -> &RunWriter {
        &self.w
    }
}

impl std::ops::DerefMut for InProject {
    fn deref_mut(&mut self) -> &mut RunWriter {
        &mut self.w
    }
}

impl Closes for InProject {
    fn get(&self) -> &RunWriter {
        &self.w
    }
    fn get_mut(&mut self) -> &mut RunWriter {
        &mut self.w
    }
    fn end(mut self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        let closed = self.w.close(how)?;
        drop(self.w);
        self.project.close()?;
        Ok(closed)
    }
}

impl Closes for RunWriter {
    fn get(&self) -> &RunWriter {
        self
    }
    fn get_mut(&mut self) -> &mut RunWriter {
        self
    }
    fn end(mut self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        self.close(how)
    }
}

impl Closes for eventfull_store::StoreWriter {
    fn get(&self) -> &RunWriter {
        self
    }
    fn get_mut(&mut self) -> &mut RunWriter {
        self
    }
    fn end(mut self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        self.close(how)
    }
}

/// A run writer with the handle of every track it added, called by track number as one thread would.
pub struct W<R: Closes = InProject> {
    pub w: R,
    pub events: std::collections::BTreeMap<u32, eventfull_store::EventsWriter>,
    pub series: std::collections::BTreeMap<u32, eventfull_store::SeriesWriter>,
    /// Where series go when added
    pub chain: eventfull_store::SeriesChain,
}

impl W<InProject> {
    /// A run of `run` in the project under `root`, which it opens or creates and closes with the run: its pieces cut
    /// as the run's options say.
    pub fn create(root: &Path, run: &RunRecordOwned, options: RunOptions) -> Result<Self, eventfull_store::StoreError> {
        InProject::create(root, run, options).map(Self::new)
    }
}

impl W<RunWriter> {
    /// A run of `run` in `project`, which stays open after the run's close.
    pub fn begin_in(project: &ProjectFile, run: &RunRecordOwned, options: RunOptions) -> Result<Self, eventfull_store::StoreError> {
        RunWriter::begin_in(project, run, options).map(Self::new)
    }
}

impl<R: Closes> std::ops::Deref for W<R> {
    type Target = RunWriter;
    fn deref(&self) -> &RunWriter {
        self.w.get()
    }
}

impl<R: Closes> std::ops::DerefMut for W<R> {
    fn deref_mut(&mut self) -> &mut RunWriter {
        self.w.get_mut()
    }
}

impl<R: Closes> W<R> {
    /// Series added get chains of their own, as the tests of a series chain want.
    pub fn new(w: R) -> Self {
        Self {
            w,
            events: Default::default(),
            series: Default::default(),
            chain: if in_folders() {
                eventfull_store::SeriesChain::Pieces
            } else {
                eventfull_store::SeriesChain::Own
            },
        }
    }

    pub fn add_events_track(&mut self, def: &TrackDefOwned) -> Result<(), eventfull_store::StoreError> {
        let h = self.w.get_mut().add_events_track(def)?;
        self.events.insert(def.number.get(), h);
        Ok(())
    }

    pub fn add_series_track(&mut self, def: &TrackDefOwned, first: Tick, codec: ww_tape::Codec) -> Result<(), eventfull_store::StoreError> {
        let h = self.w.get_mut().add_series_track(def, first, Some(codec), self.chain)?;
        self.series.insert(def.number.get(), h);
        Ok(())
    }

    fn ev(&mut self, track: u32) -> Result<&mut eventfull_store::EventsWriter, eventfull_store::StoreError> {
        self.events
            .get_mut(&track)
            .ok_or(eventfull_store::StoreError::Refused(eventfull_store::Refused::UnknownTrack { number: track }))
    }

    fn se(&mut self, track: u32) -> Result<&mut eventfull_store::SeriesWriter, eventfull_store::StoreError> {
        self.series
            .get_mut(&track)
            .ok_or(eventfull_store::StoreError::Refused(eventfull_store::Refused::UnknownTrack { number: track }))
    }

    pub fn push(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), eventfull_store::StoreError> {
        self.ev(track)?.push(start, end, flags, payload)
    }

    pub fn push_samples<T: ww_tape::Sample + Send + Sync + 'static>(
        &mut self,
        track: u32,
        values: &[T],
    ) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.push_samples(values)
    }

    pub fn series_gap(&mut self, track: u32, tick: Tick) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.gap(tick)
    }

    pub fn series_restart(&mut self, track: u32, tick: Tick, scale: Magnitude) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.restart(tick, scale)
    }

    pub fn series_rescale(&mut self, track: u32, scale: Magnitude) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.rescale(scale)
    }

    /// Every track's open chunk sealed, as a live writer's flush.
    pub fn seal_all(&mut self) -> Result<(), eventfull_store::StoreError> {
        for h in self.events.values_mut() {
            h.seal()?;
        }
        for h in self.series.values_mut() {
            h.seal()?;
        }
        self.w.get().seal_all()
    }

    pub fn close(self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        let Self { w, events, series, .. } = self;
        drop(events);
        drop(series);
        w.end(how)
    }
}

impl W<InProject> {
    /// Close the run alone: its project, which other runs may still write, is left open and handed back.
    pub fn close_run(self, how: CloseAs<'_>) -> Result<(RunClosed, ProjectFile), eventfull_store::StoreError> {
        let Self { w, events, series, .. } = self;
        drop((events, series));
        let InProject { mut w, project } = w;
        let closed = w.close(how)?;
        Ok((closed, project))
    }
}

/// The item of a state read that no lost record can hide.
pub fn whole(s: eventfull_store::StateAt) -> Option<eventfull_store::StateValue> {
    assert!(s.whole, "a state read with nothing lost: {s:?}");
    s.item
}

/// A state events track, number 2 on clock 1: instants, each the track's state from its start on.
pub fn state_track() -> TrackDefOwned {
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..track(2, 1, "mode", "m", EventsDef::INSTANTS)
    }
}

/// The id of [state_track].
pub fn state_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&state_track())
}

/// A keyed state events track: number 3, clock 1, "callsites".
pub fn keyed_track() -> TrackDefOwned {
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::KEYED,
        ..track(3, 1, "callsites", "c", EventsDef::INSTANTS)
    }
}

/// The id of [keyed_track].
pub fn keyed_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&keyed_track())
}

/// (start, payload) of each item.
pub fn starts_payloads<'a>(items: impl IntoIterator<Item = &'a eventfull_store::EventItem>) -> Vec<(i64, Vec<u8>)> {
    items.into_iter().map(|i| (i.start, i.payload.clone())).collect()
}

/// CRC-32C, bitwise: what ww_tape checks a block and a chunk head with.
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x82f6_3b78 } else { crc >> 1 };
        }
    }
    !crc
}

/// Block `block` with its CRC (the last 4 bytes) made again after an edit.
pub fn reseal(block: &mut [u8]) {
    let n = block.len();
    let crc = crc32c(&block[..n - 4]);
    block[n - 4..].copy_from_slice(&crc.to_le_bytes());
}

/// Where each piece of the one-file chain at `path` is in it, in order.
pub fn piece_spans(path: &Path) -> Vec<std::ops::Range<usize>> {
    let file = ww_tape_fs::FileSource::open(path).expect("open");
    let t = ww_tape::TapeReader::open(&file).expect("a tape");
    t.pieces().iter().map(|p| p.start as usize..p.end as usize).collect()
}

/// The bytes of each piece of the one-file chain at `path`, in order: each reads alone.
pub fn pieces_of(path: &Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).expect("read");
    piece_spans(path).into_iter().map(|p| bytes[p].to_vec()).collect()
}

/// Track `written` as `d` reads it from a project file: under the file's track and clock numbers and the run's owner,
/// else as written.
pub fn assert_def(d: &eventfull_store::Described, written: &TrackDefOwned) {
    let id = eventfull_store::describe::track_def_id(written);
    let read = d.track_by_id(id).unwrap_or_else(|| panic!("track {} read", written.label));
    let as_written = TrackDefOwned {
        number: written.number,
        clock: written.clock,
        owner: written.owner,
        ..read.clone()
    };
    assert_eq!(&as_written, written, "track {}", written.label);
}

/// The one run's owner among the tracks of `sources`, as a reader of the pieces' own tracks lists them: other owners', but
/// for that of the run's stream tracks, whose id is no run's.
fn only_owner(sources: &[Vec<u8>]) -> Option<ww_tape::OwnerId> {
    let r = ChainReader::from_bytes(sources.to_vec(), ReadMode::Salvage).ok()?;
    let is_run = |owner: &[u8; 32]| RunId::from_tape(&ww_tape::OwnerId(*owner)).is_some();
    let owners: std::collections::BTreeSet<[u8; 32]> = r.described().others.values().copied().filter(is_run).collect();
    (owners.len() == 1).then(|| ww_tape::OwnerId(*owners.first().expect("one")))
}

/// The pieces `sources` of a project file holding one run, read in `mode` by that run's owner.
pub fn from_bytes(sources: Vec<Vec<u8>>, mode: ReadMode) -> Result<ChainReader<eventfull_store::PieceBytes>, eventfull_store::StoreError> {
    let owner = only_owner(&sources).map_or(TrackOwner::Piece, TrackOwner::Of);
    ChainReader::open_as(eventfull_store::PieceBytes::from(sources), mode, owner)
}

/// The pieces of the project file under `root`, each read alone.
pub fn project_pieces(root: &Path) -> Vec<Vec<u8>> {
    pieces_of(&project_path(root))
}

/// Where a run is: the project under a scratch folder, and the run's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAt {
    pub root: std::path::PathBuf,
    pub id: RunId,
}

impl RunAt {
    pub fn new(root: &Path, id: RunId) -> Self {
        Self { root: root.to_path_buf(), id }
    }

    pub fn id(&self) -> RunId {
        self.id
    }

    /// The project file holding the run.
    pub fn project(&self) -> std::path::PathBuf {
        project_path(&self.root)
    }

    /// Every chain of the run, read in `mode`.
    pub fn open(&self, mode: ReadMode) -> Result<RunReader, eventfull_store::StoreError> {
        RunReader::open(&self.project(), self.id, mode)
    }

    /// The owner its tracks name in the project file.
    pub fn owner(&self) -> ww_tape::OwnerId {
        self.id.to_tape()
    }
}

/// A layer as a test asks for it: run `run` shown over `range`, or over everything it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    pub run: RunId,
    pub range: Option<eventfull_core::ClockSpan>,
}

/// Every put over `track` taken back for it, then each of `l` put over it in order: the last is on top.
pub fn set_layers(store: &eventfull_store::Store, track: eventfull_core::TrackId, l: &[Layer], aborted: eventfull_store::Aborted) {
    let puts: std::collections::BTreeSet<_> = store.layers(track).into_iter().filter_map(|l| l.put()).collect();
    for put in puts {
        store.withdraw(put, &[track]).expect("withdraw");
    }
    for layer in l {
        store.put(layer.run, &[track], layer.range, aborted).expect("put");
    }
}

/// Take back every put of `run`, hidden ones included, so the run may be deleted.
pub fn withdraw_run(store: &eventfull_store::Store, run: RunId) {
    let puts: Vec<_> = store.project().state().puts.into_iter().filter(|(at, _)| at.run == run).collect();
    for (at, put) in puts {
        store.withdraw(at, &put.tracks.into_iter().collect::<Vec<_>>()).expect("withdraw");
    }
}

/// Where a test's store keeps its project: the store's integration tests run one body on each ([on_both]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// A project file in a scratch folder.
    File,
    /// A store kept in memory ([eventfull_store::Store::memory]).
    Memory,
}

/// The bound of a memory store in these tests: large enough that no test's store drops a piece.
pub const TEST_BOUND: u64 = 1 << 30;

/// A test's place for its store: a scratch folder, and the one memory store of a [Backing::Memory] test.
///
/// A file store is opened anew at each [At::store], as a new session of the same project file. A memory store lives
/// for the whole test: each [At::store] gives the same store, a session that never ends, and its [Opened::close] closes
/// nothing.
pub struct At {
    pub backing: Backing,
    dir: tempfile::TempDir,
    memory: std::sync::OnceLock<std::sync::Arc<eventfull_store::Store>>,
}

impl At {
    pub fn new(backing: Backing) -> Self {
        Self {
            backing,
            dir: tempfile::tempdir().expect("scratch"),
            memory: std::sync::OnceLock::new(),
        }
    }

    /// A test on files only.
    pub fn file() -> Self {
        Self::new(Backing::File)
    }

    /// The scratch folder.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The store, with `options` (a memory store takes those of its first open).
    pub fn store(&self, options: eventfull_store::StoreOptions) -> Opened {
        match self.backing {
            Backing::File => Opened::Own(eventfull_store::Store::open(&project_path(self.path()), options).expect("open")),
            Backing::Memory => {
                let s = self.memory.get_or_init(|| {
                    let bound = eventfull_store::MemoryBound::dropping(TEST_BOUND);
                    std::sync::Arc::new(eventfull_store::Store::memory(options, bound).expect("a memory store"))
                });
                Opened::Shared(std::sync::Arc::clone(s))
            }
        }
    }
}

/// A store as [At::store] gives it.
pub enum Opened {
    Own(eventfull_store::Store),
    Shared(std::sync::Arc<eventfull_store::Store>),
}

impl Opened {
    /// End the session: a file store is closed; a memory store goes on, the test's next open gives it again.
    pub fn close(self) -> Result<(), eventfull_store::StoreError> {
        match self {
            Self::Own(s) => s.close(),
            Self::Shared(_) => Ok(()),
        }
    }
}

impl std::ops::Deref for Opened {
    type Target = eventfull_store::Store;

    fn deref(&self) -> &eventfull_store::Store {
        match self {
            Self::Own(s) => s,
            Self::Shared(s) => s,
        }
    }
}

/// Where a track has a chain of its own in a project file: one stream file, or a folder with a file for each piece (CORE-277).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    OneFile,
    Folder,
}

/// Both, for a property to take one of.
pub const LAYOUTS: [Layout; 2] = [Layout::OneFile, Layout::Folder];

thread_local! {
    static LAYOUT: std::cell::Cell<Layout> = const { std::cell::Cell::new(Layout::OneFile) };
}

/// Run `body` with the tracks of [own_series], [own_events] and [own_bank] laid out as `layout` says.
pub fn laid_out(layout: Layout, body: impl FnOnce()) {
    lay_out(layout);
    body();
}

/// From here on this test's tracks of their own are laid out as `layout` says: for a property, whose body is no closure.
pub fn lay_out(layout: Layout) {
    LAYOUT.set(layout);
}

/// Whether a track of its own has a folder in this test.
pub fn in_folders() -> bool {
    LAYOUT.get() == Layout::Folder
}

/// The chain of a series track of its own, in this test's layout.
pub fn own_series() -> eventfull_store::SeriesChain {
    if in_folders() {
        eventfull_store::SeriesChain::Pieces
    } else {
        eventfull_store::SeriesChain::Own
    }
}

/// As [own_series], of an events track.
pub fn own_events() -> eventfull_store::EventsChain {
    if in_folders() {
        eventfull_store::EventsChain::Pieces
    } else {
        eventfull_store::EventsChain::Own
    }
}

/// As [own_series], of a bank of digital signals.
pub fn own_bank() -> eventfull_store::BankChain {
    if in_folders() {
        eventfull_store::BankChain::Pieces
    } else {
        eventfull_store::BankChain::Own
    }
}

/// A test whose one body runs with a track of its own in one file and in a folder, as `NAME::one_file` and `NAME::folder`.
macro_rules! on_both_layouts {
    ($(#[$attr:meta])* fn $name:ident() $body:block) => {
        $(#[$attr])*
        #[cfg(test)]
        mod $name {
            use super::*;

            fn body() $body

            #[test]
            fn one_file() {
                $crate::common::laid_out($crate::common::Layout::OneFile, body);
            }

            #[test]
            fn folder() {
                $crate::common::laid_out($crate::common::Layout::Folder, body);
            }
        }
    };
}

pub(crate) use on_both_layouts;

/// As [on_both], and once more on a file with each track of its own in a folder, as `NAME::folder`.
macro_rules! on_both_and_folder {
    ($(#[$attr:meta])* fn $name:ident($b:ident) $body:block) => {
        $(#[$attr])*
        #[cfg(test)]
        mod $name {
            use super::*;

            fn body($b: $crate::common::Backing) $body

            #[test]
            fn file() {
                body($crate::common::Backing::File);
            }

            #[test]
            fn memory() {
                body($crate::common::Backing::Memory);
            }

            #[test]
            fn folder() {
                $crate::common::laid_out($crate::common::Layout::Folder, || body($crate::common::Backing::File));
            }
        }
    };
}
pub(crate) use on_both_and_folder;

/// A test whose one body runs on both backings, as `NAME::file` and `NAME::memory`; the body takes the [Backing] as `b`.
macro_rules! on_both {
    ($(#[$attr:meta])* fn $name:ident($b:ident) $body:block) => {
        $(#[$attr])*
        #[cfg(test)]
        mod $name {
            use super::*;

            fn body($b: $crate::common::Backing) $body

            #[test]
            fn file() {
                body($crate::common::Backing::File);
            }

            #[test]
            fn memory() {
                body($crate::common::Backing::Memory);
            }
        }
    };
}
pub(crate) use on_both;
