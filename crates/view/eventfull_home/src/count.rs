//! The versions of a project as one window counts them.

use std::collections::VecDeque;

use eventfull_marks_api::{At, SessionId};

/// The changes remembered with their version. Past them an edit may be said to be done a little later than it was.
const MARKS_MAX: usize = 4096;

/// The count of a window: that of the store where it sees all of the project, else only the changes that it is told of,
/// so that the count says nothing of others.
#[derive(Debug)]
pub(crate) struct Count {
    session: SessionId,
    own: Option<Own>,
}

#[derive(Debug)]
struct Own {
    /// The count before the first of the marks
    base: u64,
    /// The version of the store that has each later count's changes
    marks: VecDeque<u64>,
}

impl Count {
    pub fn of_store(session: SessionId) -> Self {
        Self { session, own: None }
    }

    /// A count that begins now, as opening `number` of `session` that any window got.
    pub fn of_its_own(session: SessionId, number: u64) -> Self {
        let mut hash = blake3::Hasher::new();
        hash.update(b"eventfull_home: the session of a window that does not see all\0");
        hash.update(&session.0);
        hash.update(&number.to_le_bytes());
        let mut own = [0; 16];
        hash.finalize_xof().fill(&mut own);
        Self {
            session: SessionId(own),
            own: Some(Own { base: 1, marks: VecDeque::new() }),
        }
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    fn at(&self, version: u64) -> At {
        At { session: self.session, version }
    }

    /// The window is told of changes, which version `version` of the store has.
    pub fn changed(&mut self, version: u64) {
        if let Some(own) = &mut self.own {
            own.marks.push_back(version);
            if own.marks.len() > MARKS_MAX {
                own.marks.pop_front();
                own.base += 1;
            }
        }
    }

    /// What was read at version `version` of the store.
    pub fn read_at(&self, version: u64) -> At {
        let Some(own) = &self.own else { return self.at(version) };
        self.at(own.base + own.marks.partition_point(|m| *m <= version) as u64)
    }

    /// From which version on the window sees what version `version` of the store has, when it was told of all before.
    pub fn done_at(&self, version: u64) -> At {
        let Some(own) = &self.own else { return self.at(version) };
        let before = own.marks.partition_point(|m| *m < version);
        self.at(own.base + (before + 1).min(own.marks.len()) as u64)
    }

    /// Now, when the store is at version `version`.
    pub fn now(&self, version: u64) -> At {
        self.own.as_ref().map_or_else(|| self.at(version), |own| self.at(own.base + own.marks.len() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: SessionId = SessionId([1; 16]);

    #[test]
    fn one_who_sees_all_counts_as_the_store() {
        let count = Count::of_store(SESSION);
        assert_eq!([count.read_at(7), count.done_at(7), count.now(7)], [At { session: SESSION, version: 7 }; 3]);
    }

    #[test]
    fn one_who_sees_some_counts_what_it_is_told_of() {
        let mut count = Count::of_its_own(SESSION, 1);
        assert_ne!(count.now(900).session, SESSION);
        assert_ne!(count.now(900).session, Count::of_its_own(SESSION, 2).now(900).session);
        assert_eq!(count.now(900).version, 1, "how much was done before is not told");
        count.changed(905);
        count.changed(910);
        assert_eq!([904, 905, 909, 910, 950].map(|v| count.read_at(v).version), [1, 2, 2, 3, 3]);
        assert_eq!([904, 905, 906, 910].map(|v| count.done_at(v).version), [2, 2, 3, 3]);
        assert_eq!(count.done_at(950).version, 3, "of what it can't see: now");
    }

    #[test]
    fn old_changes_are_forgotten_and_counts_go_on() {
        let mut count = Count::of_its_own(SESSION, 1);
        let max = MARKS_MAX as u64;
        (1..=max + 10).for_each(|v| count.changed(v));
        assert_eq!(count.now(0).version, max + 11);
        assert_eq!(count.read_at(max + 10).version, max + 11);
        assert_eq!(count.done_at(3).version, 12, "later than it was, never earlier");
    }
}
