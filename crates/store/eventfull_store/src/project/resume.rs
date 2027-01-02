//! A run of a project file taken again by a writer: the recovery of a run whose writer stopped without closing it,
//! and the reopen of a closed run to write on.
//!
//! The project file's mux resumed its last piece after its last whole block ([TapeMux::resume]); what the run wrote
//! up to there reads. Its writer is made again from what the file holds of it: its record, notes, clocks, maps,
//! hints and typed items ([DescribeState::resumed]), its tracks taken again from the mux under the numbers they have
//! in the file ([ProjectRun::retake_track]). A track whose [TracksAdded](eventfull_core::Call::TracksAdded) entry a
//! kill cut after its definition is named in a new entry. The summary trees of the piece, those of closed runs too, are made
//! again before that ([super::torn_piece]).
//!
//! A recovery seals the items the live log holds past each events track's last chunk, closes each stream file after
//! its last whole block, then ends the run with [Recovered](eventfull_core::Call::Recovered) and
//! [Closed](eventfull_core::Call::Closed) entries: the open chunks of tracks the log did not hold are lost, every
//! sealed one stays. A reopen writes a [Reopened](eventfull_core::Call::Reopened) entry and parks every track: an
//! events track at its next ordinal, its chunks in the files listed for live reads, the items its live log alone holds
//! open again, its stream file taken again; a
//! series needing a time ([SeriesWriter::gap](crate::SeriesWriter::gap),
//! [SeriesWriter::continue_grid](crate::SeriesWriter::continue_grid)), its stream file taken again.
//!
//! [TapeMux::resume]: ww_tape_mux::TapeMux::resume

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{CallOwned, ChainRef, RunId, RunOnly, StoreNote, TrackId, TracksOwned};
use ww_tape::piece::ChainEnd;
use ww_tape::{CloseReason, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::EventFields;

use super::next_item::Ends;
use super::run::{ProjectRun, Sends};
use super::{ProjectInner, RunHole, folder_again};
use crate::chain::Chain;
use crate::describe::{DescribeState, Described, Scope, store_key, track_def_id};
use crate::error::{Refused, RunRefused, StoreError};
use crate::events::{EventTrack, EventsOut, OwnEvents};
use crate::live::{ChunkList, ChunkLoc, LiveRun, PieceHome, PieceLoc, TrackRules};
use crate::pieces_writer::PiecesWriter;
use crate::read::{ReadMode, RunReader};
use crate::relations::StoredValues;
use crate::series_writer::{Retaken, SeriesTrack, def_summaries};
use crate::sources::ProjectPieces;
use crate::stream_place::StreamPlace;
use crate::verdicts::VerdictTable;
use crate::write::{Core, Ending, Parked, RunOptions, Shared};

/// Why a run is taken again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retake {
    /// Its writer stopped without closing it: it is ended.
    Recover,
    /// It is closed: a writer writes on.
    Reopen,
}

/// A run taken again: its writer, and what the file holds of it.
struct Taken {
    shared: Arc<Shared>,
    reader: RunReader,
    /// The producer's tracks, on the run's clock numbers
    tracks: Vec<TrackDefOwned>,
    /// Where the tracks of a reopened run go on; nothing for a recovery, which adds no item
    ends: Ends,
    /// The stream files of the tracks of a reopened run, their writers taken again
    streams: BTreeMap<TrackId, StreamAgain>,
}

/// The writer of a track's stream file, or of its folder of piece files, taken again: nothing is written through it yet.
type StreamAgain = (Chain, StreamPlace);

/// A chain's writer and its file or folder.
type ChainAt = (Chain, PathBuf);

/// `again` by where it lies: the writer of a stream file, or that of a folder.
fn by_place(again: Option<StreamAgain>) -> (Option<ChainAt>, Option<ChainAt>) {
    match again {
        Some((chain, StreamPlace::File(path))) => (Some((chain, path)), None),
        Some((chain, StreamPlace::Folder(dir))) => (None, Some((chain, dir))),
        None => (None, None),
    }
}

