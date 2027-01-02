//! Changes of the paths below a folder, told once and in order (CORE-238).
//!
//! The project tells its watches of each entry right after it is written, or read in a store open to read, before the
//! store's subscribers wake. A [PathWatch] keeps the newest change of each path until it is asked, so what a slow one
//! holds is bounded by the names under its folder, not by the changes.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_core::{CallOwned, EntryRef, PathEditOwned, ProjectModel};

use crate::Store;
use crate::hidden::Hidden;
use crate::marks::Marks;
use crate::notify::Signal;
use crate::store::Inner;
use crate::sync::Mutex;

/// A change of one path: a value put, replaced or removed, by an edit or by the undo or redo of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathChange {
    pub path: String,
    /// The entry that did it: for an undo the undo, not the edit it takes back.
    ///
    /// One exception, in a store open to read whose file another process compacted: what changed over that is told by
    /// comparison, by the entry in force that put or removed the value, so where an undo did it by an older edit. Where the
    /// new file tells no removal, it is the entry that had put the value.
    pub by: EntryRef,
    /// Whether there is a value after it
    pub has_value: bool,
}

/// The changes of the paths below a folder from its start on ([Store::watch_paths]).
///
/// It wakes as every subscriber of the store does, so also for changes that are no path's: a look then finds nothing.
pub struct PathWatch {
    signal: Arc<Signal>,
    kept: Arc<Kept>,
    store: Hidden<Weak<Inner>>,
}

impl PathWatch {
    /// The changes since the last look, in the order of the entries, those of one entry in the order it made them; empty
    /// when there are none.
    ///
    /// A path changed several times is told once, by its newest change and at that one's place. The changes of one entry
    /// are never told in two looks. Never blocks on a writer.
    pub fn poll(&mut self) -> Vec<PathChange> {
        // before the look: a change after it raises the flag again
        self.signal.take();
        self.kept.take()
    }

    /// Wait until the store changes or `timeout` is over, then as [Self::poll].
    pub fn wait(&mut self, timeout: Duration) -> Vec<PathChange> {
        self.signal.wait(timeout);
        self.kept.take()
    }

    /// Run `f` on the writing thread at the first change of the store after each look (an egui repaint request); it must
    /// not block.
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        self.signal.on_raise(Arc::new(f));
    }

    /// Ready with what [Self::poll] gives once that is not empty, Pending until then, `cx`'s task woken; none once the
    /// store is gone and every change told. Cancel-safe. One task waits at a time: the newest.
    pub fn poll_changed(&mut self, cx: &mut Context<'_>) -> Poll<Option<Vec<PathChange>>> {
        loop {
            // asked before the look: a store gone after it raises the flag
            let is_gone = self.store.strong_count() == 0;
            let changes = self.poll();
            if !changes.is_empty() {
                return Poll::Ready(Some(changes));
            }
            if is_gone {
                return Poll::Ready(None);
            }
            self.signal.set_task(cx.waker());
            // a raise between the look and the store of the task is seen here
            if !self.signal.is_raised() && self.store.strong_count() > 0 {
                return Poll::Pending;
            }
        }
    }
}

impl Store {
    /// Watch the paths in folder `folder` and the folders in it, `data` or `files/bench`, and the path of that name itself;
    /// every path of the project for an empty name. The watch hears of the changes made from now on, in a store open to read
    /// of those it reads from now on.
    pub fn watch_paths(&self, folder: &str) -> PathWatch {
        let signal = self.inner.hub.subscribe();
        // a new subscriber starts raised, and this one has nothing to see; cleared before the watch is known, so a change
        // it hears of raises the flag after
        signal.take();
        PathWatch {
            signal,
            kept: self.inner.project.inner().path_watches.add(folder),
            store: Arc::downgrade(&self.inner).into(),
        }
    }
}

/// What a watch was told and not asked for yet.
#[derive(Debug)]
struct Kept {
    /// Without a `/` at its end; empty for every path
    folder: String,
    changes: Mutex<Changes>,
}

/// The newest change of each path, with its place among all told.
#[derive(Debug, Default)]
struct Changes {
    told: u64,
    newest: BTreeMap<String, (u64, EntryRef, bool)>,
}

