//! Entries: every call of the `Project` trait round-trips in an entry, goes on the track its call names, and matches
//! a method of the trait by name.

use std::collections::BTreeSet;

use eventfull_core::*;
use exact_units::{Bytes, Nanos};
use shrink_wrap::prelude::*;

use crate::round_trip::{item, rt, run, segment, span, version};

pub(crate) const PROJECT: ProjectId = ProjectId([7; 16]);
const OTHER: ProjectId = ProjectId([8; 16]);
/// The actor of the tests' calls.
pub(crate) const ACTOR: Actor = Actor { id: ActorId(1), session: 0 };

pub(crate) fn fact(run_n: u8, ordinal: u64) -> FactRef {
    FactRef { run: run(run_n), ordinal }
}

fn file(n: u8) -> FileId {
    FileId([n; 32])
}

fn stretch(track: u64, start: i64, end: Option<i64>, next: Option<u64>) -> Stretch {
    Stretch {
        track: TrackId(track),
        reach: Reach { start: Tick(start), end: end.map(Tick) },
        frontier: next.map(|next| Frontier { next, backfill: Some(next / 2) }),
    }
}

/// One call of each kind, in the order of [CallOwned]'s variants.
pub(crate) fn every_call() -> Vec<CallOwned> {
    let project_entry = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 4 });
    vec![
        CallOwned::Began(TracksOwned { run: run(1), tracks: vec![TrackId(5), TrackId(6)] }),
        CallOwned::TracksAdded(TracksOwned { run: run(1), tracks: vec![TrackId(7)] }),
        CallOwned::Put(PutOwned {
            run: run(1),
            tracks: vec![TrackId(5)],
            range: Some(ClockSpan { clock: ClockKey(1), span: span(5, 9) }),
            over: vec![fact(2, 0)],
            from: Some(OTHER),
            withheld: true,
        }),
        CallOwned::Withdraw(WithdrawOwned { put: fact(1, 2), tracks: vec![TrackId(5)] }),
        CallOwned::Cut(CutOwned {
            run: run(1),
            stretches: vec![stretch(5, 0, Some(10), Some(40)), stretch(6, 100, None, None)],
            why: Some("noise".into()),
        }),
        CallOwned::Keep(KeepOwned { of: fact(1, 4), stretches: vec![stretch(6, 150, None, Some(77))] }),
        CallOwned::Abort(AbortOwned { run: run(1), reason: "killed".into() }),
        CallOwned::Closed(RunOnly { run: run(1) }),
        CallOwned::Recovered(RunOnly { run: run(1) }),
        CallOwned::Reopened(RunOnly { run: run(1) }),
        CallOwned::DeleteRun(RunOnly { run: run(1) }),
        CallOwned::RestoreRun(RunOnly { run: run(1) }),
        CallOwned::PruneTrack(PruneTrack {
            run: run(1),
            track: TrackId(5),
            head: HeadRef { value: 3, len: 4096, hash: [7; 32] },
        }),
        CallOwned::Create(CreateOwned { project: PROJECT, version: version(), base: None }),
        CallOwned::Opened(OpenedOwned { machine: "gpd".into(), version: version() }),
        CallOwned::SavedAs(SavedAs { from: ProjectId([1; 16]) }),
        CallOwned::Attach(AttachOwned {
            path: "capture.files/run.wwt".into(),
            file: file(3),
            run: run(3),
            tracks: vec![TrackId(8)],
            extent: Some(ClockSpan { clock: ClockKey(2), span: span(0, 1000) }),
        }),
        CallOwned::Relink(RelinkOwned { file: file(3), path: "moved/run.wwt".into() }),
        CallOwned::Detach(Detach { file: file(3) }),
        CallOwned::PutItem(item()),
        CallOwned::DeleteItem(DeleteItem { id: project_entry }),
        CallOwned::PutMapSegment(PutMapSegment {
            from: ClockKey(2),
            to: ClockKey(1),
            segment: segment(),
            one_way: false,
            from_run: None,
            to_run: None,
        }),
        CallOwned::DropMapSegment(DropMapSegment {
            from: ClockKey(2),
            to: ClockKey(1),
            a0: Tick(-5),
            from_run: None,
            to_run: None,
        }),
        CallOwned::Pin(Pin {
            track: TrackId(5),
            run: run(2),
            range: Some(ClockSpan { clock: ClockKey(1), span: span(0, 5) }),
        }),
        CallOwned::Unpin(Unpin { track: TrackId(5), run: run(2) }),
        CallOwned::StoreTransaction(StoreTransactionOwned { transaction: 12, name: "layout".into() }),
        CallOwned::RestorePoint(RestorePointOwned { name: "before rerun".into() }),
        CallOwned::Prune(PruneOwned { pieces: vec![0, 1, 2], runs: Some(vec![run(7)]), forgets: vec![] }),
        CallOwned::Compact(CompactOwned { runs: vec![run(4)], clocks: vec![], forgets: vec![] }),
        CallOwned::SetMirror(SetMirrorOwned {
            path: "/mnt/backup/capture.wwt".into(),
            tracks: Some(vec![TrackId(5)]),
        }),
        CallOwned::MirrorFailed(MirrorFailedOwned { path: "/mnt/backup/capture.wwt".into(), why: "disk full".into() }),
        CallOwned::EndMirror(EndMirrorOwned { path: "/mnt/backup/capture.wwt".into() }),
        CallOwned::Combine(CombineOwned { files: vec![file(3), file(4)] }),
        CallOwned::Undo(Undo { of: EntryRef::Fact(fact(1, 2)) }),
        CallOwned::Redo(Redo { of: project_entry }),
        CallOwned::Revert(Revert { of: project_entry }),
        CallOwned::Gap(Gap { run: run(1), track: TrackId(5), span: span(10, 20) }),
        CallOwned::DefineActor(ActorDefOwned { id: ActorId(4), name: "Dana".into(), kind: ActorKind::Person }),
        CallOwned::PutItems(PutItemsOwned {
            items: vec![NewItemOwned { item: item(), credit: Some("Dana".into()) }],
        }),
        CallOwned::EditItems(EditItemsOwned {
            edits: vec![ItemEditOwned::Put(item()), ItemEditOwned::Delete(DeleteItem { id: project_entry })],
        }),
        CallOwned::Reference(ReferenceOwned {
            project: OTHER,
            path: "../bench/drive.wwt".into(),
            whole: true,
            extents: vec![RunExtent {
                run: run(2),
                span: ClockSpan { clock: ClockKey(1), span: span(10, 20) },
            }],
        }),
        CallOwned::Dereference(Dereference { project: OTHER }),
        CallOwned::Absorb(AbsorbOwned { project: OTHER, runs: vec![run(2)] }),
        CallOwned::PieceCut(PieceCutOwned { label: Some("day-2".into()) }),
        CallOwned::Evicted(EvictedOwned {
            run: run(1),
            tracks: vec![EvictedTrack { track: TrackId(5), span: span(10, 20) }],
            bytes_max: exact_units::Bytes::new(1 << 20),
        }),
        CallOwned::GapFrom(GapFrom { run: run(1), track: TrackId(5), from: Tick(20) }),
        CallOwned::PutBlob(StoredBlob {
            blob: BlobRef { hash: ContentHash([8; 32]), len: 40 },
            value: 2,
            parts: 2,
            lane: 3,
        }),
        CallOwned::DropBlobs(DropBlobsOwned { hashes: vec![ContentHash([8; 32])] }),
        CallOwned::EditPaths(EditPathsOwned {
            edits: vec![
                PathEditOwned::Put(PutPathOwned {
                    path: "files/new.csv".into(),
                    value: PathValueOwned {
                        content: PathContentOwned::Blob(PathBlobOwned {
                            blob: BlobRef { hash: ContentHash([8; 32]), len: 40 },
                            media_type: Some("text/csv".into()),
                        }),
                        runs: vec![run(1)],
                        blobs: vec![BlobRef { hash: ContentHash([9; 32]), len: 4 }],
                    },
                    moved_from: Some("files/old.csv".into()),
                }),
                PathEditOwned::Remove(RemovePathOwned { path: "files/old.csv".into() }),
            ],
        }),
        CallOwned::ShowPuts(ShowPutsOwned {
            show: vec![fact(1, 3), fact(2, 3)],
            hide: vec![fact(1, 2)],
            items: vec![
                ItemEditOwned::Put(item()),
                ItemEditOwned::Delete(DeleteItem { id: EntryRef::Fact(fact(1, 9)) }),
            ],
            paths: vec![PathEditOwned::Remove(RemovePathOwned { path: "data/old".into() })],
        }),
    ]
    .into_iter()
    .chain(keep_calls())
    .chain([CallOwned::Need(NeedOwned { name: "fine-clocks".into() })])
    .collect()
}

