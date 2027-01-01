//! A project of many closed runs over many lanes, as an app leaves it that records a run a few times a day for a year
//! (CORE-247, CORE-248): what its opening fetches, then its first lane, then all of them.
//!
//! Each run brings a few of the lanes, one after the other in turn, so that each lane has the data of many runs: two events
//! tracks for each series, all in the project file. The file is cut into pieces of equal bytes and gathered by its close.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_query::{ReadsAnswer, reads_of_opening};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, Gathered, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::index::{ENTRY_LEN, LIST_LEN, PAGE_LEN, STATE_TRACK_ID};
use ww_tape::{
    BlockKind, Codec, Element, ElementDesc, Ends, EventsDef, SampleShape, Slot, TapeReader, TrackDefOwned, TrackKindOwned, TypeRefOwned,
    TypedItemOwned,
};
use ww_tape_fs::FileSource;
use ww_version::{FullVersionOwned, VersionOwned};

use super::{EVENT_BYTES, PROJECT, Res, WAIT, number, random_payload};
use crate::series_ingest::{noise_i16, record};
use crate::widget::Host;

/// Ticks of a run, and from the start of one to the start of the next.
const RUN_TICKS: i64 = 60_000_000_000;
const APART_TICKS: i64 = 100_000_000_000;
/// One lane in this many is a series.
const SERIES_EVERY: u32 = 3;
/// Bytes of a chunk, as an app sets them whose lanes are to show up soon after they are recorded.
const CHUNK_BYTES: usize = 64 << 10;
/// Bytes of what an app keeps with each run: how the devices were set up.
const CONFIGURED_BYTES: usize = 600;
/// Bytes of a block of what an opening reads, as `ef reads` counts them.
const BLOCK_BYTES: std::num::NonZeroU64 = std::num::NonZeroU64::new(256 << 10).expect("not zero");

/// How large such a project is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    runs: u32,
    lanes: u32,
    /// The lanes each run has data of
    per_run: u32,
    /// The pieces its data lie in, the gathered one beside them
    pieces: u32,
    bytes: u64,
}

impl std::fmt::Display for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { runs, lanes, per_run, pieces, .. } = self;
        write!(f, "{runs} runs of {per_run} tracks over {lanes} lanes, {pieces} pieces and the gathered one")
    }
}

impl Shape {
    /// What `RUNS=`, `LANES=`, `RUN_LANES=`, `PIECES=` and `MIB=` ask for; None without the first.
    pub(super) fn asked() -> Res<Option<Self>> {
        let count = |name: &str, default: u64| -> Res<u32> { Ok(u32::try_from(number(name, default)?)?) };
        let shape = Self {
            runs: count("RUNS", 0)?,
            lanes: count("LANES", 130)?.max(1),
            per_run: count("RUN_LANES", 4)?.max(1),
            pieces: count("PIECES", 3)?.max(1),
            bytes: number("MIB", 1144)? << 20,
        };
        if shape.runs == 0 {
            return Ok(None);
        }
        if shape.per_run > shape.lanes || u64::from(shape.runs) * u64::from(shape.per_run) < u64::from(shape.lanes) {
            return Err(format!("{shape:?}: each lane needs a run, and a run each lane once").into());
        }
        Ok(Some(shape))
    }

    pub(super) fn lanes(&self) -> u32 {
        self.lanes
    }

    /// The time all its runs take.
    pub(super) fn span(&self) -> Res<TickSpan> {
        Ok(TickSpan::new(Tick(0), Tick(i64::from(self.runs) * APART_TICKS)).ok_or("a span")?)
    }

    /// Write it into `folder`; its close gathers it.
    pub(super) fn write(&self, folder: &Path) -> Res<()> {
        let options = StoreOptions::deterministic();
        let store = Store::open(&folder.join(PROJECT), options)?;
        let noise = noise_i16(1 << 20);
        let each = self.bytes / u64::from(self.runs) / u64::from(self.per_run);
        let per_piece = self.runs.div_ceil(self.pieces);
        for run in 0..self.runs {
            if run > 0 && run.is_multiple_of(per_piece) {
                store.project().cut()?;
            }
            self.write_run(&store, run, (each, &noise))?;
        }
        match store.close_told()?.gathered {
            Some(Ok(Gathered::Done)) => Ok(()),
            other => Err(format!("the project was not gathered: {other:?}").into()),
        }
    }

