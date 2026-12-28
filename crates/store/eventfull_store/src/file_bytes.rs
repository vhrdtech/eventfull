//! A memory store saved as the bytes of a project file and made from them (CORE-224): what a program without files, a
//! page in a browser, saves as a download and opens from a file picked.
//!
//! The project's side is [crate::project::bytes].

use std::io::Write;
use std::sync::Arc;

use crate::error::{Refused, StoreError};
use crate::project::{MemoryBound, ProjectFile};
use crate::references::{Registry, Resolver};
use crate::store::{Follow, Store, StoreOptions};
use crate::verdicts::VerdictTable;

impl Store {
    /// Write the bytes of a project file ([ProjectLayout::File](crate::ProjectLayout::File)) holding the store as of
    /// now to `to`: a store made by [Store::memory] or [Store::from_file_bytes]. Returns how many. They are the bytes
    /// [Store::spill] writes, and open with [Store::open] once in a file, or with [Store::from_file_bytes].
    ///
    /// The store stays in memory and changes in nothing: no piece is cut, so calls before the save can still be undone,
    /// here and in the bytes. Runs go on being written meanwhile. A run still being written is unclosed in the bytes,
    /// and their open recovers it as after a crash. Its items not sealed yet
    /// ([RunWriter::seal_all](crate::RunWriter::seal_all)) are not in them: a memory store keeps no live log.
    ///
    /// Of a store that drops its oldest pieces, the bytes hold the pieces held now; what it dropped reads as evicted
    /// holes. Samples of memory-only tracks ([SeriesChain::Memory](crate::SeriesChain::Memory)) are in no piece and not
    /// in the bytes.
    ///
    /// The save itself takes 1 MiB. A piece the bound drops meanwhile is freed once it is written, so a dropping store
    /// may hold up to its bound again until this returns. A `Vec<u8>` as `to` holds the whole file, as long as the
    /// pieces held ([MemoryHeld::bytes](crate::MemoryHeld::bytes)).
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read; [Refused::Layout] for a store of a file or a folder;
    /// [Refused::ProjectClosed] once closed; [StoreError::Output] when `to` fails, which then holds a part of the bytes.
    pub fn write_file_bytes(&self, to: &mut dyn Write) -> Result<u64, StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.inner.project.inner().write_file_bytes(to)
    }

    /// A store kept in memory, bounded by `bound`, made from `bytes`: a whole project file
    /// ([ProjectLayout::File](crate::ProjectLayout::File)), as [Store::write_file_bytes] or a store of a file wrote it.
    /// It is written on as any store of [Store::memory], and keeps the project's id, runs, puts, items, definitions and
    /// undo history. A run left unclosed is recovered as [Store::open] recovers it after a crash; what could not be
    /// taken back is in [ProjectFile::holes](crate::ProjectFile::holes).
    ///
    /// The bytes may come from anywhere: they are checked as a file's are, and none make this panic. The pieces are
    /// copied out of `bytes`, so both are in memory until the caller lets go of `bytes`. Pieces keep the size they have
    /// in the file, up to [PROJECT_CUT_BYTES_DEFAULT](crate::PROJECT_CUT_BYTES_DEFAULT) by default, and a bound that
    /// drops lets go of whole pieces.
    ///
    /// # Errors
    ///
    /// - [Refused::MemoryBoundTooSmall] for a bound under [MEMORY_BYTES_MIN](crate::MEMORY_BYTES_MIN), and
    ///   [Refused::AboveMemoryBound] for bytes above the bound.
    /// - [Refused::NotAProject], [Refused::OtherFormat] or [Refused::WireLine] for bytes that are no project file, or of
    ///   one this build doesn't read. A file cut before its first entry holds no project.
    /// - [RunRefused::StreamFile](crate::RunRefused::StreamFile) for a project with a track in a stream file beside it.
    /// - [StoreError::Reference] for a project it rests on or references that is not found. Only what the options name
    ///   is asked, their finder first: a path the bytes record is never opened. With
    ///   [MissingReferences::Listed](crate::MissingReferences::Listed) the store opens without it.
    /// - [Refused::PieceSeq], [Refused::PieceUnclosed], [Refused::Hole], [StoreError::Read] or [StoreError::Mux] for
    ///   broken bytes.
    pub fn from_file_bytes(bytes: &[u8], options: StoreOptions, bound: MemoryBound) -> Result<Self, StoreError> {
        options.check_writable()?;
        let registry = Registry::new(&options, Follow::OnRefresh);
        let resolver = Resolver::unplaced(Arc::clone(&registry));
        let project = ProjectFile::from_file_bytes(bytes, options.project.clone(), bound, resolver)?;
        Ok(Self::opened(project, VerdictTable::marking(options.project.marks), (options, registry)))
    }
}
