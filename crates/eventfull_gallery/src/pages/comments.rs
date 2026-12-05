//! The comments panel page (MRK-4): the timeline over the sample store with the comments panel beside it, four threads
//! by two people, one resolved, one open in the panel. The Lane and panel page adds the commentary lane, which reads the
//! timeline's own comment view, as the panel then does.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_core::{Actor, ActorDefOwned, ActorId, ActorKind, CallOwned, ClockKey, EntryRef, ItemRef, ThreadState, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_store::Store;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::comment_panel::{CommentPanel, PanelContext};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::comments::{AnchorEnv, CommentError, CommentView};
use eventfull_view::edit::Editor;
use eventfull_view::{LayoutOwned, Selection, ViewState, Window};

use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Comments panel",
        group: "Assembly",
        element: "Comments",
        order: 990,
        story: Story {
            problem: "A capture reviewed by several people gathers dozens of comment threads across hours of data. On \
                      the timeline alone a person cannot see which are still open, who asked what, or close the ten \
                      that one fix answered without hunting each one down.",
            setup: "The timeline over the sample store with the comments panel beside it. Ana and Bo left four \
                    threads on the CAN, error and phase tracks; one is resolved, Bo's clipping thread is open below the \
                    list. The panel acts as Ana.",
            try_it: "Filter by state, author, tag or a track, or search the text. Click a row: the thread opens and the \
                     timeline's cursor jumps to it. Reply, resolve and reopen; edit a post and unfold its history. Tick \
                     threads and resolve or delete them together, then Undo takes back one thread at a time.",
            solution: "The panel draws the host's CommentView, the same threads, filter and focus the commentary lane \
                       reads, so a thread opened in either is open in both. Every change goes through the host's Editor \
                       as one entry; a batch is one entry per thread, so one undo takes back one thread.",
        },
        make: || Box::new(CommentsPage::new(false)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lane and panel",
        group: "Assembly",
        element: "Comments",
        order: 995,
        story: Story {
            problem: "A reviewer reads findings in a list and checks each against the data. Two separate views of the \
                      threads would disagree on which one is open.",
            setup: "The timeline with the commentary lane under its ruler and the comments panel beside it, over the \
                    same four threads. Both read one comment view. Both act as Ana.",
            try_it: "Click a mark on the lane: the panel opens that thread. Click a row of the panel: the lane focuses \
                     it and the cursor jumps. Filter in the panel: the lane shows the same threads.",
            solution: "The timeline owns the CommentView and the host lends it to the panel each frame, so filter, \
                       focus and draft are one.",
        },
        make: || Box::new(CommentsPage::new(true)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 7;
/// The run's end on the host's clock, and the window shown first.
const RUN_END: Tick = Tick(2_000_000_000);
/// How long a stretch each thread is about, on the host's clock: 40 ms.
const NOTE_SPAN: Tick = Tick(40_000_000);
/// The panel's width beside the timeline.
const PANEL_PX: f32 = 380.0;
const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BO: Actor = Actor { id: ActorId(2), session: 2 };

/// Every sample track counts the view's clock, nanoseconds of the host.
struct OneClock(ClockKey);

impl AnchorEnv for OneClock {
    fn track_clock(&self, _track: TrackId) -> Option<ClockKey> {
        Some(self.0)
    }

    fn map(&self, _span: TickSpan, _from: ClockKey, _to: ClockKey) -> Option<TickSpan> {
        None
    }

    fn item_span(&self, _item: &ItemRef) -> Option<TickSpan> {
        None
    }
}

/// The sample store with its threads, and what the panel works on.
struct Scene {
    sample: SampleStore,
    comments: CommentView,
    editor: Editor,
    view: ViewState,
    env: OneClock,
    /// The thread open when the page first shows.
    first: Option<EntryRef>,
}

struct CommentsPage {
    scene: Result<Scene, String>,
    timeline: Option<Result<Timeline, String>>,
    layout: LayoutOwned,
    panel: CommentPanel,
    error: Option<String>,
    /// Whether the timeline shows the commentary lane and lends its comment view to the panel.
    lane: bool,
}

impl CommentsPage {
    fn new(lane: bool) -> Self {
        Self {
            scene: scene().map_err(|e| e.to_string()),
            timeline: None,
            layout: LayoutOwned::new("comments"),
            panel: CommentPanel::new(),
            error: None,
            lane,
        }
    }
}

/// The sample store, Ana and Bo named, their four threads.
fn scene() -> Result<Scene, Box<dyn std::error::Error>> {
    let sample = SampleStore::new(SEED)?;
    for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
        let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
        sample.store.call_as(actor, CallOwned::DefineActor(def))?;
    }
    let clock = eventfull_samples::ns_clock()?;
    let key = clock.key();
    let view = ViewState::new(clock, Window::new(AxisAnchor::new(key, Tick(0)), 0.0, 2.0)?)?;
    let env = OneClock(key);
    let clipped = Poster { store: &sample.store, view: &view, env: &env }.threads(sample.tracks)?;
    Ok(Scene {
        comments: CommentView::new(key),
        editor: Editor::new(ANA, key),
        view,
        env,
        first: Some(clipped),
        sample,
    })
}

/// Posts the page's threads as their authors.
struct Poster<'a> {
    store: &'a Store,
    view: &'a ViewState,
    env: &'a OneClock,
}