/// The calls of keep rules.
fn keep_calls() -> [CallOwned; 8] {
    let (run, track) = (run(1), TrackId(5));
    let window = KeepWindow {
        age: Some(Nanos::new(30_000_000_000)),
        bytes: Some(Bytes::new(1 << 30)),
    };
    let judge = || NamedByOwned::Judge("uds".into());
    [
        CallOwned::SetKeepRule(SetKeepRule {
            run,
            track,
            rule: Some(KeepRule::new(window, Bytes::new(1 << 20), Bytes::new(1 << 24))),
        }),
        CallOwned::KeepRuleFrom(KeepRuleFrom { run, track, next: 9 }),
        CallOwned::KeptStretch(KeptStretchOwned {
            run,
            spans: vec![KeptSpan { track, span: span(5, 9) }],
            by: judge(),
            item: Some(ItemRef { run, track, ordinal: 3 }),
            why: Some("a missed reply".into()),
            instead_of: None,
        }),
        CallOwned::HoldKept(HoldKept { of: fact(1, 9), held: false }),
        CallOwned::NotKept(NotKeptOwned {
            run,
            track,
            by: judge(),
            why: NotKeptWhy::BudgetFull,
            count: 3,
            span: span(5, 9),
        }),
        CallOwned::JudgeMarks(JudgeMarksOwned {
            run,
            track,
            judges: vec![
                MarkOfJudgeOwned { name: "uds".into(), mark: Some(Tick(7)) },
                MarkOfJudgeOwned { name: "nrc".into(), mark: None },
            ],
        }),
        CallOwned::HeldInMemory(HeldInMemory {
            run,
            track,
            held: Some(InMemory { rule: fact(1, 8), before: 4096, from: Tick(3), tick: Tick(7) }),
        }),
        CallOwned::Dropped(DroppedOwned {
            run,
            track,
            rule: fact(1, 8),
            spans: vec![DroppedSpan { span: span(5, 9), first: 1, end: 4, bytes: Bytes::new(96) }],
            why: DropWhyOwned::Unjudged(UnjudgedOwned {
                wait_max: Bytes::new(1 << 20),
                judges: vec!["uds".into(), "nrc".into()],
            }),
            overview: Some(OverviewChangeOwned {
                parts: vec![OverviewPartOwned {
                    first: 1,
                    end: 4,
                    span: span(5, 9),
                    held: OverviewHeldOwned::Here(OverviewNodesOwned {
                        numbers: 1,
                        starts: vec![5],
                        counts: vec![3],
                        mins: vec![(-1.0_f64).to_bits()],
                        maxs: vec![2.0_f64.to_bits()],
                        means: vec![0.5_f32.to_bits()],
                    }),
                }],
                replaced: Vec::new(),
            }),
        }),
    ]
}

