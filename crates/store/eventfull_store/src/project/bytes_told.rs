//! What a compact of named runs would free, told beforehand (CORE-262).
//!
//! The runs, their attachments and the refusals come from the same code as the compact's ([super::compact]). The bytes come
//! from the lengths of the runs' stream files and from the project file's index: no block of data is read.
//!
//! The bytes of the project file are a lower bound. The copy also lets go of what no index row names one by one: the runs'
//! definitions in blocks shared with others, the rows and older indexes of the runs' blocks, slots put again, and what the old
//! pieces it joins repeat ([super::old_cuts]). What the copy writes anew is taken off: its entries, the slots they change, and
//! the index of a last piece that has none yet.

use std::collections::BTreeSet;

use eventfull_core::{Actor, CallOwned, KeptClock, ProjectModel, RunId};
use shrink_wrap::prelude::*;

use super::attachments::Parts;
use super::compact::{Asked, Placed, owners_of, stream_bytes};
use super::runs_to_remove::Which;
use super::{Home, ProjectInner};
use crate::error::{Refused, StoreError};
use crate::read::project_index::index_at;
use crate::sources::{OpenFiles, PieceFiles, PieceSources as _};

/// Bytes around the key and the value of a slot's put, at most: a block for it alone.
const PUT_AROUND_BYTES: u64 = 96;

/// Bytes of the rows that list an entry's block in the indexes of the copy, at most.
const ENTRY_ROWS_BYTES: u64 = 2 * ww_tape::index::ENTRY_LEN as u64 + 256;

/// Bytes a copy ends with whatever it holds, at most: the close, its summary, the tail and the head of what is appended.
const ENDS_BYTES: u64 = 4 << 10;

/// What a compact would remove and free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BytesTold {
    pub runs: Vec<RunId>,
    pub kept: Vec<RunId>,
    pub attachments: Vec<eventfull_core::BlobRef>,
    /// Bytes the project file loses, at least
    pub project_bytes_min: u64,
    /// Bytes of the runs' stream files
    pub stream_bytes: u64,
}

impl ProjectInner {
    /// What [Self::compact] with `which` and `check` would free, the project file read through `files`; refused as it is,
    /// but for a state that is not whole and for logged items no read shows: those take a read of the whole file.
    pub(crate) fn bytes_of_compact(
        &self,
        which: &Which,
        files: &std::sync::Arc<OpenFiles>,
        check: impl FnOnce(&[RunId]) -> Result<Vec<KeptClock>, StoreError>,
    ) -> Result<BytesTold, StoreError> {
        let Home::File(path) = &self.home else {
            return Err(StoreError::Refused(Refused::InMemory { what: "a compact" }));
        };
        if self.tracks.is_none() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.hold_history()?;
        drop(self.mux()?);
        let going = match self.going(which, check)? {
            Asked::Nothing { kept } => {
                return Ok(BytesTold {
                    runs: Vec::new(),
                    kept,
                    attachments: Vec::new(),
                    project_bytes_min: 0,
                    stream_bytes: 0,
                });
            }
            Asked::Go(going) => going,
        };
        let runs = &going.to.runs;
        let (model, opened) = self.compact_asked(&going.calls)?;
        let (model, written) = self.bytes_written(model, opened, going.calls)?;
        let freed = match index_at(path, files, self.grows()) {
            Some(index) => {
                let file = PieceFiles::pinned(path.clone(), std::sync::Arc::clone(files))?.open(0)?;
                let mut parts = Parts::default();
                for (track, item, bytes) in index.chunks_of(&file, &parts.tracks())? {
                    parts.add(track, item, bytes);
                }
                let owners = owners_of(runs).collect();
                let of_runs = index.bytes_of(&file, &owners)?;
                let freed = of_runs.saturating_add(parts.unnamed_bytes(model.state.blobs.values()));
                freed.saturating_sub(index.index_lacking(&file, &owners, &self.options.index)?)
            }
            // nothing is known of its blocks: no bytes are promised
            None => 0,
        };
        let stream_bytes = self.files_dir().map_or(Ok(0), |dir| stream_bytes(&dir, runs))?;
        let project_bytes_min = freed.saturating_sub(written);
        Ok(BytesTold {
            runs: going.to.runs,
            kept: going.to.kept,
            attachments: going.attachments,
            project_bytes_min,
            stream_bytes,
        })
    }

    /// `model` with `calls` made, and the bytes their entries and the slots they change take at most, the open's entry with
    /// them unless it is written (`opened`).
    fn bytes_written(
        &self,
        mut model: ProjectModel,
        opened: bool,
        calls: Vec<(CallOwned, Actor)>,
    ) -> Result<(ProjectModel, u64), StoreError> {
        let Some(tracks) = self.tracks else {
            return Err(StoreError::Refused(Refused::ReadOnly));
        };
        let mut bytes = ENDS_BYTES;
        // the entries of runs take as much on any track
        let calls = self
            .with_opened(!opened, calls)
            .into_iter()
            .map(|(call, actor)| Placed { call, actor, track: tracks.project });
        let (blocks, made) = self.compact_entries(&mut model, tracks, calls.collect())?;
        for block in blocks {
            bytes = bytes.saturating_add(block.len() as u64).saturating_add(ENTRY_ROWS_BYTES);
        }
        let slots: BTreeSet<_> = made.iter().flat_map(|at| model.changed_slots(*at)).collect();
        for key in slots {
            let value = model.slot(key).map(|s| s.to_ww_bytes_owned()).transpose().map_err(StoreError::Encode)?;
            let key = key.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            bytes = bytes
                .saturating_add((key.len() + value.map_or(0, |v| v.len())) as u64)
                .saturating_add(PUT_AROUND_BYTES);
        }
        Ok((model, bytes))
    }
}
