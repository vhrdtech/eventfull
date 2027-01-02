//! Calls of a window to the application: bytes that only the two of them know.

use std::collections::{BTreeMap, VecDeque};

use eventfull_marks_api::CallId;
use eventfull_marks_api::limits::{CALL_MAX, CALLS_MAX};
use eventfull_source::{CallGot, NotTaken};

/// A call that came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCame {
    /// Its number, to end it by.
    pub id: CallId,
    /// What is asked.
    pub bytes: Vec<u8>,
}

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

    /// Call `id` ended. False when it is not open, or ended before.
    pub fn end(&mut self, id: CallId, end: CallGot) -> bool {
        let waits = self.open.get_mut(&id).filter(|e| e.is_none());
        waits.map(|e| *e = Some(end)).is_some()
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
