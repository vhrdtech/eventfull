//! The entries before the slots an open started from, read when they are first asked for (CORE-248).
//!
//! An open of a project in one file starts from the slots its newest piece carries ([super::state]): the model holds the
//! state and none of the entries before. The first question they answer (an undo, a redo or a revert of one of them, the
//! call one made) has them read, once: every entry is applied from the project's first, and the model made takes the
//! place of the other when it is the same project at the same place. Where the entries don't give that state (some are
//! lost), the model stays as it is and the call is refused ([Missing::BeforeSnapshot]).
//!
//! They are read with neither the project's writer nor the model held, so calls and other questions go on meanwhile; only
//! who asks waits. Where both are held, the writer is taken first, as by every call.
//!
//! [Missing::BeforeSnapshot]: eventfull_core::Missing::BeforeSnapshot

use eventfull_core::{CallOwned, EntryRef, ProjectModel};
use ww_tape_mux::TapeMux;

use super::{Home, ProjectInner, Replayed, Written, state};
use crate::error::StoreError;
use crate::files::away;
use crate::sink::RunTapes;

/// Times the entries are read beside calls that go on: calls that add entries meanwhile have them read again, and then
/// they wait for the last read.
const READS_BESIDE_MAX: usize = 2;

/// What is known of the entries before the slots the model started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum History {
    /// They are read when first asked for
    #[default]
    Unread,
    /// The last read of them failed: a call that needs them tries again, a question doesn't
    Failed,
    /// They are not read any more: they don't give the model's state, or the undo history was ended
    Ended,
}

/// Who needs the entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A question, which a view may ask at each frame
    Question,
    /// A call, which tells what fails
    Call,
}

impl ProjectInner {
    /// What `ask` finds in the model; asked again with every entry held where it finds nothing in a model that lacks
    /// some. A project open to read reads no entry for it: only a writer acts on the answer, and a view that asks at each
    /// frame would read the whole file.
    pub(crate) fn ask_history<R>(&self, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        let found = self.with_model(&ask);
        // entries that don't read are told by the check and by the call; the answer stays none
        if found.is_some() || self.read_only || self.read_history(Asked::Question).is_err() {
            return found;
        }
        self.with_model(&ask)
    }

    /// Have every entry held where `ask` finds nothing in a model that lacks some: before a call that takes what it finds.
    pub(crate) fn history_unless<R>(&self, ask: impl Fn(&ProjectModel) -> Option<R>) -> Result<(), StoreError> {
        if self.read_only || self.with_model(ask).is_some() {
            return Ok(());
        }
        self.read_history(Asked::Call)
    }

    /// What `ask` finds of entry `at` alone: nothing is read where it doesn't lie before the slots of the open, as for an
    /// entry the project never held.
    pub(crate) fn ask_entry<R>(&self, at: EntryRef, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        let (found, lacks) = self.with_model(|m| (ask(m), m.is_before_slots(at)));
        if found.is_some() || !lacks || self.read_history(Asked::Question).is_err() {
            return found;
        }
        self.with_model(ask)
    }

    /// Have every entry held where the model lacks that which `call` takes back: before the call is made.
    pub(super) fn history_before(&self, call: &CallOwned) -> Result<(), StoreError> {
        match call.of() {
            Some(of) if self.with_model(|m| m.is_before_slots(of)) => self.read_history(Asked::Call),
            _ => Ok(()),
        }
    }

    /// [Self::history_before] of a call known only now that the project's writer `mux` and the model `w` are held.
    pub(super) fn history_for(&self, mux: &TapeMux<RunTapes>, w: &mut Written, call: &CallOwned) -> Result<(), StoreError> {
        match call.of() {
            Some(of) if w.model.is_before_slots(of) => self.read_history_held(Some(mux), w, Asked::Call),
            _ => Ok(()),
        }
    }

    /// Have every entry held that an undo can reach: what it needs is not let go of.
    pub(super) fn hold_history(&self) -> Result<(), StoreError> {
        self.read_history(Asked::Call)
    }

    /// Read the entries before the slots the model started from, with no lock held that a call takes. Nothing is done where
    /// it lacks none, or they don't give its state.
    fn read_history(&self, asked: Asked) -> Result<(), StoreError> {
        // two that ask at once read them once
        let _reading = self.reading_history.held("no panic holds the read of the entries");
        for _ in 0..READS_BESIDE_MAX {
            let (lacks, until) = {
                let w = self.lock();
                (w.lacks_history(asked), w.model.next_place())
            };
            if !lacks {
                return Ok(());
            }
            let read = self.flushed().and_then(|()| self.entries_until(until));
            let w = &mut *self.lock();
            // a compact or a cut meanwhile leaves nothing to take, another entry a model of an earlier place
            if !w.lacks_history(asked) {
                return Ok(());
            }
            if read.is_err() || w.model.next_place() == until {
                return w.take_history(read);
            }
        }
        let mux = if self.read_only { None } else { Some(self.mux()?) };
        self.read_history_held(mux.as_deref(), &mut self.lock(), asked)
    }

    /// [Self::read_history] with the project's writer `mux` and the model `w` held.
    fn read_history_held(&self, mux: Option<&TapeMux<RunTapes>>, w: &mut Written, asked: Asked) -> Result<(), StoreError> {
        if !w.lacks_history(asked) {
            return Ok(());
        }
        let flushed = mux.map_or(Ok(()), |mux| mux.flush().map_err(StoreError::Mux));
        let read = flushed.and_then(|()| self.entries_until(w.model.next_place()));
        w.take_history(read)
    }