/// Recover run `id` of `project`, whose writer stopped without closing it, see the [module docs](self). What could
/// not be taken back (a stream file that doesn't read, an events track whose logged items don't go back in) is left
/// as a hole and returned; the rest is recovered.
pub(crate) fn recover(project: &Arc<ProjectInner>, id: RunId) -> Result<Vec<StoreError>, StoreError> {
    project.was_left(id);
    let verdicts = project.path().map_or_else(VerdictTable::new, VerdictTable::of_project);
    let Some(taken) = take(project, id, recovery_options(project, id), verdicts, Retake::Recover)? else {
        end_by_entries(project, id)?;
        return Ok(Vec::new());
    };
    let Taken { shared, mut reader, tracks, .. } = taken;
    let mut holes: Vec<StoreError> = std::mem::take(&mut reader.failed).into_iter().map(|(_, why)| why).collect();
    // a stream file gone, or one in which no piece reads: its samples are lost
    let unread = reader.streams.values().filter(|c| c.pieces().is_empty() || !c.unread().is_empty()).count() + reader.missing.len();
    holes.extend((0..unread).map(|_| StoreError::Runs(RunRefused::Unreadable { run: id })));
    let lost = reader.events.log().lost();
    holes.extend(lost.map(|lost| StoreError::Runs(RunRefused::LoggedItemsLost { run: id, lost })));
    for def in &tracks {
        let TrackKindOwned::Events(kind) = def.kind else { continue };
        let track = track_def_id(def);
        // a state track's puts are in the file as they were made: nothing of it is open; a stream file's track is never
        // logged: its stream file is closed below
        if def.repeat.state().is_some() || reader.streams.contains_key(&track) {
            continue;
        }
        let Some((first, items)) = reader.events.unsealed(track) else {
            continue;
        };
        // the log may have lost records too: its items stay there, read as they are
        if project.is_unproven(id, track) && reader.events.end_told(track)?.is_lost_after_chunk {
            holes.push(StoreError::Runs(RunRefused::EndLost { run: id, track }));
            continue;
        }
        // the window is the writer's, never recorded: a recovered run's open items are sealed by its end alone
        let rules = TrackRules { window: 0, ordered: false, puts: false, logs: true, gone: None };
        let live = shared.live.add_track(def.clone(), kind, track, clock_key(&shared, def), rules);
        if let Err(why) = take_open(&live, &items) {
            // the track's logged items are lost; what its chunks hold stays
            holes.push(why);
            continue;
        }
        let out = shared.core().project.retake_track(def, events_sends(&shared, def), first)?;
        let mut t = events_track(&shared, def, live, EventsOut::Shared(Box::new(out)), first);
        t.window = 0;
        shared.park(def.number.get(), Parked::Events(Box::new(t)));
    }
    holes.extend(close_streams(project, &reader, &shared));
    shared.end(Ending::Recovered, crate::close_waits::OnRefused::Lose)?;
    Ok(holes)
}

/// Put `items`, those a track's log holds past its chunks, back in the open chunk of `live`.
fn take_open(live: &crate::live::LiveTrack, items: &crate::live::OpenChunk) -> Result<(), StoreError> {
    items.payloads().enumerate().try_for_each(|(i, payload)| {
        let (Some(&start), Some(&end), Some(&flags)) = (items.starts.get(i), items.ends.get(i), items.flags.get(i)) else {
            return Ok(());
        };
        let values: Vec<u64> = items.relations.iter().map(|c| *c.get(i).expect("a value per item")).collect();
        live.insert((start, end, flags, payload), &values, None).map(drop)
    })
}

/// Recover each run of `project` whose writer stopped without closing it, those of other projects (`foreign`) left
/// out. One whose recovery fails is ended by its entries alone. What could not be taken back, by run.
pub(crate) fn recover_unclosed(project: &Arc<ProjectInner>, foreign: &BTreeSet<RunId>) -> Vec<RunHole> {
    let mut holes = Vec::new();
    for run in project.unclosed().into_iter().filter(|run| !foreign.contains(run)) {
        match recover(project, run) {
            Ok(lost) => holes.extend(lost.into_iter().map(|why| RunHole { run, why })),
            Err(why) => {
                holes.push(RunHole { run, why });
                if let Err(why) = end_by_entries(project, run) {
                    holes.push(RunHole { run, why });
                }
            }
        }
    }
    holes
}

