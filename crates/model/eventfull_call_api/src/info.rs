//! What a module says about its calls.

use core::fmt;

use eventfull_module_api::{ABOUT_MAX, Runs, Shape};
use eventfull_table_api::EntriesError;
use eventfull_table_api::entry::{self, EntryPart, check_group_ids, check_groups_there, ensure, is_entry_id};
use shrink_wrap::prelude::*;

use crate::{CALLS_MAX, CONTRACT};

/// The calls of a module, as its shape carries them. [Calls::of] reads and checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Calls<'i> {
    /// Each call once, 1 to [CALLS_MAX].
    pub calls: RefVec<'i, CallInfo<'i>>,
}

/// One call. What the person sees of it is in the menu entries that run it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct CallInfo<'i> {
    /// Its name, unique in the module, in the form of a menu entry's id: `reset`.
    pub name: &'i str,
    /// The ids of the settings groups it reads. The shape describes them.
    pub settings: RefVec<'i, &'i str>,
}

/// Why the calls of a module are refused. No variant holds text of the module, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallsError {
    /// There is none, or more than [CALLS_MAX].
    Number {
        /// How many there are.
        len: usize,
    },
    /// The list is not served, does not decode, or one of its calls is wrong. A call is an entry of that list.
    List(EntriesError),
    /// A menu entry runs a call that is not in the list.
    NoCall {
        /// The menu entry's place in the shape.
        entry: usize,
    },
}

impl fmt::Display for CallsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number { len } => write!(f, "the module names {len} calls, not 1 to {CALLS_MAX}"),
            Self::List(cause) => write!(f, "the list of calls: {cause}"),
            Self::NoCall { entry } => write!(f, "menu entry {} runs a call that the module does not have", entry.saturating_add(1)),
        }
    }
}

impl core::error::Error for CallsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            // its text is in this one's already
            Self::List(cause) => cause.source(),
            Self::Number { .. } | Self::NoCall { .. } => None,
        }
    }
}

impl From<EntriesError> for CallsError {
    fn from(cause: EntriesError) -> Self {
        Self::List(cause)
    }
}

impl From<shrink_wrap::Error> for CallsError {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::List(cause.into())
    }
}

impl<'i> Calls<'i> {
    /// The calls a module's checked shape names, checked too. Every settings group they name is in the shape, and every menu
    /// entry that calls the module names one of them.
    ///
    /// # Errors
    ///
    /// The module serves no calls, or the first thing that is wrong with them.
    pub fn of(shape: &Shape<'i>) -> Result<Self, CallsError> {
        let calls = Self::read(entry::about(shape, &CONTRACT)?)?;
        for (at, call) in calls.calls.iter().enumerate() {
            check_groups_there(&call?.settings, at, shape)?;
        }
        for (at, entry) in shape.entries.iter().enumerate() {
            if let Runs::Call { name, effect: _ } = entry?.runs
                && calls.find(name)?.is_none()
            {
                return Err(CallsError::NoCall { entry: at });
            }
        }
        Ok(calls)
    }

    /// The calls in `bytes`, checked: every one decodes, counts are within the limits, and names have their form.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, CallsError> {
        if bytes.len() > ABOUT_MAX {
            return Err(shrink_wrap::Error::LenTooLong.into());
        }
        let calls = Calls::from_ww_bytes(bytes)?;
        let len = calls.calls.len();
        if len == 0 || len > CALLS_MAX {
            return Err(CallsError::Number { len });
        }
        for (at, call) in calls.calls.iter().enumerate() {
            let call = call?;
            ensure(is_entry_id(call.name), at, EntryPart::Id)?;
            check_group_ids(&call.settings, at)?;
            for earlier in calls.calls.iter().take(at) {
                if earlier?.name == call.name {
                    return Err(EntriesError::Twice { at }.into());
                }
            }
        }
        Ok(calls)
    }

    /// The call `name`. `None`: there is none.
    ///
    /// # Errors
    ///
    /// The list does not decode. One that was checked does.
    pub fn find(&self, name: &str) -> Result<Option<CallInfo<'i>>, shrink_wrap::Error> {
        for call in self.calls.iter() {
            let call = call?;
            if call.name == name {
                return Ok(Some(call));
            }
        }
        Ok(None)
    }
}
