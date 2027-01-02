//! Runs opened from what the index read of their live log's blocks and index pages.

use super::tests::record;
use super::*;

/// Runs of a project written with a live log: two closed ones, and one still written, its last items in the log
/// alone; the file's bytes then, or once all is closed when `closed`.
fn logged_project(path: &std::path::Path, closed: bool) -> (Vec<OwnerId>, Vec<u8>) {
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
    use std::sync::atomic::{AtomicU64, Ordering};
    let project = crate::ProjectFile::create(path, crate::ProjectOptions::deterministic()).expect("created");
    let (mut runs, mut written) = (Vec::new(), Vec::new());
    for n in 0..3 {
        let now = Arc::new(AtomicU64::new(0));
        let clock = crate::LiveClock::Manual(Arc::clone(&now));
        let log = crate::LiveLog { latency: std::time::Duration::from_millis(1), clock };
        let options = crate::RunOptions {
            live_log: Some(log),
            chunk_items: 7,
            ..crate::RunOptions::deterministic()
        };
        let mut run = record();
        run.producer.git_sha = format!("{n}");
        let mut w = crate::RunWriter::begin_in(&project, &run, options).expect("run");
        let rate = Rate::new(ww_tape::Magnitude::pow10(9));
        let clock = Clock::with_tick_resolution(ClockKey(7), ClockOrigin::Boot, rate, "c".into()).expect("a clock");
        let clock = w.add_clock(&clock).expect("defined");
        let mut tracks: Vec<_> = (1..3)
            .map(|t| {
                let def = crate::describe::store_track(t, clock, &format!("t{t}"), "Entry");
                w.add_events_track(&def).expect("added")
            })
            .collect();
        for i in 0..40 {
            for t in &mut tracks {
                t.push(eventfull_time::Tick(i), eventfull_time::Tick(i), 0, &[i as u8; 24]).expect("an item");
            }
            if i % 3 == 0 {
                now.fetch_add(2_000_000, Ordering::Release);
                w.tick().expect("logged");
            }
        }
        runs.push(w.id().to_tape());
        if n == 2 && !closed {
            project.flush().expect("flushed");
            written = std::fs::read(path).expect("the file");
        }
        drop(tracks);
        w.close(crate::CloseAs::Closed).expect("closed");
    }
    project.close().expect("closed");
    if closed {
        written = std::fs::read(path).expect("the file");
    }
    (runs, written)
}

/// Change the byte at `at`, or change it back.
fn flip(bytes: &mut [u8], at: usize) {
    *bytes.get_mut(at).expect("inside the file") ^= 0x10;
}

/// What a reader of `run` in the file `bytes` says: its logged items, its chunks' items and the damage, each part
/// asked as a store asks it.
fn said(bytes: &[u8], run: OwnerId, index: Arc<ProjectIndex>) -> String {
    let opened = crate::ChainReader::open_indexed(
        crate::sources::PieceBytes::from(vec![bytes.to_vec()]),
        crate::ReadMode::Prefix,
        TrackOwner::Of(run),
        &[Some(index)],
    );
    let r = match opened {
        Ok(r) => r,
        Err(e) => return format!("{e:?}"),
    };
    use std::fmt::Write as _;
    let mut out = format!("{:?} {:?} {:?}", r.damage(), r.log().damaged(), r.log().is_empty());
    for (number, t) in &r.described().tracks {
        if let ww_tape::TrackKindOwned::Events(kind) = t.kind {
            let id = crate::describe::track_def_id(t);
            let items = r.items(id, None).map(|i| i.items.len());
            let found = r.event_reads(id).map(|e| e.lower_bound(i64::MAX));
            write!(out, " {number}: {:?} {items:?} {found:?}", r.log().open(*number, kind, 0)).expect("a string takes it");
        }
    }
    write!(out, " {:?}", r.damage()).expect("a string takes it");
    out
}