/// End run `id` of `project` by its entries alone, [Recovered](CallOwned::Recovered) then
/// [Closed](CallOwned::Closed): a run whose record the file doesn't hold, or one whose recovery failed, keeps what the
/// file holds of it as it is.
pub(crate) fn end_by_entries(project: &ProjectInner, id: RunId) -> Result<(), StoreError> {
    project.call(CallOwned::Recovered(RunOnly { run: id }))?;
    project.call(CallOwned::Closed(RunOnly { run: id })).map(drop)
}

/// Reopen run `id` of `project`, closed, to write on with `options`, its chunks' verdicts kept in `verdicts`, see the
/// [module docs](self). Refused while a writer writes it ([RunRefused::Writing]).
pub(crate) fn reopen(
    project: &Arc<ProjectInner>,
    id: RunId,
    options: RunOptions,
    verdicts: Arc<VerdictTable>,
) -> Result<Arc<Shared>, StoreError> {
    match project.run(id) {
        None => return Err(StoreError::Runs(RunRefused::NotFound { run: id })),
        Some(r) if !r.is_closed() => return Err(StoreError::Runs(RunRefused::Writing { run: id })),
        Some(_) => {}
    }
    let options = RunOptions { nonce: id.nonce, ..options };
    let taken = take(project, id, options, verdicts, Retake::Reopen)?;
    let Taken { shared, reader, tracks, ends, mut streams } = taken.ok_or(StoreError::Runs(RunRefused::Unreadable { run: id }))?;
    let home = shared.core().project.home().clone();
    for def in &tracks {
        let track = track_def_id(def);
        let number = def.number.get();
        match def.kind {
            TrackKindOwned::Events(kind) => {
                let state = def.repeat.state().is_some();
                let read = reader.streams.get(&track);
                // a stream file of its own, its chain taken again; or pieces of its own, in memory or a folder
                let (stream, folder) = by_place(streams.remove(&track));
                let pieces = own_again(&shared, def, read, (folder, ends.next_item(track).unwrap_or(0)))?;
                let place = match (&stream, &pieces) {
                    (Some((_, path)), _) => Some(PieceHome::File(path.clone())),
                    (_, Some(own)) => Some(own.home.clone()),
                    (None, None) => None,
                };
                let mut sealed = match read.zip(place) {
                    Some((chain, place)) => sealed_list(&shared, (chain, track), (&place, track.0))?,
                    None => sealed_list(&shared, (&reader.events, track), (&home, crate::write::EVENTS_CHAIN))?,
                };
                // a state track's puts are counted as they are read, by no number of their own
                if let Some(next) = ends.next_item(track) {
                    sealed.pass_lost(next);
                }
                let rules = TrackRules {
                    window: shared.options.window,
                    ordered: !shared.unordered && !state,
                    puts: state,
                    logs: stream.is_none() && pieces.is_none(),
                    gone: match &pieces {
                        Some(own) => Some(own.home.gone()),
                        None => stream.is_some().then(Arc::default),
                    },
                };
                let own_stream = stream.is_some() || pieces.is_some();
                let (next_item, final_last) = (sealed.items(), sealed.last_tick());
                let live = shared.live.add_track_sealed(def.clone(), kind, track, clock_key(&shared, def), rules, sealed);
                let out = if let Some((mut chain, path)) = stream {
                    chain.sync(&shared.core().describe)?;
                    chain.go_on_at(next_item)?;
                    EventsOut::Own(Box::new(OwnEvents::new(chain, own_fields(&shared, def), PieceHome::File(path), None)))
                } else if let Some(own) = pieces {
                    EventsOut::Own(Box::new(OwnEvents::new(own.chain, own_fields(&shared, def), own.home, Some(own.pieces))))
                } else {
                    let sends = if state { Sends::State } else { events_sends(&shared, def) };
                    EventsOut::Shared(Box::new(shared.core().project.retake_track(def, sends, next_item)?))
                };
                let mut t = events_track(&shared, def, live, out, next_item);
                t.final_last = final_last;
                if state && let Some(part) = reader.events.state_part(track)? {
                    t.final_last = part.extent().map(|(_, last)| last).max(final_last);
                    t.open_gap = project.run(id).and_then(|r| r.open_gaps.get(&track).map(|from| from.0));
                    // a writer stopped between a write and the entry ending the gap there
                    if let Some(at) = t.open_gap.and_then(|from| part.first_from(from)) {
                        t.end_open_gap(&shared, at)?;
                    }
                }
                // a run closed by its entries alone has items in its log that no chunk holds
                if !state
                    && !own_stream
                    && let Some((_, items)) = reader.events.unsealed(track)
                {
                    take_open(&t.live, &items)?;
                }
                if let Some(log) = shared.log_at()
                    && !state
                {
                    t.live.log_from_start(&log)?;
                }
                shared.park(number, Parked::Events(Box::new(t)));
            }
            // TODO(CORE-175): a grid of a reopened run takes no more time steps
            TrackKindOwned::Series(ref s) if !s.axes.is_empty() => {}
            TrackKindOwned::Series(_) => {
                let last = ends.last_stretch(track);
                let next = last.map_or(0, |l| l.end_item.get());
                let place = series_place(&shared, def, (reader.streams.get(&track), streams.remove(&track)), next)?;
                shared.park(number, Parked::Series(SeriesTrack::reopened(&shared, def, last, place)?));
            }
            TrackKindOwned::Levels(_) => {
                let next = ends.next_item(track).unwrap_or(0);
                let stream = reader.streams.get(&track);
                let end = stream.unwrap_or(&reader.events).levels_ticks(track)?.map(|t| t.end().0);
                let place = bank_place(&shared, def, (stream, streams.remove(&track)), next)?;
                shared.park(number, Parked::Bank(crate::bank::BankTrack::reopened(&shared, def, (next, end), place)?));
            }
            // a kind a run writer doesn't write: nothing to write on
            TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => {}
        }
    }
    Ok(shared)
}

