//! What each view asked another PC for and did not get yet ([FolderView]), so that no view asks for a byte twice and each
//! knows when something it lacks came.
//!
//! The crate under it keeps the same list, for its requests, and does not tell of it: it names the file whose bytes came
//! and no range. [Noted] notes the ranges each fetching thread was given; the news of them comes on that thread.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::ThreadId;
use std::time::Duration;

use eventfull_store::SourceView;
use ww_tape_remote::{BLOCK_LEN, ChangeMark, Generation, Listing, News, RemoteFile, Transport, TransportError, View};

use crate::number_of;

/// Every byte of a file.
const WHOLE: Range<u64> = 0..u64::MAX;

/// Bytes of a file, as ranges that do not overlap: where each starts, and its end.
#[derive(Debug, Default)]
struct Spans(BTreeMap<u64, u64>);

impl Spans {
    /// The parts of `range` that are in none, in order.
    fn gaps(&self, range: &Range<u64>) -> Vec<Range<u64>> {
        let mut out = Vec::new();
        let mut at = range.start;
        if let Some((_, end)) = self.0.range(..=at).next_back() {
            at = at.max(*end);
        }
        for (start, end) in self.0.range(at..range.end.max(at)) {
            if at < *start {
                out.push(at..*start);
            }
            at = *end;
        }
        if at < range.end {
            out.push(at..range.end);
        }
        out
    }

    /// Take `range` in; the parts of it that were in none.
    fn add(&mut self, range: &Range<u64>) -> Vec<Range<u64>> {
        let gaps = self.gaps(range);
        self.0.extend(gaps.iter().map(|g| (g.start, g.end)));
        gaps
    }

    /// Let go of the bytes `range`; whether any of them was in.
    fn cut(&mut self, range: &Range<u64>) -> bool {
        if range.is_empty() {
            return false;
        }
        let before = self.0.range(..range.start).next_back().filter(|(_, end)| **end > range.start);
        let first = before.map_or(range.start, |(start, _)| *start);
        let met: Vec<(u64, u64)> = self.0.range(first..range.end.max(first)).map(|(s, e)| (*s, *e)).collect();
        for (start, end) in &met {
            self.0.remove(start);
            if *start < range.start {
                self.0.insert(*start, range.start);
            }
            if *end > range.end {
                self.0.insert(range.end, *end);
            }
        }
        !met.is_empty()
    }

    /// The parts of `range` that are in, in order.
    fn within(&self, range: &Range<u64>) -> Vec<Range<u64>> {
        if range.is_empty() {
            return Vec::new();
        }
        let before = self.0.range(..range.start).next_back().filter(|(_, end)| **end > range.start);
        let first = before.map_or(range.start, |(start, _)| *start);
        let met = self.0.range(first..range.end.max(first));
        met.map(|(start, end)| *start.max(&range.start)..*end.min(&range.end)).collect()
    }
}

/// What a view lacks of one file.
struct FileWants {
    /// Open for as long as bytes of it are on their way: those of a file nobody holds are not fetched.
    file: RemoteFile,
    spans: Spans,
}

/// What a [ReadView](eventfull_store::ReadView) asked a folder for.
///
/// No handle of a file is dropped and nothing is asked of the folder while the lock is held: either may tell news on this
/// thread, which takes the lock.
pub(crate) struct FolderView {
    view: View,
    /// By [number_of] the file.
    wants: Mutex<BTreeMap<u64, FileWants>>,
    /// The names of files of which bytes the reader missed are here, their news still to be told: it counts for the view
    untold: Mutex<BTreeSet<String>>,
    /// [SourceView::answered]
    answered: AtomicU64,
    /// [Views::told], and what it was when the reader last asked for [SourceView::answered].
    told: Arc<AtomicU64>,
    looked: AtomicU64,
}

impl FolderView {
    pub(crate) fn view(&self) -> &View {
        &self.view
    }

    fn wants(&self) -> MutexGuard<'_, BTreeMap<u64, FileWants>> {
        // no call that may panic is made with it held
        self.wants.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [Views::told] when the reader last began to read: what it found missing since may have come before it asks.
    pub(crate) fn looked(&self) -> u64 {
        self.looked.load(Ordering::SeqCst)
    }

    /// [SourceView::answered], with no look noted.
    pub(crate) fn answers(&self) -> u64 {
        self.answered.load(Ordering::Acquire)
    }

    fn answer(&self) {
        self.answered.fetch_add(1, Ordering::Release);
    }

