//! `review-comments`: two people review a CAN and video recording. Threads with replies on items, on stretches across
//! tracks, on a time, on the project and on a clock without a map; resolves, edits, undo and redo; a rerun of the CAN
//! frames under the threads; a reload from disk; export as Markdown, CSV and JSON, and the CSV imported elsewhere.

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{
    Actor, ActorDefOwned, ActorId, ActorKind, AnchorOwned, CallOwned, ClockKey, CommentOwned, EntryRef, ItemRef, OnOwned, Place, RunId,
    ThreadState, TrackId,
};
use eventfull_export::{Export, csv, import_csv, json, markdown, read_csv};
use eventfull_samples::media::VIDEO_FRAME;
use eventfull_samples::store::{ERROR_EVERY, FRAMES, SampleStore, VIDEO_FRAMES};
use eventfull_scenario::{Scenario, ScenarioEntry, Setup, Size, Stage, StepCtx, StepError, StepInfo};
use eventfull_store::{AnchorState, Catalogue, Follow, GoneWhy, ResolvedThread, Store, StoreOptions, Thread, ThreadFilter, ViewClock};
use eventfull_time::{AxisAnchor, Clock, FloatSecs, Tick, TickSpan};
use eventfull_view::comments::{AnchorEnv, CommentView};
use eventfull_view::decode::Decoders;
use eventfull_view::edit::{EditAction, Editor};
use eventfull_view::{EditIntent, Selection, ViewState, Window};

inventory::submit! {
    ScenarioEntry {
        name: "review-comments",
        title: "Two people review a recording",
        about: "Hundreds of comment threads by two people on a CAN and video recording, then undo, a rerun under the \
                threads, a reload, export and CSV import.",
        make: ReviewComments::make,
    }
}

const STEPS: &[StepInfo] = &[
    StepInfo {
        name: "write",
        about: "a project with a closed run of CAN frames, errors, a current and video",
    },
    StepInfo {
        name: "comment",
        about: "threads and replies by two actors, on selections across tracks",
    },
    StepInfo {
        name: "resolve",
        about: "every fifth thread resolved in a batch, some roots edited",
    },
    StepInfo {
        name: "undo",
        about: "each actor undoes their newest entries and redoes them",
    },
    StepInfo {
        name: "rerun",
        about: "a rerun of part of the CAN frames put over the run: anchors say what they find",
    },
    StepInfo {
        name: "reload",
        about: "a second open of the file finds the same threads and resolutions",
    },
    StepInfo {
        name: "export",
        about: "the reopened threads as Markdown, CSV and JSON",
    },
    StepInfo {
        name: "import",
        about: "the CSV imported into another project, then undone",
    },
];

const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BO: Actor = Actor { id: ActorId(2), session: 1 };
/// A clock no track of the project counts and no map reaches.
const ELSEWHERE: ClockKey = ClockKey(0xE15E);
/// Frames the rerun covers: from the first of these up to the second.
const RERUN: (usize, usize) = (8_000, 12_000);
/// Items an items anchor names.
const ITEMS: usize = 3;
/// Roots edited, and entries each actor undoes.
const EDITS: usize = 20;
const UNDOS: usize = 10;

/// What the view needs to place the sample's anchors: every track counts the host's clock.
struct Env {
    clock: ClockKey,
    starts: Vec<i64>,
    frames: TrackId,
    errors: TrackId,
    video: TrackId,
}

impl AnchorEnv for Env {
    fn track_clock(&self, _: TrackId) -> Option<ClockKey> {
        Some(self.clock)
    }

    fn map(&self, _: TickSpan, _: ClockKey, _: ClockKey) -> Option<TickSpan> {
        None
    }

    fn item_span(&self, item: &ItemRef) -> Option<TickSpan> {
        let n = usize::try_from(item.ordinal).ok()?;
        let (start, length) = if item.track == self.frames {
            (*self.starts.get(n)?, 0)
        } else if item.track == self.errors {
            (*self.starts.get(n.checked_mul(ERROR_EVERY)?)?, 0)
        } else if item.track == self.video {
            (i64::try_from(n).ok()?.checked_mul(VIDEO_FRAME.0)?, VIDEO_FRAME.0)
        } else {
            return None;
        };
        TickSpan::new(Tick(start), Tick(start.checked_add(length)?))
    }
}

