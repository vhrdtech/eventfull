//! A track's stream file through a mapping of it: how a packet track is read in place where the system maps files.

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_store::{MapChunk, MapTape, StoreError, StoreFiles};
use ww_tape::times::EventTimes;
use ww_tape_fs::mapped::MapError;

use crate::error::PacketTrackError;

/// A chunk of a mapped stream file, with its items' starts.
pub(crate) type MappedItems = (Box<dyn MapChunk>, Vec<i64>);

/// A stream file mapped, once it exists.
pub(crate) struct Mapping {
    /// What the file is mapped through: the files of the store that holds the run
    pub files: Arc<dyn StoreFiles>,
    pub path: PathBuf,
    /// None until the stream file exists
    tape: Option<Box<dyn MapTape>>,
}

impl Mapping {
    /// The file at `path` of `files`, not looked at yet.
    pub fn new(files: Arc<dyn StoreFiles>, path: PathBuf) -> Self {
        Self { files, path, tape: None }
    }

    /// Map the stream file, or look at it again: a file rewritten in place by a seal of its pieces is mapped anew.
    pub fn map_on(&mut self) -> Result<(), PacketTrackError> {
        let (files, path) = (&self.files, &self.path);
        let Some(mapped) = self.tape.as_mut() else {
            let looked = files.try_exists(path);
            if looked.map_err(|error| StoreError::looking("looking at the packet track's file", path, error))? {
                self.tape = Some(files.map(path)?);
            }
            return Ok(());
        };
        match mapped.refresh() {
            Ok(_) => {}
            Err(MapError::Rewritten { .. }) => self.tape = Some(files.map(path)?),
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// Where the sealed blocks seen so far end; None before the file exists.
    pub fn sealed(&self) -> Option<u64> {
        self.tape.as_ref().map(|t| t.sealed())
    }

    /// The chunk at `offset` and its items' starts, mapping the file on where the store listed the chunk before the mapping
    /// saw it; None while there is no file.
    pub fn chunk_at(&mut self, offset: u64) -> Result<Option<MappedItems>, PacketTrackError> {
        if self.sealed().is_none_or(|sealed| sealed <= offset) {
            self.map_on()?;
        }
        let Some(tape) = &mut self.tape else { return Ok(None) };
        let chunk = tape.chunk_at(offset)?;
        let starts = {
            let times = chunk.chunk()?;
            let times = EventTimes::read(&times).map_err(|source| PacketTrackError::Damaged { path: self.path.clone(), offset, source })?;
            (0..times.len()).map(|i| times.start(i)).collect()
        };
        Ok(Some((chunk, starts)))
    }
}