impl Kept {
    fn covers(&self, path: &str) -> bool {
        let rest = path.strip_prefix(self.folder.as_str());
        self.folder.is_empty() || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Keep those of `changes` below the folder, under one lock: a look has all of them or none.
    fn tell(&self, changes: &[PathChange]) {
        let mut kept = self.changes.held("no panic holds a watch's changes");
        for c in changes.iter().filter(|c| self.covers(&c.path)) {
            let place = kept.told;
            kept.told += 1;
            kept.newest.insert(c.path.clone(), (place, c.by, c.has_value));
        }
    }

    fn take(&self) -> Vec<PathChange> {
        let newest = std::mem::take(&mut self.changes.held("no panic holds a watch's changes").newest);
        let mut changes: Vec<_> = newest.into_iter().collect();
        changes.sort_unstable_by_key(|(_, (place, ..))| *place);
        let told = changes.into_iter().map(|(path, (_, by, has_value))| PathChange { path, by, has_value });
        told.collect()
    }
}

/// The watches of a project. Each call is made with the model's lock held, so the entries are told in their order.
#[derive(Debug)]
pub(crate) struct Watches(Mutex<Watching>);

#[derive(Debug, Default)]
struct Watching {
    watches: Vec<Weak<Kept>>,
    /// The model is being read again from the start of another file: each path that had a value before, with the entry that
    /// put it. Nothing is told until it is read
    before: Option<BTreeMap<String, EntryRef>>,
}

impl Watching {
    /// The watches still held; the others are let go.
    fn held(&mut self) -> Vec<Arc<Kept>> {
        self.watches.retain(|w| w.strong_count() > 0);
        self.watches.iter().filter_map(Weak::upgrade).collect()
    }
}

impl Watches {
    /// Those of a project with `marks`: none yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("path_watches"), Watching::default()))
    }

    fn add(&self, folder: &str) -> Arc<Kept> {
        let folder = folder.trim_end_matches('/').to_owned();
        let kept = Arc::new(Kept {
            folder,
            changes: Mutex::new(self.0.marks().lock("path_watch.changes"), Default::default()),
        });
        let mut watching = self.0.held("no panic holds the path watches");
        watching.watches.retain(|w| w.strong_count() > 0);
        watching.watches.push(Arc::downgrade(&kept));
        kept
    }

    /// Entry `at` was applied to `model`, and `inverse` undoes it: the paths `inverse` puts back are those it changed, the
    /// last one first.
    pub(crate) fn tell(&self, model: &ProjectModel, at: EntryRef, inverse: &[CallOwned]) {
        let mut paths = inverse.iter().flat_map(CallOwned::path_edits).filter_map(PathEditOwned::path).rev().peekable();
        if paths.peek().is_none() {
            return;
        }
        let watches = {
            let mut watching = self.0.held("no panic holds the path watches");
            if watching.before.is_some() {
                return;
            }
            watching.held()
        };
        if watches.is_empty() {
            return;
        }
        let change = |path: &str| PathChange {
            path: path.to_owned(),
            by: at,
            has_value: model.state.paths.contains_key(path),
        };
        let changes: Vec<PathChange> = paths.map(change).collect();
        for w in watches {
            w.tell(&changes);
        }
    }

    /// `model` is about to be let go and read again from another file, which a compact by another process made: its entries
    /// come again or are gone, so they are told by comparison once it is read ([Self::caught_up]).
    pub(crate) fn start_over(&self, model: &ProjectModel) {
        let mut watching = self.0.held("no panic holds the path watches");
        // kept with no watch too: one that starts during the read must not hear every entry of the new file
        if watching.before.is_none() {
            let put_by = values_by(model).into_iter().map(|(path, (_, by))| (path, by));
            watching.before = Some(put_by.collect());
        }
    }