    /// Run number `run` of `bytes` a track, shown over its tracks.
    fn write_run(&self, store: &Store, run: u32, (bytes, noise): (u64, &[i16])) -> Res<RunId> {
        let record = RunRecordOwned { application: Some(configured(run)), ..record(u64::from(run)) };
        let options = RunOptions { chunk_bytes: CHUNK_BYTES, ..RunOptions::deterministic() };
        let mut w = store.begin_run(&record, options)?;
        w.add_clock(&eventfull_samples::ns_clock()?)?;
        let start = Tick(i64::from(run) * APART_TICKS);
        let mut tracks = Vec::new();
        for n in 0..self.per_run {
            let lane = (run * self.per_run + n) % self.lanes;
            if lane.is_multiple_of(SERIES_EVERY) {
                let samples = usize::try_from(bytes / 2)?;
                let period = RUN_TICKS / i64::try_from(samples)?;
                let def = series(10 + n, lane, Ratio64::new(period.unsigned_abs(), 1).ok_or("a period")?);
                tracks.push(track_def_id(&def));
                let mut s = w.add_series_track(&def, start, Some(Codec::RAW), SeriesChain::Shared)?;
                let mut left = samples;
                while left > 0 {
                    let batch = noise.get(..left.min(noise.len())).ok_or("a batch")?;
                    s.push_samples(batch)?;
                    left -= batch.len();
                }
            } else {
                let kind = EventsDef { ends: Ends::Instants, flags: true };
                let def = crate::event_reads::def(10 + n, &format!("device/bus/events {lane}"), kind);
                tracks.push(track_def_id(&def));
                let mut h = w.add_events_track(&def)?;
                let events = i64::try_from(bytes)? / i64::try_from(EVENT_BYTES)?;
                let mut payload = [0; EVENT_BYTES];
                let mut x = 0x2545_f491_4f6c_dd1d_u64 + u64::from(run * self.per_run + n);
                for i in 0..events {
                    random_payload(&mut x, &mut payload);
                    let at = Tick(start.0 + i * (RUN_TICKS / events));
                    h.push(at, at, 0, &payload)?;
                }
            }
        }
        let id = w.id();
        w.close(CloseAs::Closed)?;
        store.put(id, &tracks, None, Aborted::Refuse)?;
        Ok(id)
    }
}

/// What the app keeps with run number `run`.
fn configured(run: u32) -> TypedItemOwned {
    TypedItemOwned {
        ty: TypeRefOwned {
            krate: FullVersionOwned::new("bench".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: "Configured".into(),
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        value: (0..CONFIGURED_BYTES)
            .map(|n| (n as u32).wrapping_mul(run.wrapping_add(7)).to_le_bytes()[1])
            .collect(),
    }
}

/// The definition of the series of lane `lane`, a sample each `ticks` ticks.
fn series(track: u32, lane: u32, ticks: Ratio64) -> TrackDefOwned {
    let label = format!("device/input/series {lane}");
    let mut def = crate::series_ingest::def(SampleShape::scalar(ElementDesc::of(Element::I16)), true);
    def.number = ww_tape::TrackNum::new(track);
    def.key = ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name(&label)]);
    def.label = label;
    if let TrackKindOwned::Series(grid) = &mut def.kind {
        grid.period = ticks;
    }
    def
}

/// Frames of `host` until one draws the data of a lane.
pub(super) fn first_lane(host: &mut Host, store: &Arc<Store>) -> Res<()> {
    let mut told = store.subscribe();
    let since = Instant::now();
    while host.shapes() == 0 {
        if since.elapsed() > WAIT {
            return Err("no lane was drawn in time".into());
        }
        host.frame()?;
        told.wait(std::time::Duration::from_millis(5));
    }
    Ok(())
}