impl Poster<'_> {
    /// The four threads on the CAN, error and phase tracks; Bo's clipping thread, the one open first.
    fn threads(&self, [can, errors, phase]: [TrackId; 3]) -> Result<EntryRef, CommentError> {
        self.post(ANA, Tick(180_000_000), can, "Spike on the bus right after power-up #can")?;
        let burst = self.post(BO, Tick(620_000_000), errors, "Error burst: stuff bits or a bad termination? #can")?;
        self.reply(ANA, burst, "Termination; the scope shows ringing.", None)?;
        self.reply(BO, burst, "Fixed with the 120 ohm on the far end.", Some(ThreadState::Resolved))?;
        let clipped = self.post(BO, Tick(1_240_000_000), phase, "Phase current clips at the top #rf")?;
        self.reply(ANA, clipped, "The gain stage saturates above 9 A.", None)?;
        self.post(ANA, Tick(1_700_000_000), phase, "Does the ripple match the PWM period?")?;
        Ok(clipped)
    }

    /// A thread by `actor` on `track`, [NOTE_SPAN] from `start`.
    fn post(&self, actor: Actor, start: Tick, track: TrackId, text: &str) -> Result<EntryRef, CommentError> {
        let span = TickSpan::new(start, Tick(start.0 + NOTE_SPAN.0)).ok_or(CommentError::NothingToAnchor)?;
        let mut v = self.view.clone();
        v.select(Selection::range_on(span, [track]));
        let key = self.view.clock().key();
        let mut comments = CommentView::new(key);
        comments.compose(&v, self.env)?.text = text.to_owned();
        let written = comments.post(&mut Editor::new(actor, key), self.store)?;
        Ok(written.made().expect("an editor makes the change in the project"))
    }

    /// A reply by `actor` to the thread of `root`, changing its state to `state`.
    fn reply(&self, actor: Actor, root: EntryRef, text: &str, state: Option<ThreadState>) -> Result<EntryRef, CommentError> {
        let key = self.view.clock().key();
        let mut comments = CommentView::new(key);
        comments.refresh(self.store, None, self.env)?;
        let d = comments.compose_reply(root)?;
        d.text = text.to_owned();
        d.state = state;
        let written = comments.post(&mut Editor::new(actor, key), self.store)?;
        Ok(written.made().expect("an editor makes the change in the project"))
    }
}

impl Scene {
    fn store(&self) -> &Arc<Store> {
        &self.sample.store
    }
}

impl Page for CommentsPage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let scene = match &mut self.scene {
            Ok(s) => s,
            Err(e) => {
                ui.label(RichText::new(format!("No sample store: {e}")).color(g.theme.colors.error));
                return;
            }
        };
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let lane = self.lane;
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(scene.store()), ui.ctx(), &scene.view).map_err(|e| e.to_string())?;
            if lane {
                let key = scene.view.clock().key();
                t.set_editor(Some(Editor::new(ANA, key)));
                for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
                    t.set_actor_name(actor.id, name);
                }
                t.set_comments(Some(CommentView::new(key)));
            }
            Ok(t)
        });
        let Ok(timeline) = timeline else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let split = (rect.right() - PANEL_PX).max(rect.left());
        let (left, right) = (rect.with_max_x(split), rect.with_min_x(split));
        let frame = Frame {
            title: "sample store",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), RUN_END),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut lanes = ui.new_child(UiBuilder::new().max_rect(left));
        self.error = timeline
            .show(&mut lanes, left, &g.theme, &mut scene.view, &mut self.layout, &frame, None)
            .err()
            .map(|e| e.to_string());
        let mut side = ui.new_child(UiBuilder::new().max_rect(right.shrink2(egui::vec2(8.0, 0.0))));
        let tracks = Arc::clone(timeline.tracks());
        let comments = match timeline.comments_mut() {
            Some(shared) => shared,
            None => &mut scene.comments,
        };
        let cx = PanelContext {
            store: &scene.sample.store,
            comments: &mut *comments,
            writer: &mut scene.editor,
            view: &mut scene.view,
            env: &scene.env,
            tracks: Some(&tracks),
        };
        self.panel.show(&mut side, &g.theme, cx);
        // the first thread opens once the panel has read the threads
        if let Some(first) = scene.first.take()
            && let Err(e) = comments.focus(first)
        {
            self.error = Some(e.to_string());
        }
    }
}