/// Where the chunks of series `def` of the run taken up again go on, its next sample `next`: its stream file, whose writer
/// taken again is `chain`, the pieces it has to itself in memory, or the project's chain.
fn series_place(
    shared: &Shared,
    def: &TrackDefOwned,
    (stream, again): (Option<&crate::ChainReader<ProjectPieces>>, Option<StreamAgain>),
    next: u64,
) -> Result<Retaken, StoreError> {
    let (file, folder) = by_place(again);
    if let Some(chain) = stream_again(shared, file, next)? {
        return Ok(Retaken::Own(Box::new(chain)));
    }
    if let Some(own) = own_again(shared, def, stream, (folder, next))? {
        return Ok(Retaken::Pieces(Box::new((own.chain, own.pieces))));
    }
    let sends = Sends::Series { summaries: def_summaries(def) };
    Ok(Retaken::Out(Box::new(shared.core().project.retake_track(def, sends, next)?)))
}

/// Where the chunks of bank `def` of the run taken up again go on, as [series_place] says it, its next change `next`.
fn bank_place(
    shared: &Shared,
    def: &TrackDefOwned,
    (stream, again): (Option<&crate::ChainReader<ProjectPieces>>, Option<StreamAgain>),
    next: u64,
) -> Result<crate::bank::Retaken, StoreError> {
    use crate::bank::{Pieces, Retaken};
    let (file, folder) = by_place(again);
    if let Some(chain) = stream_again(shared, file, next)? {
        return Ok(Retaken::Own(Box::new(chain)));
    }
    if let Some(own) = own_again(shared, def, stream, (folder, next))? {
        return Ok(Retaken::Pieces(Box::new(Pieces::new(own.chain, own.pieces))));
    }
    Ok(Retaken::Shared(Box::new(shared.core().project.retake_track(def, Sends::Levels, next)?)))
}

/// The writer `chain` of a stream file of the run taken up again, to go on at item `next`; None for a track without one.
fn stream_again(shared: &Shared, file: Option<(Chain, PathBuf)>, next: u64) -> Result<Option<Chain>, StoreError> {
    let Some((mut chain, _)) = file else { return Ok(None) };
    chain.sync(&shared.core().describe)?;
    chain.go_on_at(next)?;
    Ok(Some(chain))
}

/// What the item tree of events track `def` with a chain of its own keeps; None for a track without one.
fn own_fields(shared: &Shared, def: &TrackDefOwned) -> Option<ww_tape_summary::EventFields> {
    if let Sends::Events(fields) = events_sends(shared, def) {
        Some(fields)
    } else {
        None
    }
}

/// The chain of its own of a track of a run taken up again, its pieces in memory or a folder.
pub(super) struct OwnAgain {
    pub chain: Chain,
    pub pieces: PiecesWriter,
    pub home: PieceHome,
}

