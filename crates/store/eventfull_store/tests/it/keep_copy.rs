//! A copy of a project whose track has a keep rule, as a copier makes it beside the writer (CORE-277): a piece file stays in it
//! until it has the entry that names the file.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eventfull_core::{CallOwned, KeptSpan, KeptStretchOwned, NamedByOwned, RunId};
use eventfull_store::{
    FileStat, FileSystem, FollowChain, HoleWhy, Listing, MapTape, Measure, Measured, Store, StoreFile, StoreFiles, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{FollowError, FollowFrom, FollowOptions};

use crate::common::{self, W};
use crate::keep_lost::{open, open_read, pieces};
use crate::keep_window::{MIB, begin, push, read, rx_id, set, window_on_disk};

/// What `look` gives once it gives something: another thread works for it.
fn until<T>(mut look: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(found) = look() {
            return found;
        }
        std::thread::yield_now();
    }
}

/// How often something is to happen, and what.
type Then = (u32, Box<dyn FnMut() + Send>);

/// The file system, and what happens as the folder of a track is looked at after the project file was.
#[derive(Clone, Default)]
struct Between {
    /// Whether the project file was looked at, and what is to happen and how often
    plan: Arc<Mutex<(bool, Option<Then>)>>,
    project: PathBuf,
}

impl core::fmt::Debug for Between {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Between").field("project", &self.project).finish_non_exhaustive()
    }
}

impl Between {
    fn plan(&self, times: u32, then: impl FnMut() + Send + 'static) {
        *self.plan.lock().expect("no panic") = (false, Some((times, Box::new(then))));
    }

    fn looked_at(&self, path: &Path) {
        let mut plan = self.plan.lock().expect("no panic");
        plan.0 |= path == self.project;
        let due = if plan.0 && path != self.project { plan.1.take() } else { None };
        drop(plan);
        if let Some((times, mut then)) = due {
            then();
            if times > 1 {
                // again once the project file was looked at again
                *self.plan.lock().expect("no panic") = (false, Some((times - 1, then)));
            }
        }
    }

    fn is_done(&self) -> bool {
        self.plan.lock().expect("no panic").1.is_none()
    }
}

impl StoreFiles for Between {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        FileSystem.open(path)
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        self.looked_at(path);
        StoreFiles::stat(&FileSystem, path)
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        self.looked_at(dir);
        FileSystem.list(dir)
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystem.canonical(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        FileSystem.follow(path, options, from)
    }

    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, ww_tape_fs::mapped::MapError> {
        FileSystem.map(path)
    }

    fn name(&self) -> &'static str {
        "the file system, with something between two looks"
    }
}

/// A copy of a project as a copier keeps it: what each measure tells is added, and a file it tells no more goes.
pub(crate) struct Copier {
    from: PathBuf,
    to: PathBuf,
    held: BTreeMap<PathBuf, u64>,
    /// Past the last item it had or told of so far
    reached: u64,
}

impl Copier {
    pub(crate) fn new(from: &Path, to: &Path) -> Self {
        Self {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            held: BTreeMap::new(),
            reached: 0,
        }
    }

    pub(crate) fn take(&mut self, measured: &Measured) {
        let mut now = BTreeMap::new();
        // the stream files first, then the project file
        for end in measured.streams.iter().chain(&measured.project) {
            let place = end.path.strip_prefix(&self.from).expect("under it").to_path_buf();
            let had = self.held.get(&place).copied().unwrap_or(0);
            if had < end.end {
                let bytes = std::fs::read(&end.path).expect("a file with more to copy is there");
                let to = self.to.join(&place);
                std::fs::create_dir_all(to.parent().expect("a folder")).expect("made");
                let to_end = usize::try_from(end.end).expect("small");
                std::fs::write(to, bytes.get(..to_end).expect("the bytes told")).expect("copied");
            }
            now.insert(place, end.end);
        }
        for place in self.held.keys().filter(|p| !now.contains_key(*p)) {
            std::fs::remove_file(self.to.join(place)).expect("removed");
        }
        self.held = now;
    }

    /// Each item that the copy had or has is there, or an entry says by which rule it went; how many went.
    fn is_whole(&mut self) -> u64 {
        let reader = open_read(&self.to);
        let (items, holes) = read(&reader);
        let went = |h: &HoleWhy| match h {
            HoleWhy::Dropped(h) => h.items,
            why => panic!("nothing is missing for another reason: {why:?}"),
        };
        let mut gone: Vec<(u64, u64)> = holes.iter().map(went).collect();
        gone.sort_unstable();
        let mut next = 0;
        for n in items {
            while next < n {
                let hole = gone.iter().find(|(from, to)| (*from..*to).contains(&next));
                next = hole.unwrap_or_else(|| panic!("item {next} is in no hole of {gone:?}")).1;
            }
            assert_eq!(n, next, "in order");
            next += 1;
        }
        let end = gone.last().map_or(next, |(_, to)| next.max(*to));
        assert!(end >= self.reached, "items {end}..{} went without a word", self.reached);
        self.reached = end;
        gone.iter().map(|(from, to)| to - from).sum()
    }
}

fn keep(store: &Store, run: RunId, (from, to): (i64, i64)) {
    let span = TickSpan::new(Tick(from), Tick(to)).expect("a span");
    let stretch = KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track: rx_id(), span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    };
    store.call(CallOwned::KeptStretch(stretch)).expect("kept");
}

/// Files that go between the looks at the project file and at their folder: the copy keeps them until it has their entry. So also
/// where they came since the last measure, or none was made, and where more go each time the measure begins again: five times.
#[test]
fn a_copy_lets_no_file_go_before_it_has_its_entry() {
    for (first, before, times) in [(true, 0, 1), (true, 6000, 1), (false, 6000, 1), (true, 6000, 5)] {
        let (root, copy) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
        let store = open(root.path());
        let mut w: W<StoreWriter> = begin(&store);
        let run = w.id();
        set(&store, run, rx_id(), Some(window_on_disk(None, Some(3 * MIB))));
        keep(&store, run, (10_000, 11_000));
        push(&mut w, 0, 2500);
        w.seal_all().expect("sealed");
        let project = common::project_path(root.path());
        let files = Between { project: project.clone(), ..Between::default() };
        let mut measure = Measure::over(Arc::new(files.clone()), &project, 10);
        let mut copier = Copier::new(root.path(), copy.path());
        if first {
            copier.take(&measure.measure().expect("measured"));
            assert_eq!(copier.is_whole(), 0);
        }
        push(&mut w, 2500, 2500 + before);
        let w = Arc::new(Mutex::new(w));
        let (writer, path) = (Arc::clone(&w), root.path().to_path_buf());
        let mut from = 2500 + before;
        files.plan(times, move || {
            let newest = *pieces(&path, run).last().expect("pieces");
            let mut w = writer.lock().expect("no panic");
            push(&mut w, from, from + 6500);
            from += 6500;
            w.seal_all().expect("sealed");
            // of those there before, all go but the one or two that hold what is kept
            until(|| {
                let left = pieces(&path, run).into_iter().filter(|p| *p <= newest).count();
                (left <= 2).then_some(())
            });
        });
        copier.take(&measure.measure().expect("measured"));
        assert!(files.is_done(), "it happened");
        copier.is_whole();
        copier.take(&measure.measure().expect("measured"));
        assert!(copier.is_whole() > 3000, "the next one lets them go");
        drop(w);
    }
}
