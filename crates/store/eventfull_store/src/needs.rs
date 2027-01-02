//! Needs (CORE-290): what a project says whoever reads it must understand beside eventfull.
//!
//! A project states the oldest wire version that reads it, so an older eventfull refuses it. That says nothing of the host: one
//! that takes every clock as nanoseconds opens a run whose clock ticks in femtoseconds, and shows it a million times too long.
//! So a host that starts to write such data names it:
//!
//! - It lists the name in [ProjectOptions::needs_known](crate::ProjectOptions::needs_known), at every open, from the release on
//!   that understands the data.
//! - It calls [Store::require_need] each time before it writes such data, as before it begins a run with such a clock. The
//!   first call is on the disk before it returns; a later one writes nothing.
//!
//! Hosts without the name refuse the project from then on ([NeedsRefused::Unknown]): an open to write or to read, an open of a
//! project that references it, and a follower that meets the need while it reads. A follower keeps showing what it read before.
//! A host built with an eventfull before needs refuses the project by its wire version
//! ([WIRE_OF_NEEDS](eventfull_core::WIRE_OF_NEEDS)).
//!
//! # Where they are kept
//!
//! Each need is an entry of the project track ([Call::Need](eventfull_core::Call::Need)), and all of them a slot of the
//! project's state. So they go wherever the state goes: into each new piece, and into every copy and compact. Nothing undoes
//! the entry. An unsaved run's own file takes the needs of its project. A project that references another does not take its
//! needs: the one referenced is opened too, and refused by its own.
//!
//! # What does not ask
//!
//! - [RunReader::open](crate::RunReader::open) and [ChainReader::open](crate::ChainReader::open) read one run or one tape, a stream
//!   file by itself among them. They read no entries, and a stream file holds none. They give each clock by its definition,
//!   its rate included: who reads ticks without looking at it has to ask [ProjectFile::read_state] first.
//! - [ProjectFile::read_state] gives the needs with the state, for the caller to compare.
//! - [ProjectFile::read_id] gives the project's id alone, and [check](crate::check::check) whether the bytes are whole: neither
//!   shows any data.

use std::collections::BTreeSet;

use eventfull_core::{CallOwned, NeedOwned, ProjectId, ProjectModel};

use crate::error::{Refused, StoreError};
use crate::project::{ProjectFile, ProjectInner};
use crate::store::Store;

/// The [needs](crate::needs) a host understands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownNeeds {
    /// These, by name; none by default.
    Named(BTreeSet<String>),
    /// Every one, also those named later: for a program that shows no data, or goes by each definition alone, clocks' rates
    /// included.
    All,
}

impl Default for KnownNeeds {
    fn default() -> Self {
        Self::Named(BTreeSet::new())
    }
}

impl KnownNeeds {
    /// The needs `names`.
    pub fn named(names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::Named(names.into_iter().map(Into::into).collect())
    }

    /// Whether `need` is among them.
    pub fn knows(&self, need: &str) -> bool {
        match self {
            Self::Named(names) => names.contains(need),
            Self::All => true,
        }
    }

    /// Refused when project `project` has needs among `needs` that are not known.
    pub(crate) fn check(&self, project: ProjectId, needs: &BTreeSet<String>) -> Result<(), StoreError> {
        let unknown: Vec<String> = needs.iter().filter(|need| !self.knows(need)).cloned().collect();
        if unknown.is_empty() {
            return Ok(());
        }
        Err(StoreError::Needs(Box::new(NeedsRefused::Unknown { project, needs: unknown })))
    }

    /// [Self::check] of project `model` as a whole.
    pub(crate) fn check_model(&self, project: ProjectId, model: &ProjectModel) -> Result<(), StoreError> {
        self.check(project, &model.state.needs)
    }

