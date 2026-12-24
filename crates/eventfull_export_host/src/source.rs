//! Where the data of a track comes from.

use eventfull_export_api::{DataOwned, LossOwned, TrackOwned};

use crate::SourceError;

/// A track read block by block, on the thread it was opened on: a reader of the store does not move to another.
pub trait Source {
    /// What the track is. It does not change while it is read.
    fn track(&self) -> &TrackOwned;

    /// The next block, of the source's own bounded size; none at the end. One too large for the contract is split.
    ///
    /// # Errors
    ///
    /// Whatever stops the source from reading.
    fn next(&mut self) -> Result<Option<DataOwned>, SourceError>;

    /// What the source itself does not keep exactly, such as a scale it had to round. Their places name track 0.
    fn losses(&self) -> Vec<LossOwned> {
        Vec::new()
    }
}

impl<S: Source + ?Sized> Source for &mut S {
    fn track(&self) -> &TrackOwned {
        (**self).track()
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        (**self).next()
    }

    fn losses(&self) -> Vec<LossOwned> {
        (**self).losses()
    }
}

impl<S: Source + ?Sized> Source for Box<S> {
    fn track(&self) -> &TrackOwned {
        (**self).track()
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        (**self).next()
    }

    fn losses(&self) -> Vec<LossOwned> {
        (**self).losses()
    }
}