/// The variant's name, in snake case as the trait's methods are named; a variant missing here doesn't compile.
fn method_of(call: &CallOwned) -> &'static str {
    match call {
        CallOwned::Began(_) => "began",
        CallOwned::TracksAdded(_) => "tracks_added",
        CallOwned::Put(_) => "put",
        CallOwned::Withdraw(_) => "withdraw",
        CallOwned::Cut(_) => "cut",
        CallOwned::Keep(_) => "keep",
        CallOwned::Abort(_) => "abort",
        CallOwned::Closed(_) => "closed",
        CallOwned::Recovered(_) => "recovered",
        CallOwned::Reopened(_) => "reopened",
        CallOwned::DeleteRun(_) => "delete_run",
        CallOwned::RestoreRun(_) => "restore_run",
        CallOwned::PruneTrack(_) => "prune_track",
        CallOwned::Create(_) => "create",
        CallOwned::Opened(_) => "opened",
        CallOwned::SavedAs(_) => "saved_as",
        CallOwned::Attach(_) => "attach",
        CallOwned::Relink(_) => "relink",
        CallOwned::Detach(_) => "detach",
        CallOwned::PutItem(_) => "put_item",
        CallOwned::DeleteItem(_) => "delete_item",
        CallOwned::PutMapSegment(_) => "put_map_segment",
        CallOwned::DropMapSegment(_) => "drop_map_segment",
        CallOwned::Pin(_) => "pin",
        CallOwned::Unpin(_) => "unpin",
        CallOwned::StoreTransaction(_) => "store_transaction",
        CallOwned::RestorePoint(_) => "restore_point",
        CallOwned::Prune(_) => "prune",
        CallOwned::Compact(_) => "compact",
        CallOwned::SetMirror(_) => "set_mirror",
        CallOwned::MirrorFailed(_) => "mirror_failed",
        CallOwned::EndMirror(_) => "end_mirror",
        CallOwned::Combine(_) => "combine",
        CallOwned::Undo(_) => "undo",
        CallOwned::Redo(_) => "redo",
        CallOwned::Revert(_) => "revert",
        CallOwned::Gap(_) => "gap",
        CallOwned::DefineActor(_) => "define_actor",
        CallOwned::PutItems(_) => "put_items",
        CallOwned::EditItems(_) => "edit_items",
        CallOwned::Reference(_) => "reference",
        CallOwned::Dereference(_) => "dereference",
        CallOwned::Absorb(_) => "absorb",
        CallOwned::PieceCut(_) => "piece_cut",
        CallOwned::Evicted(_) => "evicted",
        CallOwned::GapFrom(_) => "gap_from",
        CallOwned::PutBlob(_) => "put_blob",
        CallOwned::DropBlobs(_) => "drop_blobs",
        CallOwned::EditPaths(_) => "edit_paths",
        CallOwned::ShowPuts(_) => "show_puts",
        CallOwned::SetKeepRule(_) => "set_keep_rule",
        CallOwned::KeepRuleFrom(_) => "keep_rule_from",
        CallOwned::KeptStretch(_) => "kept_stretch",
        CallOwned::HoldKept(_) => "hold_kept",
        CallOwned::NotKept(_) => "not_kept",
        CallOwned::Dropped(_) => "dropped",
        CallOwned::JudgeMarks(_) => "judge_marks",
        CallOwned::HeldInMemory(_) => "held_in_memory",
        CallOwned::Need(_) => "need",
        CallOwned::Unknown(_) => "",
    }
}