    fn untold(&self) -> MutexGuard<'_, BTreeSet<String>> {
        // no call that may panic is made with it held
        self.untold.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take in that the view wants `ranges` of `file`, numbered `no`; the parts that are not here and that it did not want
    /// before. `told` is [Views::told] of `views` from before the reader looked what is here.
    pub(crate) fn want(&self, no: u64, file: &RemoteFile, ranges: &[Range<u64>], (views, told): (&Views, u64)) -> Vec<Range<u64>> {
        let new: Vec<Range<u64>> = {
            let wants = self.wants();
            match wants.get(&no) {
                Some(of) => ranges.iter().flat_map(|r| of.spans.gaps(r)).collect(),
                None => ranges.to_vec(),
            }
        };
        let (here, away): (Vec<Range<u64>>, Vec<Range<u64>>) = new.iter().flat_map(in_blocks).partition(|r| file.is_here(r.clone()));
        if !here.is_empty() {
            // bytes are here a little before their news: whoever was told of them by now did not find this view
            let is_untold = views.is_untold(no, &here);
            if is_untold {
                self.untold().insert(file.name().to_owned());
            }
            // asked last: news told since then finds the name noted
            if views.told() != told {
                self.untold().remove(file.name());
                self.answer();
            }
        }
        if away.is_empty() {
            return away;
        }
        let mut wants = self.wants();
        let of = wants.entry(no).or_insert_with(|| FileWants { file: file.clone(), spans: Spans::default() });
        let mut added: Vec<Range<u64>> = Vec::new();
        for part in away.iter().flat_map(|r| of.spans.add(r)) {
            match added.last_mut() {
                Some(last) if last.end == part.start => last.end = part.end,
                _ => added.push(part),
            }
        }
        added
    }

    /// Take back that the view wants `ranges` of file `no`: they were not asked for.
    pub(crate) fn unwant(&self, no: u64, ranges: &[Range<u64>]) {
        let mut wants = self.wants();
        let Some(of) = wants.get_mut(&no) else { return };
        for range in ranges {
            of.spans.cut(range);
        }
        let done = of.spans.0.is_empty().then(|| wants.remove(&no)).flatten();
        drop(wants);
        drop(done);
    }

    /// Take in that the bytes `ranges` of file `no` are not on their way to this view any more: here, or given up.
    pub(crate) fn settle(&self, no: u64, ranges: &[Range<u64>]) {
        let mut wants = self.wants();
        let Some(of) = wants.get_mut(&no) else { return };
        let mut met = false;
        for range in ranges {
            met |= of.spans.cut(range);
        }
        let done = of.spans.0.is_empty().then(|| wants.remove(&no)).flatten();
        drop(wants);
        drop(done);
        if met {
            self.answer();
        }
    }

    /// The files named `name` the view lacks bytes of.
    fn named(&self, name: &str) -> Vec<(u64, RemoteFile)> {
        let wants = self.wants();
        let named = wants.iter().filter(|(_, of)| of.file.name() == name);
        named.map(|(no, of)| (*no, of.file.clone())).collect()
    }

    /// The bytes among `range` of file `no` the view lacks, and the file.
    fn lacked(&self, no: u64, range: &Range<u64>) -> Option<(RemoteFile, Vec<Range<u64>>)> {
        let wants = self.wants();
        let of = wants.get(&no)?;
        Some((of.file.clone(), of.spans.within(range)))
    }

    /// Settle what is here of the bytes among `range` of file `no` the view lacks; whether any was.
    pub(crate) fn look(&self, no: u64, range: &Range<u64>) -> bool {
        let Some((file, lacked)) = self.lacked(no, range) else {
            return false;
        };
        let here: Vec<Range<u64>> = lacked.iter().flat_map(in_blocks).filter(|r| file.is_here(r.clone())).collect();
        self.settle(no, &here);
        !here.is_empty()
    }

    /// Settle what the other PC gives no more of the files named `name`.
    fn drop_refused(&self, name: &str) {
        for (no, file) in self.named(name) {
            let Some((_, lacked)) = self.lacked(no, &WHOLE) else { continue };
            if file.ask_ranges(&self.view, &lacked).is_err() {
                self.settle(no, &lacked);
            }
        }
    }
}

impl SourceView for FolderView {
    fn renew(&self) {
        self.untold().clear();
        let gone = std::mem::take(&mut *self.wants());
        self.view.renew();
        drop(gone);
        self.answer();
    }

    fn answered(&self) -> u64 {
        self.looked.store(self.told.load(Ordering::SeqCst), Ordering::SeqCst);
        self.answered.load(Ordering::Acquire)
    }
}

/// The ranges of file `file`, named `name`, a thread fetched last.
struct Fetched {
    by: ThreadId,
    file: u64,
    name: String,
    ranges: Vec<Range<u64>>,
    /// Whether the thread told news since
    is_told: bool,
}

/// The views of a folder, and what its threads fetched for them.
#[derive(Default)]
pub(crate) struct Views {
    views: Mutex<Vec<Weak<FolderView>>>,
    /// One for each thread at most
    fetched: Mutex<Vec<Fetched>>,
    /// Counts the news, each before a view hears of it
    told: Arc<AtomicU64>,
}