    /// Have the entries of this open in the file before it is read.
    fn flushed(&self) -> Result<(), StoreError> {
        if self.read_only {
            return Ok(());
        }
        self.mux()?.flush().map_err(StoreError::Mux)
    }

    /// Every entry of the project's file before place `until`, applied from the first; None for a project not in one file.
    fn entries_until(&self, until: u64) -> Result<Option<Replayed>, StoreError> {
        let _hushed = self.marks().hush();
        let Home::File(path) = &self.home else { return Ok(None) };
        let mut r = super::entries_through(&self.files, path)?;
        if let Some(e) = r.take_unread() {
            return Err(e);
        }
        let start = state::Start::first(self.id);
        away::whole(|| super::replay(&r, (start, Some(until)), None, self.resolver.as_deref())).map(Some)
    }
}

impl Written {
    /// Let go of every entry held, and read none again.
    pub(super) fn end_history(&mut self) {
        self.model = self.model.compacted();
        self.history = History::Ended;
    }

    /// Whether the model lacks entries that a read for `asked` may give it.
    fn lacks_history(&self, asked: Asked) -> bool {
        let tries = match self.history {
            History::Unread => true,
            History::Failed => asked == Asked::Call,
            History::Ended => false,
        };
        tries && self.model.starts_from_slots()
    }

    /// Take the entries `read` up to the model's place, where they give its state; keep that they don't, or that they
    /// didn't read.
    fn take_history(&mut self, read: Result<Option<Replayed>, StoreError>) -> Result<(), StoreError> {
        let read = match read {
            Ok(read) => read,
            Err(e) => {
                // bytes that are away come: the next question asks for them again
                if !e.is_away() {
                    self.history = History::Failed;
                }
                return Err(e);
            }
        };
        let took = read.is_some_and(|r| r.refused.is_empty() && r.missing.is_empty() && self.model.take_history(r.model));
        self.history = if took { History::Unread } else { History::Ended };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Duration;

    use eventfull_core::{CallOwned, EditPathsOwned, PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned, TypedItemOwned};
    use exact_units::Bytes;

    use crate::{GatherOptions, ProjectFile, ProjectOptions};

    /// Fails a test that hangs; decides nothing else.
    const HANGS: Duration = Duration::from_secs(30);

    fn options() -> ProjectOptions {
        ProjectOptions {
            gather: GatherOptions { bytes_min: Bytes::new(0), times_min: 0, ..Default::default() },
            ..ProjectOptions::deterministic()
        }
    }

    /// A project of two edits, gathered, opened to write: its model lacks the edits' entries.
    fn gathered(dir: &std::path::Path) -> ProjectFile {
        let path = dir.join("p.wwt");
        let project = ProjectFile::create(&path, options()).expect("created");
        for n in 0..2 {
            let typed = TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![n] };
            let value = PathValueOwned {
                content: PathContentOwned::Typed(typed),
                runs: Vec::new(),
                blobs: Vec::new(),
            };
            let put = PutPathOwned { path: format!("data/{n}"), value, moved_from: None };
            let edits = vec![PathEditOwned::Put(put)];
            project.call(CallOwned::EditPaths(EditPathsOwned { edits })).expect("an edit");
        }
        project.close().expect("closed");
        ProjectFile::open(&path, options()).expect("opened")
    }

    /// A question that reads the entries waits for the project's writer without the model's lock, which the holder of the
    /// writer (a compact, a transfer) takes.
    #[test]
    fn a_question_beside_the_holder_of_the_writer_ends() {
        let root = tempfile::tempdir().expect("scratch");
        let project = Arc::new(gathered(root.path()));
        let (done, ends) = mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..50 {
                {
                    let w = &mut *project.inner().lock();
                    w.model = w.model.compacted();
                }
                let writer = project.inner().mux.writing("a test's");
                let start = Arc::new(Barrier::new(2));
                let ask = {
                    let (project, start) = (Arc::clone(&project), Arc::clone(&start));
                    move || {
                        start.wait();
                        project.undo_next()
                    }
                };
                let asked = std::thread::spawn(ask);
                start.wait();
                for _ in 0..1000 {
                    project.inner().with_model(|m| m.next_place());
                    std::thread::yield_now();
                }
                drop(writer);
                assert!(asked.join().expect("asked").is_some(), "an undo is offered");
            }
            done.send(()).expect("the test waits");
        });
        assert_eq!(ends.recv_timeout(HANGS), Ok(()), "neither waits for the other");
    }

    /// Entries that could not be read are not tried again at each question, but are by a call that needs them.
    #[cfg(unix)]
    #[test]
    fn a_failed_read_is_tried_again_by_a_call_alone() {
        let root = tempfile::tempdir().expect("scratch");
        let project = gathered(root.path());
        let (path, away) = (root.path().join("p.wwt"), root.path().join("away.wwt"));
        std::fs::rename(&path, &away).expect("moved");
        assert_eq!(project.undo_next(), None);
        assert!(!matches!(project.undo(), Err(crate::StoreError::Refused(_))), "the call says that it did not read");
        std::fs::rename(&away, &path).expect("moved back");
        assert_eq!(project.undo_next(), None, "not read again");
        project.undo().expect("read by the call");
        assert!(project.undo_next().is_some(), "every entry is held now");
    }
}
