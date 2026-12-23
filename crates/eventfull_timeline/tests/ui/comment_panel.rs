//! The comments panel (MRK-4) driven as a person would: filters by state, author, tag, text and scope; a thread opened
//! from the list, which focuses it and brings the view to it; a reply, a resolve and a reopen; an edit and its history;
//! a batch resolve of three threads with one undone; a batch delete; the focus shared with the comment view.

use std::sync::Arc;

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::{Actor, ActorDefOwned, ActorId, ActorKind, CallOwned, ClockKey, EntryRef, ItemRef, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_store::{Catalogue, Store, Tracks};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::comment_panel::{CommentPanel, PanelContext};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::comments::{AnchorEnv, CommentCommand, CommentView};
use eventfull_view::edit::Editor;
use eventfull_view::{Selection, ViewState, Window};

use crate::cpu_harness;

const SIZE: [f32; 2] = [520.0, 900.0];
const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BO: Actor = Actor { id: ActorId(2), session: 2 };
const MS: i64 = 1_000_000;

/// Every sample track counts the view's one clock.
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

/// Ana's panel over the sample store: her comment view, editor and view, the catalogue's track names.
struct State {
    sample: SampleStore,
    tracks: Arc<Tracks>,
    comments: CommentView,
    editor: Editor,
    view: ViewState,
    env: OneClock,
    panel: CommentPanel,
}

/// The sample store, Ana and Bo named, and a view of its first second.
fn state() -> State {
    let sample = SampleStore::new(11).expect("sample store");
    for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
        let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
        sample.store.call_as(actor, CallOwned::DefineActor(def)).expect("defined");
    }
    let mut catalogue = Catalogue::new();
    catalogue.refresh(&sample.store, &[]).expect("the catalogue reads");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let key = clock.key();
    let window = Window::new(AxisAnchor::new(key, Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("window");
    State {
        tracks: Arc::clone(catalogue.tracks()),
        sample,
        comments: CommentView::new(key),
        editor: Editor::new(ANA, key),
        view: ViewState::new(clock, window).expect("view"),
        env: OneClock(key),
        panel: CommentPanel::new(),
    }
}

impl State {
    fn store(&self) -> &Store {
        &self.sample.store
    }

    /// `actor` posts a thread with `text` at `ms`, on the first track when `on_track`, else on the time alone.
    fn thread(&mut self, actor: Actor, ms: i64, text: &str, on_track: bool) -> EntryRef {
        let mut v = self.view.clone();
        let at = TickSpan::new(Tick(ms * MS), Tick(ms * MS + MS)).expect("ordered");
        if on_track {
            v.select(Selection::range_on(at, [self.sample.tracks[0]]));
        } else {
            v.select(Selection::default());
            v.set_cursor(Some(Tick(ms * MS)));
        }
        let mut comments = CommentView::new(self.view.clock().key());
        let mut editor = Editor::new(actor, self.view.clock().key());
        comments.compose(&v, &self.env).expect("a draft").text = text.to_owned();
        comments.post(&mut editor, &self.sample.store).expect("posted").made().expect("made")
    }
}

fn harness(state: State) -> Harness<'static, State> {
    let theme = Theme::of(Mode::Light);
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let cx = PanelContext {
                store: &s.sample.store,
                comments: &mut s.comments,
                writer: &mut s.editor,
                view: &mut s.view,
                env: &s.env,
                tracks: Some(&s.tracks),
            };
            s.panel.show(ui, &theme, cx);
        },
        state,
    );
    h.run();
    h
}

/// The roots of the threads the panel shows, in list order.
fn shown(h: &Harness<'_, State>) -> Vec<EntryRef> {
    h.state().comments.threads().iter().map(|t| t.root()).collect()
}

/// Opens the thread whose row reads `text`, by a click on the row.
fn open(h: &mut Harness<'_, State>, text: &str) {
    let row = h
        .query_all_by_label_contains(text)
        .find(|n| n.accesskit_node().role() == egui::accesskit::Role::Button);
    row.expect("a row").click();
    h.run();
}

