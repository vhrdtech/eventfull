//! Copies of referenced projects beside a project's file: a project made to open without them, or moved with what
//! the new place lacks of them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eventfull_core::{ProjectId, RunId};
use eventfull_store::layout::{files_dir, ref_file};
use eventfull_store::read::{ReadMode, RunReader};
use eventfull_store::{Aborted, Contained, ReferenceError, Store, StoreError};

use crate::live::track_id;
use crate::overlay::{on_host, starts_and_runs, write};
use crate::references::{own_id, project_with, reference_error, source_path};

/// The projects and runs of one scene: `lib/z` (run `rz` at 20..30), `lib/x` referencing it whole (its own runs `rx`
/// at 0..10 and `rx2` at 10..20), and `p`, which puts `rx` and `rz` from `x`.
pub(crate) struct Scene {
    pub(crate) p: PathBuf,
    x: (ProjectId, RunId, RunId),
    pub(crate) z: (ProjectId, RunId),
}

impl Scene {
    pub(crate) fn new(dir: &Path) -> Self {
        std::fs::create_dir(dir.join("lib")).expect("lib");
        let (z, rz) = project_with(&dir.join("lib/z.wwt"), 3, &(20..30).collect::<Vec<_>>());
        let (x, rx) = project_with(&dir.join("lib/x.wwt"), 1, &(0..10).collect::<Vec<_>>());
        let xs = Store::open(&dir.join("lib/x.wwt"), own_id()).expect("open x");
        let rx2 = write(&xs, 2, &(10..20).collect::<Vec<_>>());
        xs.put(rx2, &[track_id()], Some(on_host(10, 20)), Aborted::Refuse).expect("put");
        xs.refer(z, "z.wwt", true).expect("x refers z");
        xs.close().expect("close x");
        let p = dir.join("p.wwt");
        let ps = Store::open(&p, own_id()).expect("create p");
        ps.refer(x, "lib/x.wwt", false).expect("refer x");
        ps.put_from(x, rx, &[track_id()], Some(on_host(0, 10)), Aborted::Refuse).expect("put rx");
        ps.put_from(x, rz, &[track_id()], Some(on_host(20, 30)), Aborted::Refuse).expect("put rz");
        ps.close().expect("close p");
        Self { p, x: (x, rx, rx2), z: (z, rz) }
    }

    fn want(&self) -> Vec<(i64, RunId)> {
        (0..10).map(|t| (t, self.x.1)).chain((20..30).map(|t| (t, self.z.1))).collect()
    }
}

#[test]
fn a_self_contained_project_opens_from_its_copies_alone() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = Scene::new(dir.path());
    let ((x, rx, rx2), (z, rz)) = (s.x, s.z);
    let p = Store::open(&s.p, own_id()).expect("open p");
    let done = p.self_contain().expect("self-contain");
    let want: BTreeMap<ProjectId, BTreeSet<RunId>> = [(x, [rx].into()), (z, [rz].into())].into();
    assert_eq!(
        done,
        Contained { copied: want, ..Contained::default() },
        "each project with the runs p takes from it"
    );
    p.close().expect("close");
    std::fs::remove_dir_all(dir.path().join("lib")).expect("the originals gone");

    let p = Store::open(&s.p, own_id()).expect("opens from its copies");
    assert_eq!(starts_and_runs(&p.timeline().expect("timeline")), s.want(), "every run reads");
    let files = files_dir(&s.p);
    let found: Vec<(ProjectId, Option<PathBuf>, bool)> = p.references().iter().map(|r| (r.project, r.found.clone(), r.copy)).collect();
    assert_eq!(
        found,
        [(x, Some(ref_file(&files, x)), true), (z, Some(ref_file(&files, z)), true)],
        "found in the copies, at any depth"
    );
    assert_eq!(source_path(&p, rz), ref_file(&files, z), "rz read from z's copy");
    // x viewed alone: its run p doesn't take is not in the copy
    let alone = p.referenced(x).expect("x alone");
    let refused = alone.read_run(rx2).map(|_| ()).expect_err("rx2 is not copied");
    assert_eq!(reference_error(refused), ReferenceError::NotCopied { project: x, run: rx2 });
    assert_eq!(p.self_contain().expect("again"), Contained::default(), "nothing more to copy");
    p.close().expect("close");
}