    /// `model` is read to the end of its file: after [Self::start_over], tell what differs. A path without a value whose
    /// removal the file no longer tells is told by the entry that had put the value.
    pub(crate) fn caught_up(&self, model: &ProjectModel) {
        let (watches, before) = {
            let mut watching = self.0.held("no panic holds the path watches");
            let Some(before) = watching.before.take() else { return };
            (watching.held(), before)
        };
        let now = values_by(model);
        let mut changes: Vec<(u64, PathChange)> = Vec::new();
        for (path, put_by) in &before {
            if !now.contains_key(path) {
                let (place, by) = model.path_versions(path).last().map_or((0, *put_by), |v| (v.by.place, v.by.at));
                changes.push((place, PathChange { path: path.clone(), by, has_value: false }));
            }
        }
        for (path, (place, by)) in now {
            if before.get(&path) != Some(&by) {
                changes.push((place, PathChange { path, by, has_value: true }));
            }
        }
        changes.sort_by_key(|(place, _)| *place);
        let changes: Vec<PathChange> = changes.into_iter().map(|(_, c)| c).collect();
        for w in watches {
            w.tell(&changes);
        }
    }
}

/// Each path of `model` that has a value, with the place and the name of the entry in force that put it.
fn values_by(model: &ProjectModel) -> BTreeMap<String, (u64, EntryRef)> {
    let newest = |path: &String| model.path_versions(path).last().map(|v| (path.clone(), (v.by.place, v.by.at)));
    model.state.paths.keys().filter_map(newest).collect()
}

#[cfg(test)]
mod tests {
    use eventfull_core::{Actor, ActorId, EditPathsOwned, PathContentOwned, PathValueOwned, ProjectId, PutPathOwned, Tick, TypedItemOwned};

    use super::*;

    /// Put a value at `path` in `model`: the entry and what undoes it.
    fn put(model: &mut ProjectModel, path: &str) -> (EntryRef, Vec<CallOwned>) {
        let typed = TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![1] };
        let value = PathValueOwned {
            content: PathContentOwned::Typed(typed),
            runs: Vec::new(),
            blobs: Vec::new(),
        };
        let put = PathEditOwned::Put(PutPathOwned { path: path.into(), value, moved_from: None });
        let call = CallOwned::EditPaths(EditPathsOwned { edits: vec![put] });
        model.apply(Tick(0), Actor { id: ActorId(0), session: 0 }, &call).expect("applied")
    }

    fn change(path: &str, by: EntryRef) -> PathChange {
        PathChange { path: path.into(), by, has_value: true }
    }

    #[test]
    fn a_dropped_watch_is_let_go_at_the_next_change() {
        let mut model = ProjectModel::new(ProjectId([0; 16]));
        let (at, inverse) = put(&mut model, "data/a");
        let watches = Watches::new(Marks::On);
        let (dropped, held) = (watches.add("data"), watches.add("data"));
        drop(dropped);
        watches.tell(&model, at, &inverse);
        assert_eq!(watches.0.held("not poisoned").watches.len(), 1);
        assert_eq!(held.take(), [change("data/a", at)]);
    }

    /// Another process compacted the file, and nobody watched when its read began (CORE-238).
    #[test]
    fn a_watch_started_while_a_file_is_read_again_hears_only_what_differs() {
        let project = ProjectId([0; 16]);
        let mut old = ProjectModel::new(project);
        put(&mut old, "data/a");
        let watches = Watches::new(Marks::On);
        watches.start_over(&old);

        let mut new = ProjectModel::new(project);
        let watch = watches.add("data");
        let (at, inverse) = put(&mut new, "data/a");
        watches.tell(&new, at, &inverse);
        assert_eq!(watch.take(), [], "nothing is told before the file is read");
        let (later, inverse) = put(&mut new, "data/b");
        watches.tell(&new, later, &inverse);
        watches.caught_up(&new);
        assert_eq!(watch.take(), [change("data/b", later)], "the entry that comes again is no change");
        let (last, inverse) = put(&mut new, "data/a");
        watches.tell(&new, last, &inverse);
        assert_eq!(watch.take(), [change("data/a", last)], "told as ever after");
    }

    #[test]
    fn a_folder_covers_its_paths_and_its_own_name() {
        let kept = |folder: &str| Watches::new(Marks::On).add(folder);
        assert!(kept("files/a").covers("files/a/b/c"));
        assert!(kept("files/a/").covers("files/a"));
        assert!(!kept("files/a").covers("files/ab"));
        assert!(!kept("files/a").covers("files"));
        assert!(kept("").covers("settings/x"));
    }
}