/// Picks `option` from the combo box labelled `combo`.
fn pick(h: &mut Harness<'_, State>, combo: &str, option: &str) {
    h.get_by_label(combo).click();
    h.run();
    h.get_by_label(option).click();
    h.run();
}

/// Ana's thread `spike` on the CAN track, Bo's `late frame #can` and `clipped #rf` on the time alone.
fn three_threads() -> (Harness<'static, State>, [EntryRef; 3]) {
    let mut s = state();
    let spike = s.thread(ANA, 200, "spike on the bus", true);
    let late = s.thread(BO, 400, "late frame #can", false);
    let clipped = s.thread(BO, 3_000, "clipped #rf", false);
    (harness(s), [spike, late, clipped])
}

/// An open thread is no trouble: its mark, state and tags are neutral, in the list and opened (TL-321).
#[test]
fn an_open_thread_and_its_tags_are_not_red() {
    let (mut h, _) = three_threads();
    open(&mut h, "late frame");
    let c = Theme::of(Mode::Light).colors;
    let neutral = crate::texts_in(&h, c.ink);
    assert!(neutral.iter().any(|t| t == "Open"), "the opened thread says its state: {neutral:?}");
    assert!(crate::texts_in(&h, c.ink2).iter().any(|t| t == "#can"), "and its tag");
    assert_eq!(crate::texts_in(&h, c.accent), Vec::<String>::new(), "no text in the accent");
}