fn entry(call: CallOwned, inverse: Vec<CallOwned>) -> EntryOwned {
    EntryOwned {
        wall: Tick(1_763_200_000_000_000_000),
        actor: Actor { id: ActorId(9), session: 0x1234_5678 },
        open: OpenId(42),
        call,
        inverse,
        place: Some(7),
        clocks: vec![crate::slots::kept_clock(run(7))],
    }
}

/// Every call round-trips in an entry, owned and borrowed, with an inverse of other calls.
#[test]
fn every_call_round_trips_in_an_entry() {
    let calls = every_call();
    for call in &calls {
        rt(call);
        let bytes = rt(&entry(call.clone(), vec![CallOwned::Closed(RunOnly { run: run(1) }), call.clone()]));
        let read = Entry::from_ww_bytes(&bytes).expect("decodes borrowed");
        assert_eq!(read.call.track(), call.track(), "{call:?}");
        assert_eq!(read.call.run(), call.run());
    }
    rt(&EntryRef::Fact(fact(1, u64::MAX)));
    rt(&Refusal::Missing(Missing::Track { run: run(1), track: TrackId(5) }));
    rt(&Refusal::Pruned { run: run(1), track: TrackId(5) });
    rt(&Refusal::NotUndoable {
        of: EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 0 }),
    });
}

/// A call about one run goes on its facts track, an undo on the track of what it undoes, the rest on the project
/// track.
#[test]
fn each_call_takes_its_track() {
    for call in every_call() {
        let want = match method_of(&call) {
            "began" | "tracks_added" | "put" | "withdraw" | "cut" | "keep" | "abort" | "closed" | "recovered" | "reopened"
            | "delete_run" | "restore_run" | "prune_track" | "gap" | "gap_from" | "evicted" | "undo" | "set_keep_rule"
            | "keep_rule_from" | "kept_stretch" | "hold_kept" | "not_kept" | "dropped" | "judge_marks" | "held_in_memory" => {
                EntryTrack::Facts(run(1))
            }
            _ => EntryTrack::Project,
        };
        assert_eq!(call.track(), want, "{call:?}");
    }
}

/// The trait walked from the source has one method per call, of the call's name, each taking one argument and
/// returning the entry or a refusal. The source, not the saved bundle: a call added since the last release counts.
#[test]
fn the_trait_has_a_method_per_call() {
    let walked = wire_weaver_core::load_crate(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("walks");
    let bytes = ww_self::snapshot::encode(&walked).expect("encodes");
    let bundle = ww_self::snapshot::decode(&bytes).expect("decodes");
    let project = bundle
        .traits
        .iter()
        .find_map(|t| match t {
            ww_self::ApiLevelLocationOwned::InLine { level, .. } if level.trait_name == "Project" => Some(level),
            _ => None,
        })
        .expect("the Project trait is in the bundle");
    let mut methods = BTreeSet::new();
    for item in &project.items {
        let ww_self::ApiItemKindOwned::Method { args, return_ty, .. } = &item.kind else {
            panic!("{} is not a method", item.ident);
        };
        assert_eq!(args.len(), 1, "{} takes the call's payload", item.ident);
        assert!(return_ty.is_some(), "{} returns", item.ident);
        methods.insert(item.ident.clone());
    }
    let calls = every_call();
    let named: BTreeSet<String> = calls.iter().map(|c| method_of(c).to_owned()).collect();
    assert_eq!(named.len(), calls.len(), "one sample of each call");
    assert_eq!(methods, named);
}