#[test]
fn a_transfer_copies_only_what_the_new_place_lacks() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = Scene::new(dir.path());
    let ((x, _, _), (z, rz)) = (s.x, s.z);
    let new = dir.path().join("new");
    std::fs::create_dir_all(new.join("lib")).expect("new/lib");
    std::fs::copy(dir.path().join("lib/x.wwt"), new.join("lib/x.wwt")).expect("x is there already");
    let p = Store::open(&s.p, own_id()).expect("open p");
    let done = p.transfer(&new.join("p.wwt")).expect("transfer");
    assert_eq!(done.found, [(x, new.join("lib/x.wwt"))].into(), "x found where p goes");
    assert_eq!(done.copied, [(z, [rz].into())].into(), "z copied: x's reference to it doesn't reach there");
    p.close().expect("close");
    std::fs::remove_dir_all(dir.path().join("lib")).expect("the originals gone");

    let moved = Store::open(&new.join("p.wwt"), own_id()).expect("opens at its new place");
    assert_eq!(starts_and_runs(&moved.timeline().expect("timeline")), s.want(), "every run reads");
    let copies: Vec<(ProjectId, bool)> = moved.references().iter().map(|r| (r.project, r.copy)).collect();
    assert_eq!(copies, [(x, false), (z, true)], "x as found, z from its copy");
    moved.close().expect("close");
}

#[test]
fn a_transfer_refuses_a_project_found_with_other_entries_or_data() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = Scene::new(dir.path());
    let (x, rx, _) = s.x;
    let new = dir.path().join("new");
    std::fs::create_dir_all(new.join("lib")).expect("new/lib");
    std::fs::copy(dir.path().join("lib/x.wwt"), new.join("lib/x.wwt")).expect("x copied");
    std::fs::copy(dir.path().join("lib/z.wwt"), new.join("lib/z.wwt")).expect("z copied");
    // x goes on where it was: the copy at the new place lacks its newer entries
    let xs = Store::open(&dir.path().join("lib/x.wwt"), own_id()).expect("open x");
    write(&xs, 9, &[50]);
    xs.close().expect("close x");
    let p = Store::open(&s.p, own_id()).expect("open p");
    let to = new.join("p.wwt");
    assert_eq!(reference_error(p.transfer(&to).expect_err("x diverged")), ReferenceError::Diverged { project: x });
    assert!(!to.exists() && !files_dir(&to).exists(), "nothing left at the new place");
    p.close().expect("close");

    // p's copy of x with one byte of rx's data changed: it hashes otherwise than x at the new place
    std::fs::copy(dir.path().join("lib/x.wwt"), new.join("lib/x.wwt")).expect("x as it is now");
    let p = Store::open(&s.p, own_id()).expect("open p");
    p.self_contain().expect("self-contain");
    p.close().expect("close");
    let copy = ref_file(&files_dir(&s.p), x);
    flip_a_byte_of(&copy, rx);
    let p = Store::open(&s.p, own_id()).expect("open p");
    assert_eq!(
        reference_error(p.transfer(&to).expect_err("x's data differs")),
        ReferenceError::Diverged { project: x }
    );
    p.close().expect("close");
}

/// Change one byte in the middle of the first chunk of run `run`'s track in the project file at `path`.
fn flip_a_byte_of(path: &Path, run: RunId) {
    let r = RunReader::open(path, run, ReadMode::Prefix).expect("read the run");
    let c = *r.events.chunks(track_id()).expect("chunks").iter().next().expect("a chunk");
    drop(r);
    let mut bytes = std::fs::read(path).expect("read");
    let at = usize::try_from(c.offset).expect("in memory") + c.len as usize / 2;
    bytes[at] ^= 0x5a;
    std::fs::write(path, bytes).expect("write");
}

#[test]
fn a_memory_project_is_not_self_contained() {
    let store = Store::memory(own_id(), eventfull_store::MemoryBound::default()).expect("memory");
    assert!(matches!(store.self_contain(), Err(StoreError::Refused(eventfull_store::Refused::InMemory { .. }))));
}

