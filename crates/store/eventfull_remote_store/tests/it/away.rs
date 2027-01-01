//! What a store says when the other PC gives nothing, or must not be written to, and how much an opening asks of it.

use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use eventfull_remote_store::LONG;
use eventfull_store::{FileSystem, Follow, Missed, ReadView, ReadWait, Refused, Store, StoreError, StoreFiles, StoreOptions};
use ww_tape_remote::BLOCK_LEN;

use crate::project::{closed, gathering, many_chunks, noise, one_run, packets_id, writer_in};
use crate::reads::{all_paths, items, same};
use crate::{PROJECT, SHOWN, World, here, open, options, shown, until_told};

/// Most blocks an opening of a project with one closed run may fetch: 4 of each of its three files. It reads the first
/// block of a file, its index at the end, and definitions, which may lie in a block beside each.
const OPENING_BLOCKS_MAX: u64 = 12;

/// Chunks of each run of a project whose lists of them are most of its indexes, and its pieces, a run in each.
const CHUNKS: u64 = 3_000;
const PIECES: u64 = 6;

/// While the link is down, what was read before reads on, and what was not is an error of the link each time it is asked
/// for. Once the link is back the same store gives everything: no damage was kept.
#[test]
fn a_lost_link_is_told_as_such_and_not_remembered() {
    let (w, run) = World::new(one_run);
    let want = all_paths(&w.local(), run).expect("the local reads");
    let packets = |s: &Store| items(s, run, packets_id());
    {
        // what the opening and one path need, kept in the cache
        let (files, _) = w.files_in("kept", LONG);
        packets(&open(&files, Follow::OnRefresh)).expect("the packets");
    }
    // reads that wait for no time at all: what is not here is late at once
    let (files, bell) = w.files_in("kept", Duration::ZERO);
    let store = open(&files, Follow::OnRefresh);
    w.home.set_down(true);
    bell.until(|| store.link_error());
    for _ in 0..2 {
        match all_paths(&store, run) {
            Err(StoreError::Link(e)) => assert!(e.path.starts_with(SHOWN), "{}", e.path.display()),
            other => panic!("the link is down: {other:?}"),
        }
        assert_eq!(Some(&packets(&store).expect("read before")), want.first(), "what was read before");
    }
    w.home.set_down(false);
    bell.until(|| store.link_error().is_none().then_some(()));
    let view = ReadView::new();
    let got = bell.until(|| here(view.read(|| all_paths(&store, run))));
    same(&got, &want, "after the link came back");
}

/// A PC that never answered said nothing of its files: a project there is not missing.
#[test]
fn a_project_nobody_listed_is_not_missing() {
    let (w, run) = World::new(one_run);
    let missing = Store::open_read(&shown("other.wwt"), options(&w.files), Follow::OnRefresh);
    let missing = missing.expect_err("there is no such project");
    assert!(!missing.is_away(), "the other PC has no such file: {missing}");

    w.home.set_down(true);
    let (files, bell) = w.files_in("empty", LONG);
    match Store::open_read(&shown(PROJECT), options(&files), Follow::OnRefresh) {
        Err(StoreError::Link(_)) => {}
        Err(e) => panic!("the link is down: {e}"),
        Ok(_) => panic!("opened without a byte of it"),
    }
    w.home.set_down(false);
    bell.until(|| files.folder().listing().file(PROJECT).map(|_| ()));
    let store = open(&files, Follow::OnRefresh);
    let got = all_paths(&store, run).expect("the reads");
    same(&got, &all_paths(&w.local(), run).expect("the local reads"), "once it is reached");
}

#[test]
fn an_open_to_write_is_refused() {
    let (w, _) = World::new(one_run);
    match Store::open(&shown(PROJECT), options(&w.files)) {
        Err(StoreError::Refused(Refused::NotWritable { files })) => assert_eq!(files, "the files of another PC"),
        Err(e) => panic!("refused for another reason: {e}"),
        Ok(_) => panic!("opened to write"),
    }
    let remote = w.remote();
    assert!(!remote.is_file_system(), "its files are another PC's");
    assert!(w.local().is_file_system(), "its files are this PC's");
}

