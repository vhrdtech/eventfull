//! Bytes put and read in parts (CORE-237): what a path or an item names, without the caller holding them whole.
//!
//! [Store::blob_writer] takes parts of any size and gives the [BlobRef] at the end; dropped before, it stores nothing.
//! [Store::blob_reader] gives the parts back in order, each checked before it is shown.
//!
//! TODO(CORE-237): both hold the bytes whole, at most [BLOB_BYTES_MAX](eventfull_core::BLOB_BYTES_MAX).

use eventfull_core::BlobRef;
use exact_units::Bytes;

use crate::{Refused, Store, StoreError};

/// Bytes of a part [BlobReader::next_part] gives, the last one aside.
pub const BLOB_PART_BYTES: Bytes<u32> = Bytes::new(1 << 20);

/// Bytes being put in parts, see [Store::blob_writer].
#[derive(Debug)]
pub struct BlobWriter<'s> {
    store: &'s Store,
    bytes: Vec<u8>,
}

impl BlobWriter<'_> {
    /// Add `part` after those written. Refused above the project's limit of one ([Refused::AttachmentAboveMax]), with
    /// `part` left out.
    pub fn write(&mut self, part: &[u8]) -> Result<(), StoreError> {
        let max = self.store.inner.project.inner().attachment_bytes_max().get();
        let bytes = (self.bytes.len() as u64).saturating_add(part.len() as u64);
        if bytes > max {
            return Err(StoreError::Refused(Refused::AttachmentAboveMax { bytes, max }));
        }
        self.bytes.extend_from_slice(part);
        Ok(())
    }

    /// Bytes written so far.
    pub fn written(&self) -> Bytes<u64> {
        Bytes::new(self.bytes.len() as u64)
    }

    /// Store the bytes, durable when it returns, as [Store::put_attachment] does: once, whatever names them.
    pub fn finish(self) -> Result<BlobRef, StoreError> {
        self.store.put_attachment(&self.bytes)
    }
}

/// Bytes being read in parts, see [Store::blob_reader].
#[derive(Debug)]
pub struct BlobReader {
    bytes: Vec<u8>,
    at: usize,
}

impl BlobReader {
    /// The next part, never empty; none after the last.
    pub fn next_part(&mut self) -> Result<Option<&[u8]>, StoreError> {
        let rest = self.bytes.get(self.at..).unwrap_or_default();
        let part = rest.get(..BLOB_PART_BYTES.get() as usize).unwrap_or(rest);
        self.at += part.len();
        Ok((!part.is_empty()).then_some(part))
    }
}

impl Store {
    /// Put bytes in parts.
    pub fn blob_writer(&self) -> BlobWriter<'_> {
        BlobWriter { store: self, bytes: Vec::new() }
    }

    /// Read `blob` in parts. Refused as [Store::attachment].
    pub fn blob_reader(&self, blob: &BlobRef) -> Result<BlobReader, StoreError> {
        Ok(BlobReader { bytes: self.attachment(blob)?, at: 0 })
    }
}
