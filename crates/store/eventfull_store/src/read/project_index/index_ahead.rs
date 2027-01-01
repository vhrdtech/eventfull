//! The parts of the closed pieces' indexes that an opening from the newest piece needs, read before they are asked for
//! (CORE-247, CORE-248): the heads, the rows over the entries, and the entries of definitions and state.
//!
//! The entries of chunks and summaries are most of an index of many tracks, and lie between those parts. They are left
//! unread until a lane asks. Another PC is asked for the same part of every piece at once, so that the way there and back
//! counts once for all of them. Of the older pieces' definitions that is asked only once the newest piece is known not to hold
//! them all. The indexes of one piece are chained, each naming the one before: a way for each link.
//!
//! Nothing here fails: a part that doesn't read or parse is left to the read that asks for it, which says why.

use std::ops::Range;
use std::sync::Arc;

use ww_tape::index::{HEAD_LEN_PREFIX, IndexBlock, STATE_TRACK_ID};
use ww_tape::{BlockKind, ByteSource as _, IndexPage, PieceInfo, TapeReader};

use crate::kinds::is_chunk;
use crate::sources::PieceFile;

/// Bytes read of an index block before its head says how long that is: the head of some 400 tracks with their rows.
const HEAD_AHEAD_LEN: u64 = 48 << 10;

/// Most index blocks of a piece whose heads are read ahead: a piece of more is read as it is asked for.
const LINKS_MAX: usize = 64;

/// Read ahead what an opening needs of the indexes of every piece of `t`, whose file is `src`, held ([PieceFile::hold]):
/// their heads and rows, and the entries of the newest piece. Nothing of a file of this PC: a way to it costs nothing, and
/// the windows its reads take hold the same bytes.
pub(super) fn read(src: &Arc<PieceFile>, t: &TapeReader<&PieceFile>) {
    if src.is_here() {
        return;
    }
    heads(src, t.pieces());
    entries_of(src, t, t.pieces().len().saturating_sub(1)..t.pieces().len());
}

/// [read] of the entries of the definitions of every piece before the newest, where that one doesn't hold them all.
pub(super) fn older_definitions(src: &Arc<PieceFile>, t: &TapeReader<&PieceFile>) {
    if !src.is_here() {
        entries_of(src, t, 0..t.pieces().len().saturating_sub(1));
    }
}

/// Read ahead the entries an opening reads of the pieces `pieces` of `t`.
fn entries_of(src: &Arc<PieceFile>, t: &TapeReader<&PieceFile>, pieces: Range<usize>) {
    let newest = t.pieces().len().saturating_sub(1);
    let mut entries: Vec<Range<u64>> = Vec::new();
    for (n, info) in t.pieces().iter().enumerate().filter(|(n, _)| pieces.contains(n)) {
        let Ok(pages) = t.piece_pages(n) else { continue };
        let spans = pages.iter().filter(|p| is_read(p, n == newest)).filter_map(IndexPage::span);
        for (at, len) in spans {
            let start = info.start.saturating_add(at);
            let end = start.saturating_add(len);
            match entries.last_mut().filter(|last| last.end == start) {
                // one read takes the pages of a list
                Some(last) => last.end = end,
                None => entries.push(start..end),
            }
        }
    }
    src.read_ahead(entries);
}

/// Whether an opening reads the entries of `page`, a page of the `newest` piece or an older one: of an older one the
/// definitions alone, of the newest the state too and the blocks of records.
fn is_read(page: &IndexPage, newest: bool) -> bool {
    let is_state = page.track_id == STATE_TRACK_ID;
    if newest {
        is_state || !(is_chunk(page.key.kind) || page.key.kind == BlockKind::Summary)
    } else {
        is_state && page.key.state_track == 0
    }
}

/// Read ahead the head and the rows of every index block of the closed pieces `infos`.
fn heads(src: &Arc<PieceFile>, infos: &[PieceInfo]) {
    let final_index = |p: &PieceInfo| p.close.as_ref().and_then(|(close, _)| close.final_index);
    let mut links: Vec<(&PieceInfo, u64)> = infos.iter().filter_map(|p| Some((p, final_index(p)?))).collect();
    let mut rows = Vec::new();
    for _ in 0..LINKS_MAX {
        let first = links.iter().map(|(p, at)| {
            let start = p.start.saturating_add(*at);
            start..start.saturating_add(HEAD_AHEAD_LEN).min(p.end)
        });
        let asked: Vec<Range<u64>> = first.chain(rows.drain(..)).collect();
        if asked.is_empty() {
            return;
        }
        src.read_ahead(asked);
        links = links
            .into_iter()
            .filter_map(|(p, at)| {
                let (before, rest) = link(src, p, at)?;
                rows.extend(rest);
                Some((p, before?))
            })
            .collect();
    }
}

/// Of the index block at `at` of piece `p`, whose first [HEAD_AHEAD_LEN] bytes are read: the one before it, and where its
/// rows lie when they reach past those bytes. None where its head doesn't read.
fn link(src: &PieceFile, p: &PieceInfo, at: u64) -> Option<(Option<u64>, Option<Range<u64>>)> {
    let start = p.start.checked_add(at)?;
    let mut head = vec![0; HEAD_LEN_PREFIX];
    src.read_at(start, &mut head).ok()?;
    let head_len = IndexBlock::head_len(&head).ok()?;
    if start.checked_add(head_len as u64)? > p.end {
        return None;
    }
    head.resize(head_len, 0);
    src.read_at(start, &mut head).ok()?;
    let block = IndexBlock::read_head(&head).ok()?;
    let rows = start.checked_add(head_len as u64)?..start.checked_add(block.entry_offset(0)? as u64)?;
    let is_past = rows.end > start.saturating_add(HEAD_AHEAD_LEN);
    Some((block.prev().filter(|before| *before < at), is_past.then_some(rows)))
}
