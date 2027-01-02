//! What a reader must understand beside eventfull to read a project right: needs, named by the host that writes it.
//!
//! A wire version says what eventfull reads. It can't say what the host understands: one that takes every clock as
//! nanoseconds opens a run whose clock ticks in femtoseconds and shows it a million times too long. So such a host
//! states a need, and every later open compares it with those its own host knows.

use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::{CallOwned, ProjectModel, Refusal, UserRefusal, model::Applied};

/// The most needs of one project.
pub const NEEDS_MAX: usize = 64;

/// Bytes of a need's name at most.
pub const NEED_BYTES_MAX: usize = 64;

/// Whoever reads the project must know `name`. Nothing takes it back: what it was stated for may be in the project.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Need<'i> {
    /// 1 to [NEED_BYTES_MAX] lowercase ASCII letters, digits, `-` and `.`, as `fine-clocks`.
    pub name: &'i str,
}

/// Why a [Need] is refused.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum NeedRefusal {
    /// The name is empty, longer than [NEED_BYTES_MAX] or has a character none may have.
    BadName,
    /// The project has [NEEDS_MAX] others.
    TooMany,
}

/// Whether `name` may name a need ([Need::name]).
pub(crate) fn is_need_name(name: &str) -> bool {
    let fits = (1..=NEED_BYTES_MAX).contains(&name.len());
    fits && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
}

#[cfg(feature = "std")]
impl CallOwned {
    /// Whether this states a need, which a reader before them would pass over.
    pub(crate) fn is_need(&self) -> bool {
        matches!(self, Self::Need(_))
    }
}

#[cfg(feature = "std")]
impl ProjectModel {
    /// Refused when `need` breaks a rule of needs: what a writer asks before it raises the project's wire version for it.
    pub fn check_need(&self, need: &str) -> Result<(), Refusal> {
        let refused = |why| Err(Refusal::User(UserRefusal::Need(why)));
        if !is_need_name(need) {
            return refused(NeedRefusal::BadName);
        }
        if self.state.needs.len() >= NEEDS_MAX && !self.state.needs.contains(need) {
            return refused(NeedRefusal::TooMany);
        }
        Ok(())
    }

    /// Add `need`; one the project has already changes nothing.
    pub(crate) fn need(&mut self, need: &NeedOwned) -> Applied {
        self.check_need(&need.name)?;
        self.state.needs.insert(need.name.clone());
        Ok(std::vec::Vec::new())
    }
}
