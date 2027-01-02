//! The index pages read of piece files, shared by all the readers of a file in the process (CORE-225).
//!
//! The runs of one producer have tracks of one identity, so a project file lists their chunks in pages of several runs:
//! each run's reader needs them all. A run's reader also needs a page more than once: for its live log, its chunk
//! directory and its first read of items. A page is read and checked against its row once, and kept while there is
//! room. One whose own bytes don't read is not kept, also where its entries were found without it: each reader reads it
//! itself and tells the damage.

use logweaver_marks::span;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use ww_tape::index::{ENTRY_LEN, IndexEntry, PageRow};
use ww_tape::{ByteSource, IndexPage, PieceInfo, ReadError};

use super::chunk_list::PageCache;
use crate::marks::Marks;
use crate::sync::Mutex;

/// Bytes of the index pages the process keeps, about, the least recently used let go first.
const SHARED_PAGES_BYTES_MAX: usize = 32 << 20;

/// The pages kept, by the file's [SharedPages::file] and where their entries start in it.
// spirit-level: allow(static-interior-mutability) a file's index pages are shared by every reader of it in the process, as its index is
static PAGES: LazyLock<Mutex<PageCache<(u64, u64)>>> =
    LazyLock::new(|| Mutex::new(Marks::On.lock("index_pages"), PageCache::new(SHARED_PAGES_BYTES_MAX)));

/// The entries of `page` of piece `info`, read from `src` and checked against the page's row
/// ([IndexPage::read_entries]); a span unless they are in memory already.
pub(crate) fn read_entries<S: ByteSource + ?Sized>(
    src: &S,
    info: &PieceInfo,
    page: &IndexPage,
    marks: Marks,
) -> Result<Vec<IndexEntry>, ReadError<S::Error>> {
    let Some((at, _)) = page.span() else {
        return page.read_entries(src, info);
    };
    let mut marked = marks.span(|| {
        let offset = info.start.saturating_add(at);
        span!(Level::Debug, "store.index.page", offset: u64, entries: u64 = _)
    });
    let entries = page.read_entries(src, info)?;
    marked.set("entries", entries.len());
    Ok(entries)
}

/// Whether the entries [read_entries] gave of `page` are its own bytes, not those found without them because they are
/// damaged. It reads them again where something of the piece's index was found damaged, else nothing.
pub(crate) fn is_sound<S: ByteSource + ?Sized>(src: &S, info: &PieceInfo, page: &IndexPage) -> Result<bool, S::Error> {
    let (Some(_), Some((at, len))) = (info.index_loss(), page.span()) else {
        return Ok(true);
    };
    // no longer than the page just read
    let Ok(len) = usize::try_from(len) else { return Ok(false) };
    let mut bytes = vec![0; len];
    src.read_at(info.start.saturating_add(at), &mut bytes)?;
    Ok(PageRow::of_entries(&bytes, ENTRY_LEN).crc == page.row.crc)
}

/// The index pages kept of one file as its index was read: let go with it.
#[derive(Debug)]
pub(crate) struct SharedPages {
    file: u64,
    /// The rows its readers keep of their lists, by where the first page's entries start in the file: one list for all
    /// the runs whose chunks it names. No more than the file's index holds
    rows: Mutex<BTreeMap<u64, Arc<[IndexPage]>>>,
}

impl Default for SharedPages {
    /// Those of a file read now: none yet.
    fn default() -> Self {
        // a number no other file of the process has
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            file: NEXT.fetch_add(1, Ordering::Relaxed),
            rows: Mutex::new(Marks::On.lock("index_rows"), BTreeMap::new()),
        }
    }
}

impl SharedPages {
    /// `pages`, of a list of the piece that starts at `start` in the file, as one allocation with every reader that keeps
    /// the same pages: the runs of one producer do.
    pub(crate) fn rows(&self, start: u64, pages: Vec<IndexPage>) -> Arc<[IndexPage]> {
        let Some((at, _)) = pages.first().and_then(IndexPage::span) else {
            return pages.into();
        };
        let mut rows = self.rows.held("no panic holds the shared rows");
        match rows.entry(start.saturating_add(at)) {
            Entry::Occupied(kept) if kept.get()[..] == pages[..] => Arc::clone(kept.get()),
            // a reader that leaves out some of the list keeps its own
            Entry::Occupied(_) => pages.into(),
            Entry::Vacant(free) => Arc::clone(free.insert(pages.into())),
        }
    }

    /// The entries of `page` of piece `info`: as read before, else read from `src` and checked against the page's row
    /// ([IndexPage::read_entries]).
    pub(crate) fn read<S: ByteSource + ?Sized>(
        &self,
        src: &S,
        info: &PieceInfo,
        page: &IndexPage,
        marks: Marks,
    ) -> Result<Arc<[IndexEntry]>, ReadError<S::Error>> {
        // a page of entries a scan gave is in memory already
        let Some((at, _)) = page.span() else {
            return read_entries(src, info, page, marks).map(Arc::from);
        };
        let key = (self.file, info.start.saturating_add(at));
        let kept = PAGES.held_for(marks, "no panic holds the shared pages").get(key);
        if let Some(entries) = kept {
            return Ok(entries);
        }
        // read with no lock held: other files' readers go on meanwhile
        let entries: Arc<[IndexEntry]> = read_entries(src, info, page, marks)?.into();
        if is_sound(src, info, page).map_err(ReadError::Source)? {
            PAGES.held_for(marks, "no panic holds the shared pages").put(key, Arc::clone(&entries));
        }
        Ok(entries)
    }
}

impl Drop for SharedPages {
    fn drop(&mut self) {
        PAGES.held("no panic holds the shared pages").drop_in((self.file, 0)..=(self.file, u64::MAX));
    }
}