/// The chain of its own of track `def` of run `shared`, taken up again: that in `folder` when given, its next item beside it, or
/// the one of a memory project; None for a track in the shared chain or a stream file. `read` is a reader of it, which has the
/// track's number there. One in memory whose last piece went by the project's bound is let
/// go: the track goes on in the shared chain, where nothing of it is held before.
fn own_again(
    shared: &Shared,
    def: &TrackDefOwned,
    read: Option<&crate::ChainReader<ProjectPieces>>,
    (folder, next): (Option<(Chain, PathBuf)>, u64),
) -> Result<Option<OwnAgain>, StoreError> {
    if let Some((folder, read)) = folder.zip(read) {
        return folder_again::take_up(shared, def, read, folder, next).map(Some);
    }
    let project = Arc::clone(shared.core().project.project());
    let key = (shared.id, track_def_id(def).0);
    let again = {
        let Some(mut ring) = project.ring() else { return Ok(None) };
        let Some(chain) = ring.own_mut().get_mut(key) else {
            return Ok(None);
        };
        let again = chain.reopened(&shared.live);
        if again.is_none() {
            ring.own_mut().moved(key);
        }
        again
    };
    let Some((PieceHome::Memory(memory), told, first)) = again else {
        return Ok(None);
    };
    let read = read.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: TrackId(key.1) }))?;
    project.take_rules(key);
    let bytes = told.piece_bytes();
    let scope = (Scope::Pieces(def.number.get()), number_in(read, TrackId(key.1))?, shared.producer());
    let mut chain = Chain::resume_memory(memory.tapes.behind_holes()?, scope, key, &shared.options, bytes)?;
    chain.set_piece_bytes(bytes);
    {
        let mut core = shared.core();
        core.describe.in_pieces(def.number.get());
        chain.sync(&core.describe)?;
    }
    let pieces = PiecesWriter::new(project, key, told, bytes).going_on(first);
    Ok(Some(OwnAgain { chain, pieces, home: PieceHome::Memory(memory) }))
}