/// A reader given what the index read of the live log's blocks says what one that reads the blocks says, of a file
/// as written and with a byte changed at each of many places: no damage is lost, no logged item either.
#[test]
fn a_run_opened_from_the_index_says_what_its_blocks_say() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let (runs, mut bytes) = logged_project(&path, false);
    let taken = |index: &ProjectIndex| index.pieces.iter().flatten().map(|f| f.found.logged.len()).sum::<usize>();
    let index = ProjectIndex::read(&bytes[..]).expect("the index");
    assert!(taken(&index) > 10, "the log's blocks are known: {}", taken(&index));
    let logged: Vec<usize> = index
        .infos
        .iter()
        .zip(index.pieces.iter().flatten())
        .flat_map(|(info, f)| f.found.logged.keys().map(|at| usize::try_from(info.start + at).expect("small") + 60))
        .collect();
    let spread = (0..bytes.len()).step_by(bytes.len() / 60);
    let (mut told, mut whole) = (0, Vec::new());
    for at in std::iter::once(None).chain(logged.into_iter().chain(spread).map(Some)) {
        if let Some(at) = at {
            flip(&mut bytes, at);
        }
        match (ProjectIndex::read(&bytes[..]), ProjectIndex::read(&bytes[..])) {
            (Ok(index), Ok(mut read)) => {
                read.pieces.iter_mut().flatten().for_each(|f| f.found.logged = Arc::default());
                let (index, read) = (Arc::new(index), Arc::new(read));
                for (n, run) in runs.iter().enumerate() {
                    let says = said(&bytes, *run, Arc::clone(&index));
                    assert_eq!(says, said(&bytes, *run, Arc::clone(&read)), "run {n}, the byte at {at:?}");
                    match at {
                        None => whole.push(says),
                        Some(_) => told += usize::from(whole.get(n) != Some(&says)),
                    }
                }
            }
            (a, b) => assert_eq!(a.is_err(), b.is_err()),
        }
        if let Some(at) = at {
            flip(&mut bytes, at);
        }
    }
    assert!(told > 20, "changed bytes are told: {told}");
}

/// A page of the index is read once for the readers of all runs; one whose bytes don't read is never kept, so that each of
/// them tells it, and its entries are those found without it.
#[test]
fn a_page_that_does_not_read_is_told_by_each_reader() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let (_, mut bytes) = logged_project(&path, true);
    let index = ProjectIndex::read(&bytes[..]).expect("the index");
    let info = index.infos.first().expect("a piece").clone();
    let found = &index.pieces.first().and_then(Option::as_ref).expect("its index").found;
    let page = *found.pages.pages.first().expect("a page");
    let (at, _) = page.span().expect("a page of the file");
    let first = index.pages.read(&bytes[..], &info, &page, crate::Marks::On).expect("reads");
    let at = usize::try_from(info.start + at).expect("small");
    flip(&mut bytes, at + 8);
    let again = index.pages.read(&bytes[..], &info, &page, crate::Marks::On).expect("kept");
    assert!(Arc::ptr_eq(&first, &again), "read once");
    let other = SharedPages::default();
    let reads = [(), ()].map(|()| {
        let found = other.read(&bytes[..], &info, &page, crate::Marks::On).expect("found without the page");
        // a scan states no unit hash
        let stated = |entries: &[IndexEntry]| entries.iter().map(|e| IndexEntry { unit: Default::default(), ..*e }).collect::<Vec<_>>();
        assert_eq!(stated(&found), stated(&first));
        assert!(!crate::read::shared_pages::is_sound(&bytes[..], &info, &page).expect("in memory"), "told");
        found
    });
    assert!(!Arc::ptr_eq(&reads[0], &reads[1]), "damage is never kept");
}

/// An index kept of a gathered file counts the index of the whole file once a reader asked for it: the bound on the bytes
/// kept holds for both.
#[test]
fn an_index_is_counted_again_with_the_whole_in_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    logged_project(&path, true);
    let gather = crate::GatherOptions {
        bytes_min: exact_units::Bytes::new(0),
        times_min: 0,
        ..Default::default()
    };
    let options = crate::ProjectOptions { gather, ..crate::ProjectOptions::deterministic() };
    assert_eq!(crate::ProjectFile::gather_at(&path, options).expect("gathered"), crate::Gathered::Done);
    let files = PieceFiles::pinned(path, crate::sources::default_open_files()).expect("pinned");
    let id = files.pinned_id(false).expect("the file's look");
    let file = files.open(0).expect("open");
    let index = kept(&id, true, || Ok(Arc::clone(&file))).expect("the index");
    let counted = || {
        let kept = KEPT.held("no panic holds the project indexes");
        kept.kept.iter().find(|(_, k)| Arc::ptr_eq(&k.index, &index)).expect("kept").1.bytes
    };
    let before = counted();
    let whole = index.whole(&file).expect("read");
    assert!(!Arc::ptr_eq(&whole, &index), "the index is of the newest piece alone");
    assert_eq!(counted(), before + whole.bytes());
}
