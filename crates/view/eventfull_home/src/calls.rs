//! Calls of a window to the application: bytes that only the two of them know.

use std::collections::{BTreeMap, VecDeque};

use eventfull_marks_api::CallId;
use eventfull_marks_api::limits::{CALL_MAX, CALLED_MAX, CALLS_MAX};
use eventfull_source::{CallGot, NotTaken};

/// A call that came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCame {
    /// Its number, to end it by.
    pub id: CallId,
    /// What is asked.
    pub bytes: Vec<u8>,
}

/// Why a call does not end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotEnded {
    /// It is not open: it ended, or its window is gone.
    NotOpen,
    /// The answer is larger than [CALLED_MAX].
    TooLarge,
}

impl std::fmt::Display for NotEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotOpen => "the call is not open",
            Self::TooLarge => "the answer to the call is too large",
        })
    }
}

impl std::error::Error for NotEnded {}

/// The open calls of one window.
#[derive(Debug, Default)]
pub struct Calls {
    came: VecDeque<CallCame>,
    open: BTreeMap<CallId, Option<CallGot>>,
}

impl Calls {
    /// Takes call `id`.
    ///
    /// # Errors
    ///
    /// Too many are open, or it is too large.
    pub fn call(&mut self, id: CallId, bytes: &[u8]) -> Result<(), NotTaken> {
        if bytes.len() > CALL_MAX {
            return Err(NotTaken::TooLarge);
        }
        if self.open.len() >= CALLS_MAX || self.open.contains_key(&id) {
            return Err(NotTaken::Busy);
        }
        self.open.insert(id, None);
        self.came.push_back(CallCame { id, bytes: bytes.to_vec() });
        Ok(())
    }

    /// The next call for the application.
    pub fn came(&mut self) -> Option<CallCame> {
        self.came.pop_front()
    }

    /// Call `id` ended.
    ///
    /// # Errors
    ///
    /// It is not open, or ended before, or its answer is too large, and it stays open.
    pub fn end(&mut self, id: CallId, end: CallGot) -> Result<(), NotEnded> {
        let waits = self.open.get_mut(&id).filter(|e| e.is_none()).ok_or(NotEnded::NotOpen)?;
        match &end {
            CallGot::Done { bytes, .. } | CallGot::Refused(bytes) if bytes.len() > CALLED_MAX => Err(NotEnded::TooLarge),
            _ => {
                *waits = Some(end);
                Ok(())
            }
        }
    }

    /// The next one that ended, which is then open no more.
    pub(crate) fn next_end(&mut self) -> Option<(CallId, CallGot)> {
        let id = *self.open.iter().find(|(_, end)| end.is_some())?.0;
        Some((id, self.take(id)))
    }

    /// Call `id` is open no more.
    pub(crate) fn forget(&mut self, id: CallId) {
        self.open.remove(&id);
    }

    /// How call `id` ended, which is then open no more.
    pub fn take(&mut self, id: CallId) -> CallGot {
        match self.open.get_mut(&id).map(Option::take) {
            None => CallGot::NotOpen,
            Some(None) => CallGot::Waiting,
            Some(Some(end)) => {
                self.open.remove(&id);
                end
            }
        }
    }
}