/// A copy of chosen runs, made while the project is open to write: another place references it and reads those runs
/// as at their source, and no other; a run open, or one the project's data doesn't hold, is refused.
#[test]
fn a_copy_of_chosen_runs_reads_them_alone_elsewhere() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = Scene::new(dir.path());
    let ((x, rx, rx2), (z, rz)) = (s.x, s.z);
    let xs = Store::open(&dir.path().join("lib/x.wwt"), own_id()).expect("x open to write");
    let open = crate::common::W::new(xs.begin_run(&crate::common::run_record(7), crate::live::options(4, 0)).expect("begin"));
    let away = dir.path().join("away");
    xs.copy_runs(x, &[rx2].into(), &away.join("x.wwt")).expect("rx2 copied while x is open");
    xs.copy_runs(z, &[rz].into(), &away.join("z.wwt")).expect("rz copied from the project x references");
    let refused = xs.copy_runs(x, &[open.id()].into(), &away.join("open.wwt")).expect_err("an open run");
    assert_eq!(reference_error(refused), ReferenceError::Open { project: x, run: open.id() });
    let refused = xs.copy_runs(x, &[rz].into(), &away.join("none.wwt")).expect_err("rz's data is z's");
    assert_eq!(reference_error(refused), ReferenceError::NotCopied { project: x, run: rz });
    let digest = |s: &Store, run| s.track_digest(run, track_id()).expect("a digest");
    let (rx_there, rx2_there) = (digest(&xs, rx), digest(&xs, rx2));
    drop(open);
    xs.close().expect("close x");
    std::fs::remove_dir_all(dir.path().join("lib")).expect("the originals gone");

    let q = Store::open(&dir.path().join("q.wwt"), own_id()).expect("create q");
    q.refer(x, "away/x.wwt", false).expect("refer x's copy");
    q.refer(z, "away/z.wwt", false).expect("refer z's copy");
    q.put_from(x, rx2, &[track_id()], Some(on_host(10, 20)), Aborted::Refuse).expect("put rx2");
    q.put_from(z, rz, &[track_id()], Some(on_host(20, 30)), Aborted::Refuse).expect("put rz");
    let read = starts_and_runs(&q.timeline().expect("timeline"));
    let want: Vec<(i64, RunId)> = (10..20).map(|t| (t, rx2)).chain((20..30).map(|t| (t, rz))).collect();
    assert_eq!(read, want, "both runs read from their copies");
    // a run left out reads empty: its digest never proves the copy holds it
    let copy = q.referenced(x).expect("x's copy");
    assert_eq!(digest(&copy, rx2), rx2_there, "rx2 hashes as at its source");
    assert_ne!(digest(&copy, rx), rx_there, "rx is not in the copy");
    q.close().expect("close q");
}

/// A later copy of a project referenced in place of an earlier one: a run the earlier copy left out reads from the
/// later one, not as the earlier copy read it.
#[test]
fn a_later_copy_reads_a_run_the_earlier_one_left_out() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir(dir.path().join("lib")).expect("lib");
    let (x, rx) = project_with(&dir.path().join("lib/x.wwt"), 1, &(0..10).collect::<Vec<_>>());
    let xs = Store::open(&dir.path().join("lib/x.wwt"), own_id()).expect("x open to write");
    let rx2 = write(&xs, 2, &(10..20).collect::<Vec<_>>());
    xs.copy_runs(x, &[rx].into(), &dir.path().join("away/1/x.wwt")).expect("rx copied");
    xs.copy_runs(x, &[rx2].into(), &dir.path().join("away/2/x.wwt")).expect("rx2 copied");
    xs.close().expect("close x");

    let q = Store::open(&dir.path().join("q.wwt"), own_id()).expect("create q");
    q.refer(x, "away/1/x.wwt", false).expect("refer the first copy");
    q.put_from(x, rx, &[track_id()], Some(on_host(0, 10)), Aborted::Refuse).expect("put rx");
    assert_eq!(starts_and_runs(&q.timeline().expect("timeline")), (0..10).map(|t| (t, rx)).collect::<Vec<_>>());
    let refused = q
        .put_from(x, rx2, &[track_id()], Some(on_host(10, 20)), Aborted::Refuse)
        .expect_err("rx2 is not in the copy");
    assert!(
        matches!(refused, StoreError::Runs(eventfull_store::RunRefused::Unreadable { run }) if run == rx2),
        "{refused:?}"
    );
    q.detach(x).expect("the first copy let go");
    q.refer(x, "away/2/x.wwt", false).expect("refer the later copy");
    q.put_from(x, rx2, &[track_id()], Some(on_host(10, 20)), Aborted::Refuse)
        .expect("put rx2 from the later copy");
    let want: Vec<(i64, RunId)> = (10..20).map(|t| (t, rx2)).collect();
    assert_eq!(starts_and_runs(&q.timeline().expect("timeline")), want, "rx2 read from the later copy");
    q.close().expect("close q");
}
