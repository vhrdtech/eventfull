//! [Home]: the files of another PC in memory, as a [Transport] whose answers a test holds back.

use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use ww_tape_remote::{ChangeMark, Generation, ListedFile, Listing, Transport, TransportError};

/// What the home's files are and how it answers.
#[derive(Default)]
struct State {
    files: BTreeMap<String, Arc<Vec<u8>>>,
    mark: u64,
    /// The link is down: nothing is answered.
    down: bool,
    /// A fetch that starts at this offset or after it waits; none waits without it.
    held_from: Option<u64>,
    /// Fetches asked for, and those answered with bytes.
    asked: usize,
    answered: usize,
}

/// Another PC in memory; its clones are the same one.
#[derive(Clone, Default)]
pub struct Home(Arc<(Mutex<State>, Condvar)>);

impl Home {
    /// A home with every file in the folder `dir` and in the folders in it, as they are now.
    ///
    /// # Errors
    ///
    /// A file or folder could not be read.
    pub fn of_folder(dir: &Path) -> io::Result<Self> {
        let home = Self::default();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let within = path.strip_prefix(dir).map_err(io::Error::other)?;
                let parts: Vec<_> = within.iter().map(|p| p.to_string_lossy()).collect();
                home.put(&parts.join("/"), std::fs::read(&path)?);
            }
        }
        Ok(home)
    }

    /// Adds the closed file `name` that holds `bytes`.
    pub fn put(&self, name: &str, bytes: Vec<u8>) {
        self.change(|s| {
            s.files.insert(name.to_owned(), Arc::new(bytes));
            s.mark += 1;
        });
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.0.lock().expect("the home's lock is not poisoned")
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.0.1.notify_all();
    }

    /// Answers no fetch from now on.
    pub fn shut(&self) {
        self.hold_from(0);
    }

    /// Answers a fetch only when it starts before byte `offset` of its file; the others wait.
    pub fn hold_from(&self, offset: u64) {
        self.change(|s| s.held_from = Some(offset));
    }

    /// Answers every fetch, those that waited too.
    pub fn open_gate(&self) {
        self.change(|s| s.held_from = None);
    }

    /// Takes the link down or brings it back; [Link::set_down](crate::Link::set_down) also waits until it is known.
    pub fn set_down(&self, down: bool) {
        self.change(|s| s.down = down);
    }

    /// Fetches asked for so far.
    pub fn asked(&self) -> usize {
        self.lock().asked
    }

    /// Fetches answered with bytes so far.
    pub fn answered(&self) -> usize {
        self.lock().answered
    }

    /// Waits until more than `seen` fetches were asked for.
    ///
    /// # Panics
    ///
    /// They were not for [LONG](crate::LONG).
    pub fn wait_asked(&self, seen: usize) {
        let waited = self.0.1.wait_timeout_while(self.lock(), crate::LONG, |s| s.asked <= seen);
        let (state, late) = waited.expect("the home's lock is not poisoned");
        assert!(!late.timed_out(), "{} fetches asked for, not more than {seen}", state.asked);
    }
}

fn listing_of(state: &State) -> Listing {
    let files = state.files.iter().map(|(name, bytes)| ListedFile {
        name: name.clone(),
        generation: Generation::new(*b"1"),
        len: bytes.len() as u64,
        closed: true,
    });
    Listing { files: files.collect(), mark: ChangeMark(state.mark) }
}

/// `state` while the link is up.
fn up(state: MutexGuard<'_, State>) -> Result<MutexGuard<'_, State>, TransportError> {
    if state.down {
        return Err(TransportError::link("the link is down"));
    }
    Ok(state)
}

impl Transport for Home {
    fn list(&self) -> Result<Listing, TransportError> {
        Ok(listing_of(&*up(self.lock())?))
    }

    fn changed(&self, seen: ChangeMark, at_most: Duration) -> Result<Option<Listing>, TransportError> {
        let waited = self.0.1.wait_timeout_while(self.lock(), at_most, |s| s.mark == seen.0 && !s.down);
        let state = up(waited.expect("the home's lock is not poisoned").0)?;
        Ok((state.mark != seen.0).then(|| listing_of(&state)))
    }

    fn fetch(&self, name: &str, _generation: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        self.change(|s| s.asked += 1);
        let held = |s: &mut State| !s.down && s.held_from.is_some_and(|from| range.start >= from);
        let waited = self.0.1.wait_while(self.lock(), held);
        let mut state = up(waited.expect("the home's lock is not poisoned"))?;
        let bytes = state.files.get(name).cloned().ok_or(TransportError::Gone)?;
        let within = usize::try_from(range.start).ok().zip(usize::try_from(range.end).ok());
        let part = within.and_then(|(from, to)| bytes.get(from..to)).ok_or(TransportError::Gone)?;
        state.answered += 1;
        drop(state);
        out.extend_from_slice(part);
        Ok(())
    }
}
