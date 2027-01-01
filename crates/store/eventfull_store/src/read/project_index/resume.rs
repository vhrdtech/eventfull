//! Where the blocks lie that an open to write reads of a project file, by its index: what it holds before ww_tape's
//! resume asks for them ([crate::held_open]).

use crate::kinds::is_chunk;
use crate::marks::Marks;
use crate::read::shared_pages::read_entries;
use std::collections::BTreeMap;
use std::ops::Range;

use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{BlockKind, ByteSource, IndexPage, PieceInfo, Slot};

use super::{PieceFound, ProjectIndex};

/// Bytes of a series or levels chunk an open to write reads ahead: its head, about.
const CHUNK_HEAD_BYTES: u32 = 4 << 10;

impl ProjectIndex {
    /// Where the index pages of the state tracks' puts lie in the file, and those of the newest piece's chunks: what
    /// [Self::resume_blocks] reads.
    pub(crate) fn resume_pages(&self) -> Vec<Range<u64>> {
        let mut out = Vec::new();
        for (info, found, newest) in self.found_pieces() {
            let chunks = found.pages.pages.iter().filter(|_| newest);
            let spans = found.pages.puts.iter().chain(chunks).filter_map(IndexPage::span);
            out.extend(spans.map(|(at, len)| {
                let start = info.start.saturating_add(at);
                start..start.saturating_add(len)
            }));
        }
        out
    }

    /// Where the blocks lie in the file `src` that an open to write reads beside [Self::shared_blocks]: every put of a
    /// keyed state track, the newest listed of another, and the last chunk of each track in the newest piece, of a
    /// series its head. The pages that list them are read from `src`; one that doesn't read is left to the read that
    /// needs it.
    pub(crate) fn resume_blocks<S: ByteSource + ?Sized>(&self, src: &S) -> Vec<Range<u64>> {
        let mut out = Vec::new();
        for (info, found, newest) in self.found_pieces() {
            let mut take = |e: &IndexEntry, len: u32| {
                let start = info.start.saturating_add(e.offset);
                out.push(start..start.saturating_add(u64::from(len)));
            };
            found.entries.iter().filter(|e| e.track_id == STATE_TRACK_ID).for_each(|e| take(e, e.len));
            let mut lists: BTreeMap<u32, Vec<&IndexPage>> = BTreeMap::new();
            for page in &found.pages.puts {
                lists.entry(page.key.state_track).or_default().push(page);
            }
            for pages in lists.values() {
                let Some((last, before)) = pages.split_last() else { continue };
                let Ok(puts) = read_entries(src, info, last, Marks::On) else {
                    continue;
                };
                if !puts.last().and_then(IndexEntry::state).is_some_and(|s| matches!(s.slot, Slot::Keyed { .. })) {
                    puts.last().into_iter().for_each(|e| take(e, e.len));
                    continue;
                }
                for e in &puts {
                    take(e, e.len);
                }
                for page in before {
                    read_entries(src, info, page, Marks::On).iter().flatten().for_each(|e| take(e, e.len));
                }
            }
            if !newest {
                continue;
            }
            let mut last: BTreeMap<_, IndexEntry> = BTreeMap::new();
            for page in &found.pages.pages {
                let Ok(entries) = self.pages.read(src, info, page, Marks::On) else {
                    continue;
                };
                for e in entries.iter().filter(|e| is_chunk(e.kind) && !e.repeat) {
                    let of_track = last.entry((e.track_id, e.track(), e.tile)).or_insert(*e);
                    if of_track.offset < e.offset {
                        *of_track = *e;
                    }
                }
            }
            for e in last.values() {
                take(
                    e,
                    if matches!(e.kind, BlockKind::Series | BlockKind::Levels) {
                        e.len.min(CHUNK_HEAD_BYTES)
                    } else {
                        e.len
                    },
                );
            }
        }
        out
    }

    /// The pieces that read, each with what was found in it and whether it is the file's newest.
    fn found_pieces(&self) -> impl Iterator<Item = (&PieceInfo, &PieceFound, bool)> {
        let newest = self.pieces.len().saturating_sub(1);
        let pieces = self.infos.iter().zip(&self.pieces).enumerate();
        pieces.filter_map(move |(i, (info, f))| {
            let info: &PieceInfo = info;
            Some((info, &f.as_ref()?.found, i == newest))
        })
    }
}