    /// Refused when `call` states a need that is not known, or that `model` refuses.
    pub(crate) fn check_call(&self, call: &CallOwned, model: &ProjectModel) -> Result<(), StoreError> {
        let CallOwned::Need(NeedOwned { name }) = call else { return Ok(()) };
        model.check_need(name).map_err(StoreError::Project)?;
        if self.knows(name) {
            return Ok(());
        }
        Err(StoreError::Needs(Box::new(NeedsRefused::NotListed { need: name.clone() })))
    }
}

/// Why a project's [needs](crate::needs) refuse a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeedsRefused {
    /// The project, opened itself or referenced, has needs that the host does not know: a newer version of the program that
    /// wrote it, or another program, opens it.
    Unknown { project: ProjectId, needs: Vec<String> },
    /// The host states a need that it does not list in its own options: its next open would refuse the project.
    NotListed { need: String },
}

impl core::fmt::Display for NeedsRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unknown { project, needs } => {
                let needs = needs.join(", ");
                write!(
                    f,
                    "refused: this program does not know what project {project:?} needs of its reader ({needs}): open it with a newer version"
                )
            }
            Self::NotListed { need } => write!(f, "refused: the need {need:?} is not among those this program says it knows"),
        }
    }
}

impl std::error::Error for NeedsRefused {}

/// Why the hook's adjusted need is refused.
const NEED_ADJUSTED: &str = "the hook changed a need to another call";

impl ProjectInner {
    /// See [Store::require_need].
    pub(crate) fn require_need(&self, need: &str) -> Result<(), StoreError> {
        // refused in a project open to read, or closed
        self.mux()?;
        let call = CallOwned::Need(NeedOwned { name: need.to_owned() });
        // asked before the open's own first entry is written
        self.with_model(|m| self.options().needs_known.check_call(&call, m))?;
        let is_stated = || self.with_model(|m| m.state.needs.contains(need));
        if !is_stated() {
            self.call_checked(self.options().actor, |_| Ok(call))?;
            if !is_stated() {
                return Err(StoreError::Refused(Refused::Vetoed { why: NEED_ADJUSTED }));
            }
        }
        // one stated already may be from a call whose sync failed
        self.mux()?.sync().map_err(StoreError::Mux)
    }

    /// State every need of `other` here too: data made for it goes into this project.
    pub(crate) fn take_needs_of(&self, other: &Self) -> Result<(), StoreError> {
        let needs = other.with_state(|s| s.needs.clone());
        needs.iter().try_for_each(|need| self.require_need(need))
    }
}

impl ProjectFile {
    /// State that whoever reads the project must understand `need`; see [Store::require_need].
    pub fn require_need(&self, need: &str) -> Result<(), StoreError> {
        self.inner().require_need(need)
    }

    /// The [needs](crate::needs) the project states now, those of projects it references not among them.
    pub fn needs(&self) -> BTreeSet<String> {
        self.inner().with_state(|s| s.needs.clone())
    }
}

impl Store {
    /// State for good that whoever reads the project must understand `need`, as `fine-clocks`: 1 to
    /// [NEED_BYTES_MAX](eventfull_core::NEED_BYTES_MAX) lowercase ASCII letters, digits, `-` and `.`. See
    /// [the module](crate::needs).
    ///
    /// Call it before the first data that needs it, each time: one stated already writes nothing. It is on the disk once this
    /// returns Ok, so data that goes to another file is never ahead of it. In a project in memory it goes along where that is
    /// saved.
    ///
    /// # Errors
    ///
    /// [NeedsRefused::NotListed] for a need the host does not list itself
    /// ([ProjectOptions::needs_known](crate::ProjectOptions::needs_known)), [Refused::ReadOnly] in a store open to read,
    /// [NeedRefusal](eventfull_core::NeedRefusal) for a bad name or one past [NEEDS_MAX](eventfull_core::NEEDS_MAX). After an
    /// error of the disk the need may be stated or not: call again.
    pub fn require_need(&self, need: &str) -> Result<(), StoreError> {
        self.project().require_need(need)?;
        self.inner.raise();
        Ok(())
    }
}