impl Views {
    pub(crate) fn add(&self, view: View) -> Arc<FolderView> {
        let made = Arc::new(FolderView {
            view,
            wants: Mutex::default(),
            untold: Mutex::default(),
            answered: AtomicU64::new(0),
            told: Arc::clone(&self.told),
            looked: AtomicU64::new(self.told()),
        });
        let mut views = self.views.lock().unwrap_or_else(PoisonError::into_inner);
        views.push(Arc::downgrade(&made));
        made
    }

    /// Changes before a view hears of bytes that came: where it did since a look whether bytes are here, they are looked
    /// for again once the view is noted to want them.
    pub(crate) fn told(&self) -> u64 {
        self.told.load(Ordering::SeqCst)
    }

    /// Keep that this thread fetched `ranges` of the file `name` at `generation`.
    fn note(&self, name: &str, generation: &Generation, ranges: &[Range<u64>]) {
        let by = std::thread::current().id();
        let of = Fetched {
            by,
            file: number_of(name, generation.as_bytes()),
            name: name.to_owned(),
            ranges: ranges.to_vec(),
            is_told: false,
        };
        let mut fetched = self.fetched();
        fetched.retain(|f| f.by != by);
        fetched.push(of);
    }

    fn fetched(&self) -> MutexGuard<'_, Vec<Fetched>> {
        // no call that may panic is made with it held
        self.fetched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether some of the bytes `ranges` of file `no` were fetched and their news may still be to come. Of a fetch that
    /// failed after its bytes came it says so until the thread's next one.
    fn is_untold(&self, no: u64, ranges: &[Range<u64>]) -> bool {
        let meets = |f: &Fetched| f.ranges.iter().map(whole_blocks).any(|b| ranges.iter().any(|r| r.start < b.end && b.start < r.end));
        self.fetched().iter().any(|f| !f.is_told && f.file == no && meets(f))
    }

    /// The file of name `name` this thread fetched last, and the blocks its ranges lie in: their news is told now.
    fn told_of(&self, name: &str) -> Option<(u64, Vec<Range<u64>>)> {
        let by = std::thread::current().id();
        let mut fetched = self.fetched();
        let of = fetched.iter_mut().find(|f| f.by == by && f.name == name)?;
        of.is_told = true;
        Some((of.file, of.ranges.iter().map(whole_blocks).collect()))
    }

    /// Take in `news`, told on the thread that brought it.
    pub(crate) fn hear(&self, news: &News) {
        self.told.fetch_add(1, Ordering::SeqCst);
        let mut live: Vec<Arc<FolderView>> = Vec::new();
        {
            let mut views = self.views.lock().unwrap_or_else(PoisonError::into_inner);
            views.retain(|v| v.upgrade().map(|v| live.push(v)).is_some());
        }
        match news {
            News::Arrived(name) => {
                let (no, blocks) = self.told_of(name).unwrap_or_default();
                live.iter().filter(|v| v.untold().remove(name)).for_each(|v| v.answer());
                let found = live.iter().flat_map(|v| blocks.iter().map(|b| v.look(no, b))).fold(false, |any, is| any | is);
                if !found {
                    // it may be bytes that were not fetched, such as what another process keeps in the cache
                    for v in &live {
                        for (no, _) in v.named(name) {
                            v.look(no, &WHOLE);
                        }
                    }
                }
            }
            News::Changed(name) => live.iter().for_each(|v| {
                v.drop_refused(name);
                v.answer();
            }),
            // the files or the link changed: what reads may go on is not known
            _ => live.iter().for_each(|v| v.answer()),
        }
    }
}

/// The blocks `range` lies in.
fn whole_blocks(range: &Range<u64>) -> Range<u64> {
    let block = BLOCK_LEN.get();
    range.start - range.start % block..range.end.div_ceil(block).saturating_mul(block)
}

/// `range` cut where the blocks of a file meet.
pub(crate) fn in_blocks(range: &Range<u64>) -> impl Iterator<Item = Range<u64>> + use<> {
    let (mut at, end) = (range.start, range.end);
    let block = BLOCK_LEN.get();
    std::iter::from_fn(move || {
        let next = (at - at % block).saturating_add(block).min(end);
        let part = at..next;
        (at < end).then(|| {
            at = next;
            part
        })
    })
}

/// A transport that notes what each thread fetched.
pub(crate) struct Noted<T> {
    pub(crate) transport: T,
    pub(crate) views: Arc<Views>,
}

impl<T: Transport> Transport for Noted<T> {
    fn list(&self) -> Result<Listing, TransportError> {
        self.transport.list()
    }

