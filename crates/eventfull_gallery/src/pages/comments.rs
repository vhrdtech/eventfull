//! The commentary lane page (MRK-5): threads by several people under the ruler, stacked where they overlap and grouped
//! where the rows run out, one resolved, one about the whole project, one focused with its anchors lit on two lanes.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_core::{Actor, ActorId, AnchorOwned, CommentOwned, EntryRef, OnOwned, Place, ThreadState, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, ClockKey, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::comments::CommentView;
use eventfull_view::edit::{EditAction, Editor};
use eventfull_view::{EditIntent, LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Commentary lane",
        group: "Assembly",
        element: "Commentary lane",
        order: 965,
        story: Story {
            problem: "A finding in a recording is worth little once its finder has moved on: what was seen, where, and \
                      what the others answered must stay beside the data, findable later.",
            setup: "A store of CAN frames and a motor's phase with threads by ana, ben and an agent: two overlapping, \
                    three crowded into one stretch, one resolved, one about the whole project. The thread on two \
                    lanes is focused.",
            try_it: "Rest on a mark: the thread. Click a mark to focus it, its anchors lit on their lanes; click a \
                     crowded mark to part it. Select a stretch and press C to post a thread; Ctrl+Enter posts. \
                     Alt+N and Alt+Shift+N step between threads, Alt+A between the focused thread's anchors, Escape \
                     lets go. Zoom in: an anchor out of the window is counted at the lane's end.",
            solution: "Threads are user items in the project: a post is one edit, undone with Ctrl+Z. The comment view \
                       reads them from the store, places each on the view's clock, and lays the lane out in rows with \
                       count marks; the widget paints it and lights the focused thread's anchors on their lanes.",
        },
        make: || Box::new(CommentsPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// The window shown first, its start and span in seconds.
const WINDOW_S: (f64, f64) = (0.0, 2.0);
/// The run a double-click fits, ns.
const RUN_NS: i64 = 2_000_000_000;
/// The people of the sample threads, and the person at the page.
const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BEN: Actor = Actor { id: ActorId(2), session: 1 };
const AGENT: Actor = Actor { id: ActorId(3), session: 1 };
const YOU: Actor = Actor { id: ActorId(4), session: 1 };

struct CommentsPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Result<Timeline, String>>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The thread focused once the timeline has read it.
    focus: Option<EntryRef>,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

/// A span from `a` to `b` seconds.
fn secs(a: f64, b: f64) -> Option<TickSpan> {
    let ns = |s: f64| Tick((s * 1e9).round() as i64);
    TickSpan::new(ns(a), ns(b))
}

/// What the sample threads are written with: the store, the clock and an editor per person.
struct Writer<'a> {
    sample: &'a SampleStore,
    clock: ClockKey,
}

impl Writer<'_> {
    /// Posts `text` by `who` on `anchors` (track or time, seconds); a reply to `parent` when given.
    fn post(&self, who: Actor, parent: Option<EntryRef>, text: &str, anchors: &[(Option<TrackId>, f64, f64)]) -> Result<EntryRef, String> {
        let anchors = anchors
            .iter()
            .map(|&(track, a, b)| {
                let span = secs(a, b).ok_or("an empty span")?;
                let on = track.map_or(OnOwned::Time, OnOwned::Track);
                Ok(AnchorOwned { clock: self.clock, place: Place::Span(span), on })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let comment = CommentOwned { text: text.to_owned(), tags: Vec::new(), state: None };
        self.run(who, EditIntent::Post { anchors, parent, comment })
    }

    /// Resolves the thread of `root` as `who`.
    fn resolve(&self, who: Actor, root: EntryRef) -> Result<EntryRef, String> {
        let comment = CommentOwned {
            text: String::new(),
            tags: Vec::new(),
            state: Some(ThreadState::Resolved),
        };
        self.run(who, EditIntent::Post { anchors: Vec::new(), parent: Some(root), comment })
    }

    fn run(&self, who: Actor, intent: EditIntent) -> Result<EntryRef, String> {
        let mut editor = Editor::new(who, self.clock);
        editor.run(&self.sample.store, EditAction::Intent(intent)).map_err(|e| e.to_string())
    }
}

/// Writes the sample threads; the root of the one to focus.
fn threads(sample: &SampleStore, clock: ClockKey) -> Result<EntryRef, String> {
    let w = Writer { sample, clock };
    let [frames, errors, phase] = sample.tracks;
    let (f, e, p) = (Some(frames), Some(errors), Some(phase));
    let spike = w.post(ANA, None, "Bus load spikes here", &[(f, 0.30, 0.45)])?;
    w.post(BEN, Some(spike), "Matches the motor's start", &[])?;
    w.post(ANA, Some(spike), "Then the start-up burst is expected", &[])?;
    w.post(BEN, None, "Phase current overshoots", &[(p, 0.40, 0.55)])?;
    w.post(AGENT, None, "CRC errors in a burst", &[(e, 1.20, 1.30)])?;
    w.post(AGENT, None, "Retransmits follow each error", &[(f, 1.22, 1.35)])?;
    w.post(BEN, None, "Check the bus termination", &[(None, 1.25, 1.32)])?;
    let glitch = w.post(ANA, None, "Glitch at power-on", &[(None, 0.05, 0.10)])?;
    w.post(BEN, Some(glitch), "Gone after the new firmware", &[])?;
    w.resolve(BEN, glitch)?;
    w.post(ANA, None, "Recorded on bench 2 with the old harness", &[])?;
    w.post(
        AGENT,
        None,
        "The same fault twice: an error frame, then the current dips",
        &[(e, 0.95, 1.00), (p, 1.45, 1.50)],
    )
}

impl CommentsPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW_S.0, WINDOW_S.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::new(SEED).map_err(|e| e.to_string());
        let focus = match (&sample, &view) {
            (Ok(s), Some(v)) => threads(s, v.clock().key()),
            _ => Err("no sample store".to_owned()),
        };
        let (focus, error) = match focus {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(e)),
        };
        Self {
            sample,
            timeline: None,
            view,
            layout: LayoutOwned::new("comments"),
            focus,
            global: None,
            error,
        }
    }

    fn controls(&self, ui: &mut Ui, g: &Globals) {
        ui.label(
            RichText::new("click a mark: focus · select and press C: comment · Alt+N: next thread · Alt+A: next anchor")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

impl Page for CommentsPage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, g);
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string())?;
            t.set_editor(Some(Editor::new(YOU, view.clock().key())));
            for (who, name) in [(ANA, "ana"), (BEN, "ben"), (AGENT, "agent"), (YOU, "you")] {
                t.set_actor_name(who.id, name);
            }
            t.set_comments(Some(CommentView::new(view.clock().key())));
            Ok(t)
        });
        let Ok(timeline) = timeline else { return };
        // the timeline reads the threads in its first frame; the focus waits for it
        if let Some(root) = self.focus
            && let Some(c) = timeline.comments_mut()
            && c.focus(root).is_ok()
        {
            self.focus = None;
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "comments",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        let r = timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider);
        self.error = r.err().map(|e| e.to_string());
    }
}