/// The subscribers of a store hear that bytes came, that the link is lost and that it is back.
#[test]
fn subscribers_are_told_of_what_comes() {
    let (w, run) = World::new(one_run);
    let store = w.remote();
    let mut told = store.subscribe();
    w.home.shut();
    let view = ReadView::new();
    let read = || here(view.read(|| items(&store, run, packets_id())));
    let before = store.arrivals();
    assert_eq!(read(), None, "nothing comes yet");
    assert_eq!(view.take_missed(), Some(Missed::NotHere));
    w.home.open_gate();
    until_told(&mut told, || read().is_some());
    assert_ne!(store.arrivals(), before, "bytes came");

    assert!(store.link_error().is_none(), "the other PC is reached");
    w.home.set_down(true);
    until_told(&mut told, || store.link_error().is_some());
    w.home.set_down(false);
    until_told(&mut told, || store.link_error().is_none());
}

/// An opening fetches a small part of a project, whatever the project holds. An attachment reads through the link too.
#[test]
fn an_opening_fetches_a_small_part() {
    let attached = noise(9, 8 << 20);
    let (w, blob) = World::new(|folder| {
        let store = writer_in(folder);
        let blob = store.put_attachment(&attached).expect("attach");
        closed(&store, 1);
        store.close().expect("close the project");
        blob
    });
    let store = w.remote();
    let given = w.home.given();
    let bytes: u64 = given.iter().map(|(_, r)| r.end - r.start).sum();
    println!("an opening fetched {bytes} bytes, {} blocks: {given:?}", bytes.div_ceil(BLOCK_LEN.get()));
    assert!(bytes > 0, "an opening reads through the link");
    assert!(bytes <= OPENING_BLOCKS_MAX * BLOCK_LEN.get(), "an opening fetched {bytes} bytes: {given:?}");

    w.home.shut();
    let view = ReadView::new();
    let not_here = view.read(|| store.attachment(&blob));
    let not_here = not_here.map(|bytes| bytes.len());
    assert!(matches!(not_here, Err(StoreError::NotHere(_))), "the attachment is not here yet: {not_here:?}");
    w.home.open_gate();
    let got = w.bell.until(|| here(view.read(|| store.attachment(&blob))));
    assert!(got == attached, "the attachment's bytes");
}

/// A reader of an attachment in parts says that a part is not here, not that it is damaged, and the same reader gives it
/// once it came.
#[test]
fn a_reader_in_parts_goes_on_once_its_bytes_came() {
    let attached = noise(9, 8 << 20);
    let (w, blob) = World::new(|folder| {
        let store = writer_in(folder);
        let blob = store.put_attachment(&attached).expect("attach");
        store.close().expect("close the project");
        blob
    });
    let store = w.remote();
    let mut reader = store.blob_reader(&blob).expect("its first part is found");
    w.home.shut();
    let view = ReadView::new();
    let mut got = Vec::new();
    let away = loop {
        match view.read(|| reader.next_part().map(|part| part.map(<[u8]>::to_vec))) {
            Ok(Some(part)) => got.extend(part),
            Ok(None) => panic!("an opening does not read 8 MiB"),
            Err(e) => break e,
        }
    };
    assert!(matches!(away, StoreError::NotHere(_)), "on its way, not damaged: {away}");
    w.home.open_gate();
    while let Some(part) = w.bell.until(|| here(view.read(|| reader.next_part().map(|part| part.map(<[u8]>::to_vec))))) {
        got.extend(part);
    }
    assert!(got == attached, "every byte once");
}

