//! A track's folder of piece files taken again by a writer (CORE-277): the drops that a stop cut short are finished first, then
//! the chain is written on, its pieces counted for the track's keep rules as before.
//!
//! Nothing is decided anew: a piece is deleted where an entry names every item it holds, and for no other reason. The project file
//! is synced before, as the entry may be younger than what the disk holds.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::{BlockKind, CloseReason, ResumeError, TrackDefOwned, TrackKindOwned, WriteError};

use super::ProjectInner;
use super::own_chains::{Items, OwnAsk, OwnKey};
use super::piece_deleter::Job;
use super::resume::OwnAgain;
use crate::chain::Chain;
use crate::describe::{Scope, track_def_id};
use crate::error::StoreError;
use crate::live::{FolderPieces, PieceHome};
use crate::pieces_writer::PiecesWriter;
use crate::sources::{PieceSources, ProjectPieces};
use crate::write::{RunOptions, Shared};

/// The pieces that a delete left, and why.
type Left = Option<(Vec<u64>, StoreError)>;

/// The reader of a track's chain.
type Read = crate::ChainReader<ProjectPieces>;

/// The writer of the chain in folder `dir`, which its run numbers and names as `of` says. Nothing is written.
///
/// A piece that is missing where neither an entry nor the chain names it, as a person removed its file, stops no writer: the chain
/// goes on behind it, and what lies before stays as it is.
///
/// The pieces that wait to be deleted there are taken back from `deleter` first: none goes while the chain is read, and the caller
/// finds them again ([finish_drops]).
pub(super) fn resume(
    (dir, deleter, marks): (&Path, &super::piece_deleter::Deleter, crate::marks::Marks),
    of: (Scope, ww_tape::TrackNum, &str),
    key: OwnKey,
    options: &RunOptions,
) -> Result<Chain, StoreError> {
    deleter.take_back(dir);
    crate::held_pieces::remove_parts(dir)?;
    let piece_bytes = super::own_files::piece_bytes(options);
    let mut from = 0;
    loop {
        match Chain::resume_folder((dir, from, marks), of, key, options, piece_bytes) {
            Err(StoreError::Write(WriteError::Resume(ResumeError::Gap { to, .. }))) if to > from => from = to,
            resumed => return resumed,
        }
    }
}

/// Delete the pieces of `chain`, read as `read`, that an entry of `project` let go of and a stop left, once the chain names them.
fn finish_drops(project: &ProjectInner, chain: &mut Chain, read: &Read, track: TrackId) -> Result<Left, StoreError> {
    let gone = read.pieces_let_go(track);
    if gone.is_empty() && !chain.has_left() {
        return Ok(None);
    }
    project.mux()?.sync().map_err(StoreError::Mux)?;
    chain.remove(&gone)
}

/// Close `chain`, resumed from folder `dir` of track `track`, whose run is recovered.
pub(super) fn close(project: &ProjectInner, mut chain: Chain, (read, track): (&Read, TrackId), dir: PathBuf) -> Result<(), StoreError> {
    let left = finish_drops(project, &mut chain, read, track)?;
    chain.close(CloseReason::Closed)?;
    match left {
        Some((seqs, _)) => project.deleter.give(Job::of_closed(dir, seqs, std::sync::Weak::new())),
        None => Ok(()),
    }
}

/// The chain of its own of track `def` of run `shared` taken up again: `chain`, resumed from folder `dir` and read as `read`, its
/// next item `next`.
pub(super) fn take_up(
    shared: &Shared,
    def: &TrackDefOwned,
    read: &Read,
    (mut chain, dir): (Chain, PathBuf),
    next: u64,
) -> Result<OwnAgain, StoreError> {
    let track = track_def_id(def);
    let key = (shared.id, track.0);
    let (project, clock, late_of) = shared.of_own_chain(def);
    let left = finish_drops(&project, &mut chain, read, track)?;
    let folder = FolderPieces::new(Arc::clone(project.through()), dir.clone(), shared.marks());
    let home = PieceHome::Folder(folder.with_held(chain.held_pieces()));
    let piece_bytes = super::own_files::piece_bytes(&shared.options);
    let ask = OwnAsk {
        key,
        home: home.clone(),
        piece_bytes: Some(piece_bytes),
        live: &shared.live,
        late_of,
        clock,
        marks: shared.marks(),
    };
    let held = pieces_held(read, def)?;
    let last = held.iter().rfind(|(seq, _)| *seq == chain.seq());
    let first = last.and_then(|(_, items)| items.iter().map(|i| i.starts.0).min());
    let told = project.own_chains().add(ask)?;
    for (seq, items) in &held {
        project.own_chains().taken_up(key, *seq, items)?;
    }
    project.own_chains().taken_up(key, chain.seq(), &[])?;
    project.take_rules_again(key);
    if let Some((seqs, error)) = left {
        told.not_deleted(seqs.iter().copied(), &crate::error::with_causes(&error).into());
        project.deleter.give(Job::of_closed(dir.clone(), seqs, Arc::downgrade(&told)))?;
    }
    let bytes = told.piece_bytes();
    chain.set_piece_bytes(bytes);
    chain.sync(&shared.core().describe)?;
    chain.go_on_at(next)?;
    let pieces = PiecesWriter::new(project, key, told, bytes).in_folder(dir).going_on(first);
    Ok(OwnAgain { chain, pieces, home })
}

/// The pieces there of the chain read as `read`, those let go of left out: by number, with what each chunk of track `def` in it
/// holds.
fn pieces_held(read: &Read, def: &TrackDefOwned) -> Result<Vec<(u64, Vec<Items>)>, StoreError> {
    let track = track_def_id(def);
    let kind = if matches!(def.kind, TrackKindOwned::Levels(_)) {
        BlockKind::Levels
    } else {
        BlockKind::Events
    };
    let gone = read.pieces_let_go(track);
    let all = read.sources().held().into_iter().flatten().map(|i| i as u64).filter(|seq| !gone.contains(seq));
    let mut held: Vec<(u64, Vec<Items>)> = all.map(|seq| (seq, Vec::new())).collect();
    for c in read.chunks(track)? {
        let Ok(at) = held.binary_search_by_key(&(c.piece as u64), |(seq, _)| *seq) else {
            continue;
        };
        if let Some((_, items)) = held.get_mut(at) {
            let last = crate::kinds::last_said(kind, c.last_tick, c.latest_end);
            items.push(Items {
                first: c.first_item,
                end: c.end_item(),
                starts: (c.first_tick, last),
            });
        }
    }
    Ok(held)
}