    fn changed(&self, seen: ChangeMark, at_most: Duration) -> Result<Option<Listing>, TransportError> {
        self.transport.changed(seen, at_most)
    }

    fn fetch(&self, name: &str, generation: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        self.transport.fetch(name, generation, range.clone(), out)?;
        self.views.note(name, generation, &[range]);
        Ok(())
    }

    fn ranges_max(&self) -> usize {
        self.transport.ranges_max()
    }

    fn fetch_ranges(
        &self,
        name: &str,
        generation: &Generation,
        ranges: &[Range<u64>],
        out: &mut Vec<Vec<u8>>,
    ) -> Result<(), TransportError> {
        self.transport.fetch_ranges(name, generation, ranges, out)?;
        self.views.note(name, generation, ranges);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes that are here before their news is told, asked for in between by a view that missed them: it hears of them, once.
    #[cfg(feature = "fakes")]
    #[test]
    fn a_view_that_asks_just_before_the_news_hears_of_it() {
        use std::sync::mpsc::channel;

        use ww_tape_remote::{BlockCache, Reading, RemoteFolder, RemoteOptions};

        use crate::fake::{FakeHome, LONG};

        let scratch = tempfile::tempdir().expect("scratch");
        let (at_home, cache) = (scratch.path().join("home"), scratch.path().join("cache"));
        std::fs::create_dir(&at_home).expect("a folder");
        std::fs::write(at_home.join("a"), [7; 1000]).expect("a file");
        let cache = BlockCache::open(&cache, exact_units::Bytes::new(1 << 30)).expect("a cache");
        let views = Arc::new(Views::default());
        let (tell, news) = channel();
        // the test tells the views of the news itself
        let options = RemoteOptions {
            on_news: Some(Arc::new(move |n: &News| _ = tell.send(n.clone()))),
            ..RemoteOptions::default()
        };
        let noted = Noted {
            transport: FakeHome::of(&at_home).expect("read"),
            views: Arc::clone(&views),
        };
        let folder = RemoteFolder::open(noted, &cache, options).expect("a PC in memory");
        let file = folder.file("a", Reading::Wait(LONG)).expect("listed");
        let no = number_of("a", file.generation().as_bytes());
        let (view, other) = (views.add(folder.view()), views.add(folder.view()));

        let (range, told) = (0..100, views.told());
        assert!(!file.is_here(range.clone()), "missed");
        file.ask_ranges(other.view(), std::slice::from_ref(&range)).expect("asked");
        let came = std::iter::from_fn(|| news.recv_timeout(LONG).ok())
            .find(|n| matches!(n, News::Arrived(_)))
            .expect("they come");
        assert!(file.is_here(range.clone()));

        assert!(view.want(no, &file, std::slice::from_ref(&range), (&views, told)).is_empty(), "nothing to ask for");
        assert_eq!(view.answers(), 0, "the news is still to come");
        views.hear(&came);
        assert_eq!(view.answers(), 1);
        views.hear(&came);
        assert_eq!(view.answers(), 1, "other news is not for it");
    }

    /// Against a set of bytes, over ranges of a small file.
    #[test]
    fn spans_hold_the_bytes_added_and_not_cut() {
        let mut x = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = |below: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % below
        };
        for _ in 0..300 {
            let (mut spans, mut held) = (Spans::default(), std::collections::BTreeSet::new());
            for _ in 0..20 {
                let start = random(64);
                let range = start..start + random(20);
                if random(3) > 0 {
                    let new: Vec<u64> = spans.add(&range).into_iter().flatten().collect();
                    let want: Vec<u64> = range.clone().filter(|b| !held.contains(b)).collect();
                    assert_eq!(new, want, "{range:?}");
                    held.extend(range);
                } else {
                    let met = spans.cut(&range);
                    assert_eq!(met, range.clone().any(|b| held.contains(&b)), "{range:?} of {spans:?}");
                    held.retain(|b| !range.contains(b));
                }
                let part = random(64)..random(64);
                let within: Vec<u64> = spans.within(&part).into_iter().flatten().collect();
                assert_eq!(within, held.iter().copied().filter(|b| part.contains(b)).collect::<Vec<_>>(), "{part:?}");
                let all: Vec<u64> = spans.within(&WHOLE).into_iter().flatten().collect();
                assert_eq!(all, held.iter().copied().collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn a_range_is_cut_where_blocks_meet() {
        let block = BLOCK_LEN.get();
        let cut = |r: Range<u64>| in_blocks(&r).collect::<Vec<_>>();
        assert_eq!(cut(5..7), vec![5..7]);
        assert_eq!(cut(block - 1..2 * block + 1), vec![block - 1..block, block..2 * block, 2 * block..2 * block + 1]);
        assert_eq!(cut(7..7), Vec::<Range<u64>>::new());
    }
}