/// Who reads the head of a file brings the block it lies in, and a copy gives every byte.
#[test]
fn a_head_brings_one_block() {
    let (w, ()) = World::new(|folder| std::fs::write(folder.join("long"), noise(3, 4 << 20)).expect("a long file"));
    let mut head = [0; 100];
    let mut reader = w.files.reader(&shown("long")).expect("the file");
    reader.read_exact(&mut head).expect("its head");
    assert_eq!(w.home.given(), [("long".to_owned(), 0..BLOCK_LEN.get())]);
    let mut all = head.to_vec();
    reader.read_to_end(&mut all).expect("the rest");
    assert!(all == noise(3, 4 << 20), "every byte");
}

/// A read at once says that the other PC is not reached, not that its bytes are on their way, and gives them once it is.
#[test]
fn a_view_is_told_of_a_lost_link() {
    let (w, run) = World::new(one_run);
    let want = items(&w.local(), run, packets_id()).expect("the local read");
    let store = w.remote();
    w.home.set_down(true);
    w.bell.until(|| store.link_error());
    let view = ReadView::new();
    let read = || view.read(|| items(&store, run, packets_id()));
    assert!(matches!(read(), Err(StoreError::Link(_))), "the link is down");
    assert_eq!(view.take_missed(), Some(Missed::Link));
    w.home.set_down(false);
    w.bell.until(|| store.link_error().is_none().then_some(()));
    assert!(w.bell.until(|| here(read())) == want, "once it is reached");
}

/// A read that waits says so, is called back, and waits again: what a player needs at a seek.
#[test]
fn a_read_that_waits_is_called_back() {
    let (w, run) = World::new(one_run);
    let want = items(&w.local(), run, packets_id()).expect("the local read");
    let store = w.remote();
    w.home.shut();
    let (told, heard) = sync_channel(64);
    let wait = ReadWait::new(Arc::new(move || _ = told.try_send(())));
    let read = || wait.read(|| items(&store, run, packets_id()));
    std::thread::scope(|s| {
        let reading = s.spawn(read);
        heard.recv_timeout(LONG).expect("the read lacks bytes");
        assert!(wait.is_waiting());
        wait.end();
        let got = reading.join().expect("the read ends");
        assert!(matches!(got, Err(StoreError::NotHere(_))), "called back: {got:?}");
    });
    assert!(!wait.is_waiting());
    assert_eq!(wait.take_missed(), Some(Missed::NotHere));
    assert!(matches!(read(), Err(StoreError::NotHere(_))), "no read waits before it may again");
    wait.take_missed();
    // what the two said is heard
    while heard.try_recv().is_ok() {}

    wait.again();
    std::thread::scope(|s| {
        let reading = s.spawn(read);
        heard.recv_timeout(LONG).expect("the read lacks bytes again");
        w.home.open_gate();
        assert_eq!(reading.join().expect("the read ends").expect("the bytes came"), want);
    });
    assert!(!wait.is_waiting());
    assert_eq!(wait.take_missed(), None, "every byte came");
}

/// Bytes brought ahead of their use are here when a read asks for them.
#[test]
fn bytes_brought_ahead_are_here_when_they_are_read() {
    let (w, blob) = World::new(|folder| {
        let store = writer_in(folder);
        let blob = store.put_attachment(&noise(9, 2 << 20)).expect("attach");
        store.close().expect("close the project");
        blob
    });
    let store = w.remote();
    let view = ReadView::new();
    assert!(FileSystem.bring_soon(&w.folder.join(PROJECT), 0..1).is_none(), "a file of this PC is here");
    let listing = w.files.folder().listing();
    // past the end is no fault: a file is brought up to its end
    let bring = |name: &str| w.files.bring_soon(&shown(name), 0..u64::MAX).expect("a file of the other PC");
    let _asked: Vec<_> = listing.files.iter().map(|f| bring(&f.name)).collect();
    let block = BLOCK_LEN.get();
    let all_given = || {
        let given = w.home.given();
        let has = |name: &str, at: u64| given.iter().any(|(n, r)| n == name && r.contains(&at));
        listing.files.iter().all(|f| (0..f.len.div_ceil(block)).all(|k| has(&f.name, k * block)))
    };
    w.bell.until(|| all_given().then_some(()));
    // the last block is given a moment before it is kept, which the bell tells: the read needs no new one
    w.home.shut();
    w.bell.until(|| here(view.read(|| store.attachment(&blob))));
    w.home.open_gate();
}

