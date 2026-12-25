//! Attachments (MRK-14): bytes kept beside the items that name them, a comment's picture.
//!
//! [Store::put_attachment] stores bytes once, whatever number of items name them, and gives the [BlobRef] an item
//! lists in [UserItem::attachments](eventfull_core::UserItem::attachments); [Store::attachment] reads them back, checked. Opening
//! a project reads none.
//!
//! Bytes stay while an item names them, or an entry an undo or redo can reach would bring back one that does. Past that
//! the next [Store::compact] lets them go, or the [trim](crate::ProjectFile::trim) of the pieces they lie in. In a
//! project of one file the undo history ends only at a [cut](crate::ProjectFile::cut), so a deleted picture's bytes stay
//! until one. An older version of a comment, once its edit can't be undone, may name bytes that are gone.
//!
//! A project laid over another reads its base's attachments. An item new in it names only bytes put in it. A call that
//! changes an item of the base copies the attachments it or its undo names into the project, each once: the base
//! doesn't know what lies over it, and lets its own go. The project's limit of all attachments refuses such a call
//! ([Refused::AttachmentsFull]), that of one doesn't apply. A picture of the base that no longer reads stops no edit.
//! An item no call of the project changed stays the base's, with its attachments.
//!
//! A trim stores the needed attachments of the pieces it removes again, so it is refused while one of them doesn't
//! read: nothing is lost, and putting the same bytes again heals it. A read opens every piece of the project, as does a
//! put of bytes held already: for a click, not for every frame.
//!
//! A file that never held an attachment reads in builds before them. From the first on, those refuse it
//! ([Refused::WireLine]).

use eventfull_core::BlobRef;
use exact_units::Bytes;

use crate::Store;
use crate::error::{Refused, StoreError};
pub use crate::project::attachments::ATTACHMENTS_TRACK;

/// Bytes of one attachment, unless the host says a lower limit: all a reader holds in memory, 64 MiB.
pub const ATTACHMENT_BYTES_DEFAULT: Bytes<u64> = Bytes::new(eventfull_core::BLOB_BYTES_MAX);
/// Bytes of a project's attachments together, unless the host says a limit: none. A project in memory
/// keeps its own bound, and on a full disk a put fails.
pub const ATTACHMENTS_BYTES_DEFAULT: Bytes<u64> = Bytes::new(u64::MAX);

/// The most a project's attachments may take. Asked of a put, and the total of a call that copies a
/// base's: what a project holds above them stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentLimits {
    /// One attachment; [BLOB_BYTES_MAX](eventfull_core::BLOB_BYTES_MAX) at most, whatever is set
    pub each: Bytes<u64>,
    /// Those a project holds together, each once
    pub total: Bytes<u64>,
}

impl Default for AttachmentLimits {
    fn default() -> Self {
        Self { each: ATTACHMENT_BYTES_DEFAULT, total: ATTACHMENTS_BYTES_DEFAULT }
    }
}

/// Why an attachment's bytes read back are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentError {
    /// The value holds bytes of another length or hash.
    Changed { blob: BlobRef },
}

impl core::fmt::Display for AttachmentError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Changed { blob } => write!(f, "an attachment of {} bytes is not the bytes it was put as", blob.len),
        }
    }
}

impl core::error::Error for AttachmentError {}

impl Store {
    /// Store `bytes` in the project, durable when it returns: what an item names them by. Bytes it holds already are
    /// not stored again, and those that no longer read are. The bytes stay in this open until an item names them.
    ///
    /// Refused above the host's limits ([Refused::AttachmentAboveMax], [Refused::AttachmentsFull]), and in a memory
    /// project that drops its oldest pieces, which would drop them too ([Refused::InMemory]), until it is spilled. The
    /// host's hook is asked of the item that names them, not of the bytes.
    pub fn put_attachment(&self, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let blob = self.inner.project.inner().put_attachment(bytes)?;
        self.inner.raise();
        Ok(blob)
    }

    /// The bytes of `blob`, their length and hash checked: the project's own, or those of a project it references
    /// where it holds none or its own don't read.
    /// [Refused::NoAttachment] when none holds them.
    pub fn attachment(&self, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        let mut failed = match self.inner.project.inner().attachment(blob) {
            Ok(Some(bytes)) => return Ok(bytes),
            Ok(None) => None,
            // another project may hold them whole
            Err(e) => Some(e),
        };
        for store in self.references().iter().filter_map(|r| self.referenced(r.project)) {
            match store.inner.project.inner().attachment(blob) {
                Ok(Some(bytes)) => return Ok(bytes),
                Ok(None) => {}
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        Err(failed.unwrap_or(StoreError::Refused(Refused::NoAttachment { blob: *blob })))
    }
}