/// Take run `id` of `project` again for `how` with `options`: its writer, with no track parked yet. None for a run
/// whose record the file does not hold.
fn take(
    project: &Arc<ProjectInner>,
    id: RunId,
    options: RunOptions,
    verdicts: Arc<VerdictTable>,
    how: Retake,
) -> Result<Option<Taken>, StoreError> {
    let cache = crate::live::ChunkCache::process();
    let mut reader = match (project.path(), project.ring()) {
        (Some(path), _) => RunReader::open_project(path, id, ReadMode::Prefix, (&project.open_files(), &cache), &verdicts, true)?,
        (None, Some(ring)) => {
            let (tapes, own) = (ring.tapes.clone(), ring.own().pieces_of(id));
            drop(ring);
            RunReader::open_memory(tapes, id, ReadMode::Prefix, (&project.open_files(), &cache), &verdicts)?.with_memory(own, &cache)
        }
        (None, None) => return Err(StoreError::Runs(RunRefused::NotFound { run: id })),
    };
    // what a keep rule let go of is no data of the run, also where its bytes are still in a file
    if let Some(state) = project.run(id) {
        reader.set_rule_holes(&state);
        reader.leave_out_gone()?;
    }
    if how == Retake::Recover {
        super::lost_in_memory::say_lost(project, id, &mut reader)?;
    }
    // a recovery leaves a stream file that doesn't read as a hole; a reopen would write on past it
    if how == Retake::Reopen && !reader.failed.is_empty() {
        // a person ends it by taking one of the two away: told which track
        let two = reader
            .failed
            .iter()
            .position(|(_, e)| matches!(e, StoreError::Refused(crate::error::Refused::TwoPlaces { .. })));
        let why = two.map(|i| reader.failed.swap_remove(i).1);
        return Err(why.unwrap_or(StoreError::Runs(RunRefused::Unreadable { run: id })));
    }
    // items more than a reader keeps, in the log alone: a writer would give their numbers to others
    if how == Retake::Reopen
        && let Some(lost) = reader.events.log().lost().next()
    {
        return Err(StoreError::Runs(RunRefused::LoggedItemsLost { run: id, lost }));
    }
    let d = reader.events.described();
    let Some(record) = d.run.clone() else {
        return Ok(None);
    };
    // under the numbers a reader of the closed run lists them, in that order: those of the project file
    let whole = crate::parts::described_of(&reader)?;
    let mut producer = Vec::new();
    for t in producer_tracks(&whole) {
        let n = t.clock.get();
        let clock = whole.clocks.get(&n).ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: n }))?;
        producer.push((t, clock.clone()));
    }
    let ends = match how {
        Retake::Reopen => Ends::of(project, (id, &reader), producer.iter().map(|(t, _)| t))?,
        Retake::Recover => Ends::default(),
    };
    let chains = match how {
        Retake::Reopen => resume_streams(project, (id, &reader, &ends), (&options, &record.producer.id), &producer)?,
        Retake::Recover => BTreeMap::new(),
    };
    let bundles = (how == Retake::Reopen && options.embed_bundles).then_some(options.bundles.as_slice());
    let mut resumed = DescribeState::resumed(&record, id, d, &producer, bundles)?;
    let log = options.live_log.is_some().then(|| resumed.describe.add_live_log()).transpose()?;
    let items = resumed.describe.whole_items(Scope::Shared)?;
    let reopened = (how == Retake::Reopen).then_some(CallOwned::Reopened(RunOnly { run: id }));
    let live = LiveRun::new(id, verdicts, project.memory_bound().is_some(), crate::live::Shows::of(options.kept_back));
    let summary_blocks = crate::write::summary_blocks(options.summary_block_bytes, project.memory_bound());
    let mut p = ProjectRun::resume(
        Arc::clone(project),
        (id, summary_blocks, &live),
        (reopened, resumed.describe.bundle_defs(), ends.is_whole),
        &items,
    )?;
    p.opened_with(d.clocks.values().cloned().collect());
    name_tracks(project, id, &resumed.tracks)?;
    for (i, clock) in resumed.clocks.iter().enumerate() {
        let number = u32::try_from(i + 1).expect("clock numbers fit u32");
        p.add_clock(&crate::describe::clock_to_tape(number, clock))?;
    }
    for map in &resumed.held_maps {
        p.add_map(map)?;
    }
    // the tracks an older build wrote stay on the clocks it shared among the runs, which are written as they are
    for t in d.tracks.values() {
        let Some(clock) = d.shared_clock(t.clock.get()) else { continue };
        let number = if d.is_log_track(t.number.get()) {
            crate::livelog::LIVE_LOG_TRACK
        } else {
            t.number.get()
        };
        p.keep_clock(number, &crate::describe::clock_to_tape(t.clock.get(), clock))?;
    }
    if let Some((clock, track)) = &log {
        p.add_live_log((clock, track))?;
    }
    p.with_streams_defined(reader.numbers.keys().copied());
    if how == Retake::Reopen {
        // before any track of the new session: a run of an older build lists those it had first
        let of_streams: BTreeSet<TrackId> = reader.streams.keys().copied().collect();
        p.define_streams(&resumed.describe.tracks_of(of_streams.iter())?)?;
    }
    let unordered = d.notes.iter().any(|n| matches!(n, StoreNote::Backfill { .. }));
    let ids = resumed.tracks.iter().map(|t| (track_def_id(t).0, t.number.get())).collect();
    // the stream files of the tracks taken again: one whose track's definition was lost holds no item and is made
    // anew when the track is added again
    let streams = resumed
        .tracks
        .iter()
        .filter(|t| d.manifest.contains_key(&ChainRef::Stream(track_def_id(t))))
        .count();
    let own_chains = u32::try_from(streams).expect("stream files fit u32");
    let core = Core {
        describe: resumed.describe,
        clocks: resumed.clocks.clone(),
        maps: resumed.maps,
        ids,
        own_chains,
        // a run taken again reopens no input: it keeps the lineage written before
        inputs: Vec::new(),
        lineage: None,
        adding_lineage: false,
        targets: Vec::new(),
        project: p,
    };
    let shared = Shared::into_arc(Shared::new(id, options, record, unordered, core, live));
    Ok(Some(Taken { shared, reader, tracks: resumed.tracks, ends, streams: chains }))
}

