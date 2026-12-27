//! [RemoteStoreChain]: a chain of another PC as a store follows it.

use std::io;
use std::path::Path;
use std::sync::Arc;

use ww_tape::PieceTapes;
use ww_tape_fs::follow::ChainFiles;
use ww_tape_remote::{Reading, RemoteChain, RemoteWake};

use crate::Shown;
use crate::error::again;
use crate::file::RemoteStoreFile;

/// A [RemoteChain] whose files read as the thread that reads them does.
pub(crate) struct RemoteStoreChain {
    files: Arc<Shown>,
    chain: RemoteChain,
}

impl RemoteStoreChain {
    /// The chain at `path` of `files`. Nothing needs to be there yet.
    pub(crate) fn new(files: &Arc<Shown>, path: &Path, tapes: PieceTapes) -> io::Result<Self> {
        let name = files.name_of(path)?;
        let chain = RemoteChain::new(&files.folder, &name, tapes, Reading::Wait(files.wait));
        Ok(Self { files: Arc::clone(files), chain })
    }
}

impl ChainFiles for RemoteStoreChain {
    type File = RemoteStoreFile;
    type Wake = RemoteWake;

    fn tapes(&self) -> PieceTapes {
        self.chain.tapes()
    }

    fn pieces(&self) -> io::Result<Vec<u64>> {
        self.chain.pieces()
    }

    fn open(&mut self, piece: u64) -> io::Result<RemoteStoreFile> {
        let file = self.chain.open(piece).map_err(|e| again(e, &self.files.root))?;
        let path = self.files.path_of(file.name());
        Ok(RemoteStoreFile::new(&self.files, &path, file))
    }

    fn wake(&self) -> RemoteWake {
        self.chain.wake()
    }
}