/// Places of an open file that lie apart are on their way together, each asked for before the first one came.
#[test]
fn places_apart_are_asked_for_at_once() {
    let (w, ()) = World::new(|folder| std::fs::write(folder.join("far"), noise(3, 3 << 20)).expect("write"));
    let block = BLOCK_LEN.get();
    let places = [0, 3, 7, 11].map(|n| n * block..n * block + 10);
    let file = w.files.open(&shown("far")).expect("open the file of the other PC");
    w.home.shut();
    let asked = file.bring_soon(&places).expect("a file of the other PC");
    let blocks = places.clone().map(|r| ("far".to_owned(), r.start..r.start + block));
    assert_eq!(w.home.wait_asked(places.len()), blocks);
    w.home.open_gate();
    for place in places {
        let mut got = [0; 10];
        file.read_at(place.start, &mut got).expect("the bytes came");
        let at = usize::try_from(place.start).expect("small");
        assert_eq!(noise(3, 3 << 20).get(at..at + 10), Some(&got[..]));
    }
    assert_eq!(w.home.given().len(), 4, "nothing is fetched twice");
    drop(asked);
}

/// An opening of a gathered project fetches of each older piece its ends and what its index says of the definitions there:
/// neither where the chunks lie nor the slots of the state, which the newest piece carries.
#[test]
fn an_opening_leaves_the_lists_of_chunks_unread() {
    let (w, ()) = World::new(|folder| {
        let options = StoreOptions { project: gathering(), ..StoreOptions::deterministic() };
        let store = Store::open(&folder.join(PROJECT), options).expect("open to write");
        for seed in 0..PIECES {
            many_chunks(&store, seed, CHUNKS);
            store.project().cut().expect("cut");
        }
        store.close().expect("close the project");
    });
    let store = w.remote();
    assert_eq!(store.project().state().runs.len() as u64, PIECES);
    let given = w.home.given();
    let bytes: u64 = given.iter().map(|(_, r)| r.end - r.start).sum();
    // the block at each end of the file comes whole
    let older = bytes.saturating_sub(2 * BLOCK_LEN.get()) / PIECES;
    assert!(
        older < BLOCK_LEN.get() / 2,
        "an opening fetched {older} bytes of each older piece, {bytes} in all: {given:?}"
    );
}

/// The bytes an opening fetches of the pieces before the newest, of a gathered project of [PIECES] of them with `runs` runs each.
fn fetched_of_older(runs: u64) -> u64 {
    let (w, ()) = World::new(|folder| {
        let options = StoreOptions { project: gathering(), ..StoreOptions::deterministic() };
        let store = Store::open(&folder.join(PROJECT), options).expect("open to write");
        for piece in 0..PIECES {
            for run in 0..runs {
                many_chunks(&store, piece * runs + run, 1);
            }
            store.project().cut().expect("cut");
        }
        store.close().expect("close the project");
    });
    let bytes = std::fs::read(w.folder.join(PROJECT)).expect("the project file");
    let newest = ww_tape::TapeReader::open(&bytes[..]).expect("a tape").pieces().last().expect("a piece").start;
    let store = w.remote();
    assert_eq!(store.project().state().runs.len() as u64, PIECES * runs);
    let given = w.home.given();
    given.iter().map(|(_, r)| r.end.min(newest).saturating_sub(r.start)).sum()
}

/// The piece a gather made says that it holds every definition: an opening leaves the older pieces' entries of them unread, of
/// however many runs. What grows is the pieces' heads, which name every track.
#[test]
fn an_opening_leaves_the_older_definitions_unlisted() {
    let (few, many) = (fetched_of_older(1), fetched_of_older(60));
    println!("{few} bytes with a run a piece, {many} with 60");
    assert!(many < few + PIECES * 192 * 1024, "{few} bytes with a run a piece, {many} with 60");
}