/// The writers of the stream files of run `id`, read as `reader`, one for each of its `tracks` that has one. Nothing is
/// written to them. Refused where a writer waits for the number of its track's next item and `ends` has no proof of it.
fn resume_streams(
    project: &ProjectInner,
    (id, reader, ends): (RunId, &RunReader, &Ends),
    (options, producer): (&RunOptions, &str),
    tracks: &[(TrackDefOwned, eventfull_time::Clock)],
) -> Result<BTreeMap<TrackId, StreamAgain>, StoreError> {
    let Some(files) = project.files_dir() else {
        return Ok(BTreeMap::new());
    };
    let mut streams = BTreeMap::new();
    for (def, _) in tracks {
        let track = track_def_id(def);
        let Some(read) = reader.streams.get(&track) else { continue };
        let place = StreamPlace::of(read.sources(), crate::layout::stream_file(&files, id, track));
        let scope = (Scope::Stream(def.number.get()), number_in(read, track)?, producer);
        let chain = resume_stream(project, &place, scope, (id, track.0), options)?;
        if chain.is_unproven() {
            ends.prove(id, track)?;
        }
        streams.insert(track, (chain, place));
    }
    Ok(streams)
}

/// The writer of the chain at `place`, that of track and run `key`, named and numbered as `of` says; nothing is written.
fn resume_stream(
    project: &ProjectInner,
    place: &StreamPlace,
    of: (Scope, ww_tape::TrackNum, &str),
    key: (RunId, u64),
    options: &RunOptions,
) -> Result<Chain, StoreError> {
    match place {
        StreamPlace::File(path) => Chain::resume_stream((path, project.marks()), of, key.0, key.1, options),
        StreamPlace::Folder(dir) => folder_again::resume((dir, &project.deleter, project.marks()), of, key, options),
    }
}

/// Name in a [TracksAdded](CallOwned::TracksAdded) entry each track of `tracks` that run `id` of `project` lacks: one
/// defined before a kill cut its entry, in the project file or a stream file, so a put over it is not refused.
fn name_tracks(project: &ProjectInner, id: RunId, tracks: &[TrackDefOwned]) -> Result<(), StoreError> {
    let Some(run) = project.run(id) else {
        return Ok(());
    };
    let unnamed: Vec<TrackId> = tracks.iter().map(track_def_id).filter(|t| !run.tracks.contains(t)).collect();
    if !unnamed.is_empty() {
        project.call(CallOwned::TracksAdded(TracksOwned { run: id, tracks: unnamed }))?;
    }
    Ok(())
}

/// How events track `def` of the run of `shared` sends its chunks.
fn events_sends(shared: &Shared, def: &TrackDefOwned) -> Sends {
    match def.kind {
        TrackKindOwned::Events(kind) if !shared.unordered => Sends::Events(EventFields {
            flags: kind.flags,
            latest_end: kind.ends == eventfull_core::Ends::Spans,
        }),
        _ => Sends::Unordered,
    }
}

/// The key of the clock events track `def` of the run of `shared` is on.
fn clock_key(shared: &Shared, def: &TrackDefOwned) -> Option<eventfull_core::ClockKey> {
    let core = shared.core();
    (def.clock.get() as usize)
        .checked_sub(1)
        .and_then(|i| core.clocks.get(i))
        .map(eventfull_time::Clock::key)
}

/// The writer of events track `def` taken again, its next item `next_item`, readers in this process reading it
/// through `live`, its chunks sent through `out`.
fn events_track(shared: &Shared, def: &TrackDefOwned, live: Arc<crate::live::LiveTrack>, out: EventsOut, next_item: u64) -> EventTrack {
    let TrackKindOwned::Events(kind) = def.kind else {
        unreachable!("called for events tracks only")
    };
    EventTrack {
        id: track_def_id(def).0,
        number: def.number.get(),
        kind,
        stored: StoredValues::of(def),
        def: def.clone(),
        next_item,
        window: shared.options.window,
        final_last: None,
        gap: None,
        open_gap: None,
        live,
        backfill: None,
        unordered: shared.unordered,
        state: def.repeat.state().is_some(),
        out,
        // the items before `next_item` are in the files alone
        noted: (next_item == 0).then(crate::run_ends::NotedEvents::default),
    }
}