/// What thread `n` is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    /// CAN frames from this ordinal.
    Frames(usize),
    /// A stretch of the frames and the errors tracks.
    FramesAndErrors,
    /// A stretch of the frames and the video tracks.
    FramesAndVideo,
    Time,
    Video,
    Project,
    OtherClock,
}

fn about(n: usize) -> About {
    match n % 6 {
        0 => About::Frames((n * 37) % (FRAMES - ITEMS)),
        1 => About::FramesAndErrors,
        2 => About::FramesAndVideo,
        3 => About::Time,
        4 => About::Video,
        _ if n % 12 == 5 => About::Project,
        _ => About::OtherClock,
    }
}

/// Threads whose root a CSV carries: on time alone or on the project.
fn is_carried(about: About) -> bool {
    matches!(about, About::Time | About::Project)
}

struct Written {
    sample: SampleStore,
    env: Env,
    view: ViewState,
    clock: Clock,
    /// The roots, by thread number.
    roots: Vec<EntryRef>,
    rerun: Option<RunId>,
    /// The second open of the file.
    reopened: Option<Store>,
    /// The CSV export.
    csv: String,
}

pub(crate) struct ReviewComments {
    scratch: PathBuf,
    seed: u64,
    threads: usize,
    written: Option<Written>,
}

/// A thread's posts and state, without the entries that last wrote them.
type Content = (EntryRef, Vec<(EntryRef, CommentOwned)>, bool);

fn content(t: &Thread) -> Content {
    (t.root.id, t.posts().map(|p| (p.id, p.comment.clone())).collect(), t.is_resolved())
}

fn contents(store: &Store) -> Vec<Content> {
    store.project().threads(&ThreadFilter::default()).iter().map(content).collect()
}

fn comment(text: String, tags: &[&str]) -> CommentOwned {
    CommentOwned {
        text,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        state: None,
    }
}

/// Every thread resolved on a view on the host's clock.
fn resolved(store: &Store, clock: ClockKey) -> Result<Vec<ResolvedThread>, StepError> {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[])?;
    let view = ViewClock { clock, tracks: catalogue.tracks() };
    Ok(store.threads(&ThreadFilter::default(), Some(view))?)
}

/// A comment view of every thread of `store`.
fn comment_view(store: &Store, env: &Env) -> Result<CommentView, StepError> {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[])?;
    let mut comments = CommentView::new(env.clock);
    comments.refresh(store, Some(ViewClock { clock: env.clock, tracks: catalogue.tracks() }), env)?;
    Ok(comments)
}

impl Written {
    fn store(&self) -> &Arc<Store> {
        &self.sample.store
    }

    fn span(&self, first: usize, last: usize) -> Result<TickSpan, StepError> {
        let at = |i: usize| self.env.starts.get(i).copied().ok_or("no such frame");
        TickSpan::new(Tick(at(first)?), Tick(at(last)?)).ok_or_else(|| "frames out of order".into())
    }

    /// Posts thread `n` as `actor`, through the composer where a selection says what it is about.
    fn root(&mut self, n: usize, actor: Actor) -> Result<EntryRef, StepError> {
        let o = (n * 37) % (FRAMES - 10);
        let run = self.sample.run;
        let items =
            |track: TrackId, first: usize, count: usize| (first..first + count).map(move |i| ItemRef { run, track, ordinal: i as u64 });
        let selection = match about(n) {
            About::Frames(first) => Selection::new(items(self.env.frames, first, ITEMS), None),
            About::FramesAndErrors => Selection::range_on(self.span(o, o + 5)?, [self.env.frames, self.env.errors]),
            About::FramesAndVideo => Selection::range_on(self.span(o, o + 5)?, [self.env.frames, self.env.video]),
            About::Time => Selection::new([], Some(self.span(o, o + 5)?)),
            About::Video => Selection::new(items(self.env.video, n % (VIDEO_FRAMES as usize - 2), 2), None),
            About::Project => return self.post(actor, Vec::new(), None, comment(format!("thread {n}: overall"), &["plan"])),
            About::OtherClock => {
                let anchor = AnchorOwned {
                    clock: ELSEWHERE,
                    place: Place::At(Tick(i64::try_from(n)?)),
                    on: OnOwned::Time,
                    run: None,
                };
                return self.post(actor, vec![anchor], None, comment(format!("thread {n}: on the other box"), &[]));
            }
        };
        self.view.select(selection);
        let mut comments = CommentView::new(self.env.clock);
        comments.compose(&self.view, &self.env)?.text = format!("thread {n}: look here #can");
        let written = comments.post(&mut Editor::new(actor, self.env.clock), self.store())?;
        Ok(written.made().expect("an Editor makes each change in the project it is given"))
    }