/// The author, tag, scope and search filters each narrow the list; clearing them brings every thread back.
#[test]
fn filters_narrow_the_list() {
    let (mut h, [spike, late, clipped]) = three_threads();
    assert_eq!(shown(&h), [spike, late, clipped], "in time order");
    h.get_by_label_contains("3 shown · 3 open");

    pick(&mut h, "Author", "Bo");
    assert_eq!(shown(&h), [late, clipped]);
    pick(&mut h, "Tag", "#rf");
    assert_eq!(shown(&h), [clipped]);
    pick(&mut h, "Tag", "any");
    pick(&mut h, "Author", "anyone");
    let can = h.state().tracks.get(h.state().sample.tracks[0]).expect("named").display.clone();
    pick(&mut h, "Scope", &can);
    assert_eq!(shown(&h), [spike], "on the CAN track");
    pick(&mut h, "Scope", "everywhere");
    h.get_by_label("Search").click();
    h.get_by_label("Search").type_text("FRAME");
    h.run();
    assert_eq!(shown(&h), [late], "letter case ignored");
    h.get_by_label("Search").click();
    h.event(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    h.event(egui::Event::Key {
        key: egui::Key::Backspace,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run();
    assert_eq!(shown(&h).len(), 3, "search cleared");
}

/// A click opens a thread and moves the view to it; a reply, a resolve and a reopen go in from the thread view; the
/// state filter hides a resolved thread; an edit leaves a history.
#[test]
fn open_reply_resolve_reopen_and_edit() {
    let (mut h, [_, _, clipped]) = three_threads();

    // open the far thread: focused, the cursor at its start, the window moved there
    open(&mut h, "clipped");
    assert_eq!(h.state().comments.focused(), Some(clipped));
    assert_eq!(h.state().view.cursor(), Some(Tick(3_000 * MS)));
    assert!(h.state().view.visible().expect("visible").contains(Tick(3_000 * MS)), "brought into view");

    h.get_by_label("Reply").click();
    h.get_by_label("Reply").type_text("fixed in the gain stage");
    h.run();
    h.get_by_label("Send reply").click();
    h.run();
    let t = h.state().store().project().thread(clipped).expect("a thread");
    assert_eq!(
        t.replies.iter().map(|p| (p.comment.text.as_str(), p.author.id)).collect::<Vec<_>>(),
        [("fixed in the gain stage", ANA.id)]
    );

    h.get_by_label("Resolve").click();
    h.run();
    assert!(h.state().store().project().thread(clipped).expect("a thread").is_resolved());
    h.get_by_label_contains("Ana resolved this");
    h.get_by_label("Open").click();
    h.run();
    assert!(!shown(&h).contains(&clipped), "the open filter hides it; the focus goes with it");
    h.get_by_label("All").click();
    h.run();
    open(&mut h, "clipped");
    h.get_by_label("Reopen").click();
    h.run();
    assert!(!h.state().store().project().thread(clipped).expect("a thread").is_resolved());

    h.query_all_by_label("Edit").next().expect("the root's edit").click();
    h.run();
    h.get_by_label("New text").click();
    h.get_by_label("New text").type_text(" hard");
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let root = h.state().store().project().thread(clipped).expect("a thread").root;
    assert_eq!(root.comment.text, "clipped #rf hard");
    assert_eq!(root.edited.map(|e| e.by.id), Some(ANA.id));
    h.get_by_label_contains("edited by Ana").click();
    h.run();
    h.get_by_label("version 1 · Bo");
    h.get_by_label("clipped #rf");
}

/// Ticked threads take a batch: a resolve of three is three entries, one undo reopens the newest alone; a delete of
/// every thread shown empties the list.
#[test]
fn batch_resolve_three_undo_one_then_delete_all() {
    let mut s = state();
    let roots = [(1, "one"), (2, "two"), (3, "three"), (4, "four")].map(|(k, text)| s.thread(BO, 100 * k, text, false));
    let [one, two, _, four] = roots;
    let mut h = harness(s);
    let disabled = h.get_by_label("Resolve selected (0)");
    assert!(disabled.accesskit_node().is_disabled(), "nothing ticked");
    for title in ["tick one", "tick two", "tick four"] {
        h.get_by_label(title).click();
        h.run();
    }
    assert_eq!(h.state().panel.ticked().collect::<Vec<_>>(), [one, two, four]);
    let before = h.state().store().project().version();
    h.get_by_label("Resolve selected (3)").click();
    h.run();
    assert_eq!(h.state().store().project().version(), before + 3, "one entry per thread");
    h.get_by_label_contains("3 resolved");
    let resolved = |h: &Harness<'_, State>| -> Vec<EntryRef> {
        h.state().comments.threads().iter().filter(|t| t.thread().is_resolved()).map(|t| t.root()).collect()
    };
    assert_eq!(resolved(&h), [one, two, four]);

    h.get_by_label("Undo").click();
    h.run();
    assert_eq!(resolved(&h), [one, two], "one undo takes back one thread");

    h.get_by_label("all shown").click();
    h.run();
    h.get_by_label("Delete selected (4)").click();
    h.run();
    assert_eq!(shown(&h), [] as [EntryRef; 0]);
    h.get_by_label("No thread passes the filters");
    assert!(roots.iter().all(|r| h.state().store().project().thread(*r).is_none()));
}

/// A focus set through the comment view, as the commentary lane's jump does, opens that thread in the panel; Close
/// drops it for both.
#[test]
fn the_panel_shows_the_comment_views_focus() {
    let mut s = state();
    let first = s.thread(ANA, 100, "first", false);
    s.thread(ANA, 500, "second", false);
    let mut h = harness(s);
    assert!(h.query_by_label("Close").is_none(), "nothing open");
    {
        let st = h.state_mut();
        st.view.set_cursor(Some(Tick(0)));
        st.comments.command(CommentCommand::NextThread, &mut st.view).expect("a thread that way");
    }
    h.run();
    assert_eq!(h.state().comments.focused(), Some(first));
    h.get_by_label("Close").click();
    h.run();
    assert_eq!(h.state().comments.focused(), None);
    assert!(h.query_by_label("Close").is_none());
}