/// The chunks of events track `track` that chain `reader` holds, as the run's live reads list them: in pieces kept at
/// `home`, of the chain numbered `number` (the shared chain's, or the stream file's track id).
fn sealed_list<P: crate::PieceSources>(
    shared: &Shared,
    (reader, track): (&crate::ChainReader<P>, TrackId),
    (home, number): (&PieceHome, u64),
) -> Result<ChunkList, StoreError> {
    let mut list = ChunkList::new(shared.live.verdicts().track(shared.id, track));
    let mut piece: Option<(usize, Arc<PieceLoc>)> = None;
    for c in reader.chunks(track)? {
        let loc = match &piece {
            Some((i, loc)) if *i == c.piece => Arc::clone(loc),
            _ => {
                let seq = reader
                    .piece_info(c.piece)
                    .and_then(|p| p.head_read()?.head.as_ref())
                    .map_or(0, |(h, _)| h.ident.seq);
                let loc = Arc::new(PieceLoc { run: shared.id, chain: number, home: home.clone(), seq });
                piece = Some((c.piece, Arc::clone(&loc)));
                loc
            }
        };
        list.push(
            ChunkLoc {
                piece: loc,
                offset: c.offset,
                unit: ww_tape::UnitHash::NONE,
                len: c.len,
                first_item: c.first_item,
                count: c.count,
                first_tick: c.first_tick,
                last_tick: c.last_tick,
                latest_end: c.latest_end,
                range: c.range,
                relation_break: c.relation_break,
                values: None,
            },
            None,
        );
    }
    let front = reader.dropped(track)?.map(|d| (d.items.end, d.last_tick_dropped));
    list.taken_up(front, reader.holes_with_ticks(track)?);
    Ok(list)
}

/// The last stretch of series `track`'s samples in `chain`: its grid and where it ends; None when it has no sample.
pub(super) fn series_last<P: crate::PieceSources>(
    chain: &crate::ChainReader<P>,
    track: TrackId,
) -> Result<Option<ww_tape::series::SeriesStretch>, StoreError> {
    match chain.series_timeline(track) {
        Ok((timeline, _)) => Ok(timeline.stretches().last().copied()),
        // a series with no chunk: no grid yet
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The number track `track` has in its stream file, read as `chain`; its run may number it otherwise.
fn number_in<P: crate::PieceSources>(chain: &crate::ChainReader<P>, track: TrackId) -> Result<ww_tape::TrackNum, StoreError> {
    let def = chain.described().track_by_id(track);
    Ok(def.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?.number)
}

/// Close each stream file of the run `reader` reads that its writer left open: its sealed chunks stay, its open
/// samples or items are lost.
fn close_streams(project: &ProjectInner, reader: &RunReader, shared: &Shared) -> Vec<StoreError> {
    let Some(files) = project.files_dir() else {
        return Vec::new();
    };
    let mut holes = Vec::new();
    for (track, chain) in &reader.streams {
        // one closed may hold pieces let go of as the writer stopped
        if matches!(chain.end(), ChainEnd::Closed { .. }) && chain.pieces_let_go(*track).is_empty() {
            continue;
        }
        let Ok(number) = number_in(chain, *track) else {
            continue;
        };
        let place = StreamPlace::of(chain.sources(), crate::layout::stream_file(&files, shared.id, *track));
        let of = (Scope::Stream(number.get()), number, shared.producer());
        let resumed = resume_stream(project, &place, of, (shared.id, track.0), &shared.options);
        let closed = resumed.and_then(|resumed| match place {
            StreamPlace::File(_) => resumed.close(CloseReason::Closed).map(drop),
            StreamPlace::Folder(dir) => folder_again::close(project, resumed, (chain, *track), dir),
        });
        if let Err(why) = closed {
            holes.push(why);
        }
    }
    holes
}

/// The tracks of the producer among those `d` holds: the store's own (live log, lineage) left out.
pub(crate) fn producer_tracks(d: &Described) -> Vec<TrackDefOwned> {
    let log = store_key(crate::livelog::LIVE_LOG_NAME);
    d.tracks
        .values()
        .filter(|t| t.key != log && !crate::input::is_lineage_key(&t.key))
        .cloned()
        .collect()
}

/// The options of a recovery's writer in `project`: the project's actor and wall clock, no live log and no lineage of
/// its own.
fn recovery_options(project: &ProjectInner, id: RunId) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.nonce = id.nonce;
    o.live_log = None;
    o.lineage = None;
    o.embed_bundles = false;
    o.actor = project.options.actor;
    o.wall = project.options.wall.clone();
    o
}