/// What an opening of the project in `folder` reads on this PC, by piece and by what it holds.
pub(super) fn print_reads(folder: &Path) -> Res<()> {
    let ReadsAnswer { rows, .. } = reads_of_opening(&folder.join(PROJECT), None, BLOCK_BYTES, "remote-look", &mut |_, _, _| {})?;
    println!("what the opening reads on this PC:");
    println!("{:<6} {:<18} {:<12} {:>10} {:>8}", "piece", "whose", "what", "MB", "blocks");
    for r in rows.iter().filter(|r| r.step == "open" && r.bytes >= 10_000) {
        let piece = r.piece.map_or_else(String::new, |p| p.to_string());
        println!("{piece:<6} {:<18} {:<12} {:>10.2} {:>8}", r.owner, r.kind, r.bytes as f64 / 1e6, r.blocks);
    }
    Ok(())
}

/// What the index of each piece of the project in `folder` lists: its entries by what they name and the rows over them, with
/// the bytes they take, and how many definitions it names, each counted once.
pub(super) fn print_indexes(folder: &Path) -> Res<()> {
    let file = FileSource::open(&folder.join(PROJECT))?;
    let t = TapeReader::open(&file)?;
    println!("what the indexes list (entries of {ENTRY_LEN} bytes):");
    println!("{:<6} {:<18} {:>10} {:>10} {:>10}", "piece", "entries of", "entries", "MB", "pages");
    for piece in 0..t.pieces().len() {
        let mut lists: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let (mut pages, mut definitions, mut names) = (0, BTreeSet::new(), BTreeSet::new());
        for page in t.piece_pages(piece)? {
            let of = match (page.track_id, page.key.kind) {
                (STATE_TRACK_ID, _) if page.key.state_track == 0 => "definitions",
                (STATE_TRACK_ID, _) => "state",
                (_, BlockKind::Summary) => "summaries",
                (_, BlockKind::Records) => "entries and logs",
                _ => "chunks",
            };
            if of == "definitions" {
                for e in t.page_entries(piece, &page)? {
                    definitions.extend(e.state().map(|s| (s.slot, s.hash)));
                }
            }
            names.insert((page.track_id, page.key));
            let (count, pages_of) = lists.entry(of).or_default();
            *count += page.count;
            *pages_of += 1;
            pages += 1;
        }
        let n = piece + 1;
        for (of, (count, pages)) in lists {
            println!("{n:<6} {of:<18} {count:>10} {:>10.2} {pages:>10}", (count * ENTRY_LEN) as f64 / 1e6);
        }
        let rows = (pages * PAGE_LEN + names.len() * LIST_LEN) as f64 / 1e6;
        println!("{n:<6} {:<18} {:>10} {rows:>10.2} {pages:>10}", "lists and rows", names.len());
        println!("{n:<6} definitions named, each once: {}", definitions.len());
        print_copies(&t, piece)?;
    }
    Ok(())
}

/// Which definitions piece `piece` of `t` holds, by kind: how many there are, how often they are said, and the bytes of one
/// copy of each and of all.
fn print_copies(t: &TapeReader<&FileSource>, piece: usize) -> Res<()> {
    let mut said: BTreeMap<Slot, u64> = BTreeMap::new();
    for page in t.definition_pages(piece)? {
        for s in t.page_entries(piece, &page)?.iter().filter_map(|e| e.state()) {
            *said.entry(s.slot).or_default() += 1;
        }
    }
    let mut kinds: BTreeMap<String, [u64; 4]> = BTreeMap::new();
    for (slot, item) in t.definitions_at(piece, u64::MAX)?.items {
        let name = format!("{slot:?}");
        let kind = match slot {
            Slot::Own { kind, .. } => format!("{kind:?}"),
            _ => name.split([' ', '{']).next().unwrap_or_default().to_owned(),
        };
        let copies = said.get(&slot).copied().unwrap_or_default();
        let bytes = item.item.len() as u64;
        let row = kinds.entry(kind).or_default();
        for (sum, more) in row.iter_mut().zip([1, copies, bytes, bytes * copies]) {
            *sum += more;
        }
    }
    println!(
        "{:<6} {:<18} {:>10} {:>10} {:>10} {:>10}",
        "piece", "definitions of", "each once", "said", "MB once", "MB said"
    );
    for (kind, [one, copies, bytes, all]) in kinds {
        let mb = |bytes: u64| bytes as f64 / 1e6;
        println!("{:<6} {kind:<18} {one:>10} {copies:>10} {:>10.2} {:>10.2}", piece + 1, mb(bytes), mb(all));
    }
    Ok(())
}
