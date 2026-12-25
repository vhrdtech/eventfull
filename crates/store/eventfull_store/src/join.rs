//! [Store::join_pieces] (CORE-197): a project kept as a folder of piece files ([ProjectLayout::Pieces]) joined into
//! one project file ([ProjectLayout::File]).
//!
//! Each closed piece ends on [ww_tape::PIECE_ALIGN] bytes and counts its offsets from its own start, so the pieces laid
//! back to back in seq order are the project file a writer in one file would have written. The folder is opened and
//! closed first, which closes a last piece a stopped writer left open; the file is read back and its project state
//! compared with the folder's before the join returns.
//!
//! [ProjectLayout::Pieces]: crate::ProjectLayout::Pieces
//! [ProjectLayout::File]: crate::ProjectLayout::File

use std::fs::File;
use std::path::Path;

use crate::error::{Refused, StoreError, io};
use crate::references::ReferenceError;
use crate::store::{Follow, Store, StoreOptions};

impl Store {
    /// Close this store of a project in a folder of pieces and join the folder into the new project file `to`, as
    /// [Store::join_pieces] does. The store is closed as [Store::close] closes it, though others may hold it still:
    /// a handle of it refuses what would write from then on. The project opens from `to` again ([Store::open]).
    ///
    /// # Errors
    ///
    /// [Refused::Layout] for a project not in a folder, [Refused::ReadOnly] for a store open to read, and
    /// [ReferenceError::Open] for a run of the project's own still open: each leaves the store open. Then the errors
    /// of [Store::close] and of [Store::join_pieces]; the store is closed by then.
    pub fn join_into(&self, to: &Path) -> Result<(), StoreError> {
        let project = self.project();
        let Some(folder) = project.path().filter(|_| project.inner().folder().is_some()) else {
            return Err(StoreError::Refused(Refused::Layout { what: "a join of pieces" }));
        };
        if project.inner().is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        let own = project.id();
        let state = project.state();
        if let Some((run, _)) = state.runs.iter().find(|(id, r)| project.data_in(**id) == Some(own) && !r.is_closed()) {
            return Err(StoreError::Reference(ReferenceError::Open { project: own, run: *run }));
        }
        let unsaved = self.inner.close_unsaved();
        project.inner().close().and(unsaved)?;
        Self::join_pieces(folder, to, self.inner.options.clone())
    }

    /// Join the piece files of the project in folder `folder` into the new project file `to`, which must not exist.
    /// The folder is left as it was, for its caller to remove; `to` opens as the project ([Store::open]) with every
    /// run, entry and item of the folder. The folder's `.files` folder, if any, stays where it is: `to` beside the
    /// folder's place shares it.
    ///
    /// # Errors
    ///
    /// The open of the folder's: another writer holds it ([ww_tape_fs::FsError::Locked]), or a piece is missing
    /// between its first and its last. [StoreError::Io] making or writing `to`; [Refused::PieceUnclosed] for a piece
    /// not closed, [Refused::JoinedDiffers] when `to` reads another state. A failure after `to` was made removes it.
    pub fn join_pieces(folder: &Path, to: &Path, options: StoreOptions) -> Result<(), StoreError> {
        let opened = Self::open(folder, options.clone())?;
        let state = opened.project().state();
        opened.close()?;
        let file = File::create_new(to).map_err(io("making the file a folder of pieces is joined into", to))?;
        let joined = write_pieces(folder, file, to).and_then(|()| {
            let read = Self::open_read(to, options, Follow::OnRefresh)?;
            let same = read.project().state() == state;
            drop(read);
            if same {
                Ok(())
            } else {
                Err(StoreError::Refused(Refused::JoinedDiffers))
            }
        });
        if joined.is_err() {
            // the file is this join's own
            std::fs::remove_file(to).ok();
        }
        joined
    }
}

/// Write the piece files of `folder` into `file`, made at `to`, in seq order, and make them durable.
fn write_pieces(folder: &Path, mut file: File, to: &Path) -> Result<(), StoreError> {
    let pieces = ww_tape_fs::chain::piece_files(folder).map_err(crate::error::fs_err)?;
    for piece in pieces {
        let mut from = File::open(&piece.path).map_err(io("opening a piece to join", &piece.path))?;
        let len = from.metadata().map_err(io("reading a piece's length", &piece.path))?.len();
        if !len.is_multiple_of(u64::from(ww_tape::PIECE_ALIGN)) {
            return Err(StoreError::Refused(Refused::PieceUnclosed { seq: piece.seq }));
        }
        // copied by the system where it can (copy_file_range), else through a buffer of its own: bounded either way
        let copied = std::io::copy(&mut from, &mut file).map_err(io("joining a piece", to))?;
        if copied != len {
            return Err(StoreError::Io {
                what: "joining a piece that changed meanwhile",
                path: piece.path,
                error: std::io::ErrorKind::UnexpectedEof.into(),
            });
        }
    }
    file.sync_all().map_err(io("syncing a joined project file", to))?;
    match to.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => crate::project::compact::sync_folder(dir),
        None => Ok(()),
    }
}