    fn post(
        &self,
        actor: Actor,
        anchors: Vec<AnchorOwned>,
        parent: Option<EntryRef>,
        comment: CommentOwned,
    ) -> Result<EntryRef, StepError> {
        let intent = EditIntent::Post { anchors, parent, comment };
        Ok(Editor::new(actor, self.env.clock).run(self.store(), EditAction::Intent(intent))?)
    }
}

impl ReviewComments {
    #[expect(clippy::unnecessary_wraps, reason = "the signature ScenarioEntry::make takes")]
    fn make(setup: &Setup<'_>) -> Result<Box<dyn Scenario>, StepError> {
        let threads = match setup.size {
            Size::Test => 500,
            Size::Bench => 1_000,
            Size::Full => 2_000,
        };
        Ok(Box::new(Self {
            scratch: setup.scratch.to_path_buf(),
            seed: setup.seed,
            threads,
            written: None,
        }))
    }

    fn written(&mut self) -> Result<&mut Written, StepError> {
        self.written.as_mut().ok_or_else(|| "no project yet".into())
    }

    fn write(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let sample = SampleStore::with_video_in(&self.scratch, self.seed)?;
        for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
            let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
            sample.store.call_as(actor, CallOwned::DefineActor(def))?;
        }
        let clock = eventfull_samples::ns_clock()?;
        let key = clock.key();
        let video = *sample.more.first().ok_or("the sample has no video track")?;
        let env = Env {
            clock: key,
            starts: eventfull_datagen::bursty(FRAMES, self.seed).starts,
            frames: sample.tracks[0],
            errors: sample.tracks[1],
            video,
        };
        let view = ViewState::new(clock.clone(), Window::new(AxisAnchor::new(key, Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0))?)?;
        ctx.count("CAN frames", FRAMES as u64, "items");
        ctx.count("video packets", VIDEO_FRAMES, "items");
        self.written = Some(Written {
            sample,
            env,
            view,
            clock,
            roots: Vec::new(),
            rerun: None,
            reopened: None,
            csv: String::new(),
        });
        Ok(())
    }

    fn comment(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let threads = self.threads;
        let w = self.written()?;
        let mut replies = 0;
        for n in 0..threads {
            let (author, other) = if n % 2 == 0 { (ANA, BO) } else { (BO, ANA) };
            let root = w.root(n, author)?;
            w.roots.push(root);
            for k in 0..n % 3 {
                w.post(other, Vec::new(), Some(root), comment(format!("reply {k} to thread {n}"), &[]))?;
                replies += 1;
            }
        }
        ctx.count("threads", threads as u64, "");
        ctx.count("replies", replies, "");
        let found = w.store().project().threads(&ThreadFilter::default());
        ctx.check_eq("threads read back", &found.len(), &threads);
        ctx.check_eq(
            "posts read back",
            &found.iter().map(|t| t.posts().count()).sum::<usize>(),
            &(threads + replies as usize),
        );
        let named = found.iter().flat_map(Thread::posts).all(|p| matches!(p.byline(), Some("Ana" | "Bo")));
        ctx.check("every post names its author", named, "");
        let across = found.iter().filter(|t| t.anchors.len() == 2).count();
        let want = (0..threads).filter(|&n| matches!(about(n), About::FramesAndErrors | About::FramesAndVideo)).count();
        ctx.check_eq("threads anchored on two tracks", &across, &want);
        Ok(())
    }

    fn resolve(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let w = self.written()?;
        let mut comments = comment_view(w.store(), &w.env)?;
        let mut ana = Editor::new(ANA, w.env.clock);
        let fifth: Vec<EntryRef> = w.roots.iter().copied().step_by(5).collect();
        let batch = comments.set_state_all(&fifth, ThreadState::Resolved, &mut ana, w.store());
        ctx.count("resolved", fifth.len() as u64, "threads");
        let open = ThreadFilter {
            state: Some(eventfull_store::Openness::Resolved),
            ..ThreadFilter::default()
        };
        ctx.check_eq(batch.summary("resolve"), &w.store().project().threads(&open).len(), &fifth.len());

        let mut bo = Editor::new(BO, w.env.clock);
        // Bo's own roots are the odd threads
        let edited: Vec<EntryRef> = w.roots.iter().copied().skip(1).step_by(2).take(EDITS).collect();
        for &root in &edited {
            comments.refresh(w.store(), None, &w.env)?;
            comments.compose_edit(root)?.text.push_str(" (checked)");
            comments.post(&mut bo, w.store())?;
        }
        let versions = edited.iter().filter(|&&root| w.store().post_history(root).len() == 2).count();
        ctx.check_eq("edited roots with two versions", &versions, &edited.len());
        Ok(())
    }

    fn undo(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let w = self.written()?;
        let before = contents(w.store());
        for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
            let mut editor = Editor::new(actor, w.env.clock);
            let mut comments = CommentView::new(w.env.clock);
            for _ in 0..UNDOS {
                comments.undo(&mut editor, w.store())?;
            }
            let undone = contents(w.store()) != before;
            ctx.check(format!("{name}'s undos change the threads"), undone, "");
            for _ in 0..UNDOS {
                comments.redo(&mut editor, w.store())?;
            }
            ctx.check(format!("{name}'s redos bring them back"), contents(w.store()) == before, "");
        }
        Ok(())
    }

    fn rerun(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let w = self.written()?;
        let starts = &w.env.starts;
        // halfway between two frames, so no anchor's tick lies on an edge of the range
        let edge = |i: usize| -> Result<i64, StepError> {
            let (a, b) = (starts.get(i - 1).ok_or("no frame")?, starts.get(i).ok_or("no frame")?);
            Ok(a + (b - a) / 2)
        };
        let span = TickSpan::new(Tick(edge(RERUN.0)?), Tick(edge(RERUN.1)?)).ok_or("an empty rerun")?;
        let rerun = w.sample.rerun_frames(starts, Some(span))?;
        w.rerun = Some(rerun);
        let found = resolved(w.store(), w.env.clock)?;
        let (mut older, mut no_map, mut wrong) = (0, 0, Vec::new());
        for (n, root) in w.roots.iter().enumerate() {
            let t = found.iter().find(|t| t.thread.root.id == *root).ok_or("a thread is gone")?;
            let want = match about(n) {
                // an anchor with any frame outside the range still finds the first run
                About::Frames(first) if first >= RERUN.0 && first + ITEMS <= RERUN.1 => AnchorState::OlderResult { shown: vec![rerun] },
                About::OtherClock => AnchorState::NoMap,
                _ => AnchorState::Exact,
            };
            older += u64::from(matches!(want, AnchorState::OlderResult { .. }));
            no_map += u64::from(want == AnchorState::NoMap);
            if t.resolved.iter().any(|r| r.state != want) {
                wrong.push((n, t.resolved.iter().map(|r| r.state.clone()).collect::<Vec<_>>(), want));
            }
        }
        ctx.count("anchors on an older result", older, "threads");
        ctx.count("anchors without a map", no_map, "threads");
        ctx.check("some anchors fall under the rerun", older > 0, "");
        let first_wrong = wrong.first().map_or_else(String::new, |w| format!("{w:?}"));
        ctx.check("every anchor resolves or says why not", wrong.is_empty(), first_wrong);

        // a run the project never held: gone, not an older result
        let never = RunId { record: [7; 16], nonce: 0 };
        let first = ItemRef { run: never, track: w.env.frames, ordinal: 0 };
        let anchor = AnchorOwned {
            clock: w.env.clock,
            place: Place::At(Tick(0)),
            on: OnOwned::Items { first, count: 1, field: String::new() },
            run: None,
        };
        let timeline = w.store().timeline()?;
        let state = timeline.resolve(&anchor, None)?.state;
        ctx.check_eq("a run never written", &state, &AnchorState::Gone(GoneWhy::UnknownRun));
        Ok(())
    }

    fn reload(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let w = self.written()?;
        w.store().project().flush()?;
        let path = w.sample.project_path().to_path_buf();
        ctx.count("project file", std::fs::metadata(&path)?.len(), "B");
        let t0 = std::time::Instant::now();
        let other = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh)?;
        let found = resolved(&other, w.env.clock)?;
        ctx.millis("open and resolve", t0.elapsed());
        let same = found == resolved(w.store(), w.env.clock)?;
        ctx.check("the same threads and resolutions", same, "");
        w.reopened = Some(other);
        Ok(())
    }

    fn export(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let threads = self.threads;
        let w = self.written()?;
        let store = w.reopened.as_ref().ok_or("not reopened")?;
        let comments = comment_view(store, &w.env)?;
        let export = Export { view: &comments, clock: &w.clock };
        let md = markdown(&export, store, &Decoders::default())?;
        let csv = csv(&export)?;
        let json = json(&export)?;
        for (name, text) in [("Markdown", &md), ("CSV", &csv), ("JSON", &json)] {
            ctx.count(name, text.len() as u64, "B");
        }
        let sections = md.lines().filter(|l| l.starts_with("## ")).count();
        ctx.check_eq("Markdown sections", &sections, &threads);
        let posts: usize = comments.threads().iter().map(|t| t.thread().posts().count()).sum();
        let (_, skipped) = read_csv(csv.as_bytes(), &w.clock)?;
        let left = (0..threads).filter(|&n| !is_carried(about(n))).count();
        ctx.check_eq("CSV threads on more than time", &skipped.threads, &left);
        ctx.check_eq("JSON comments", &json.matches("\"wall_ns\"").count(), &posts);
        w.csv = csv;
        Ok(())
    }

    fn import(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let threads = self.threads;
        let scratch = self.scratch.clone();
        let w = self.written()?;
        let dir = tempfile::tempdir_in(scratch)?;
        let other = Store::open(&dir.path().join("imported.wwt"), StoreOptions::deterministic())?;
        let imported = import_csv(&other, ANA, &w.clock, w.csv.as_bytes())?;
        let carried: Vec<EntryRef> = (0..threads).filter(|&n| is_carried(about(n))).filter_map(|n| w.roots.get(n).copied()).collect();
        ctx.count("imported", imported.threads as u64, "threads");
        ctx.count("left out", imported.skipped.threads as u64, "threads");
        ctx.check_eq("threads imported", &imported.threads, &carried.len());
        ctx.check_eq("threads left out", &imported.skipped.threads, &(threads - carried.len()));

        let words = |t: &Thread| {
            let posts: Vec<_> = t
                .posts()
                .map(|p| (p.byline().map(str::to_owned), p.comment.text.clone(), p.comment.tags.clone(), p.comment.state))
                .collect();
            (t.anchors.clone(), t.is_resolved(), posts)
        };
        let mut want: Vec<_> = w.store().project().threads(&ThreadFilter::default());
        want.retain(|t| carried.contains(&t.root.id));
        let mut anchors = want.iter().flat_map(|t| &t.anchors);
        ctx.check("each exported anchor names a run of its clock", anchors.all(|a| a.run.is_some()), "");
        // a CSV names no run, and the project it comes into has none that defines the clock: there its key says it alone
        for a in want.iter_mut().flat_map(|t| &mut t.anchors) {
            a.run = None;
        }
        let mut want: Vec<_> = want.iter().map(words).collect();
        let mut got: Vec<_> = other.project().threads(&ThreadFilter::default()).iter().map(words).collect();
        want.sort_by_key(|t| t.2.first().map(|p| p.1.clone()));
        got.sort_by_key(|t| t.2.first().map(|p| p.1.clone()));
        ctx.check_eq("threads read back from the CSV", &got.len(), &want.len());
        let differs = got.iter().zip(&want).find(|(g, w)| g != w).map_or_else(String::new, |d| format!("{d:?}"));
        ctx.check("the imported threads read as the exported", got == want, differs);
        other.undo_as(ANA)?;
        ctx.check_eq("threads after one undo", &other.project().threads(&ThreadFilter::default()).len(), &0);
        Ok(())
    }
}

impl Scenario for ReviewComments {
    fn steps(&self) -> &'static [StepInfo] {
        STEPS
    }

    fn step(&mut self, i: usize, ctx: &mut StepCtx) -> Result<(), StepError> {
        match i {
            0 => self.write(ctx),
            1 => self.comment(ctx),
            2 => self.resolve(ctx),
            3 => self.undo(ctx),
            4 => self.rerun(ctx),
            5 => self.reload(ctx),
            6 => self.export(ctx),
            7 => self.import(ctx),
            _ => Err(format!("review-comments has no step {i}").into()),
        }
    }

    fn stage(&self) -> Stage {
        let Some(w) = &self.written else { return Stage::default() };
        let mut notes = vec![format!("threads: {}", w.roots.len())];
        if w.rerun.is_some() {
            notes.push("CAN frames rerun in part: threads there are on an older result".to_owned());
        }
        Stage {
            store: Some(Arc::clone(w.store())),
            span: TickSpan::new(Tick(0), Tick(w.env.starts.get(2_000).copied().unwrap_or(1))),
            notes,
            comments: true,
        }
    }
}
