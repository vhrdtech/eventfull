//! The comments panel (MRK-4): a widget beside the timeline listing comment threads, filtered by state, author, tag,
//! text and scope, with the opened thread below the list.
//!
//! The panel works on the host's [CommentView], so the commentary lane and the panel show the same threads and the
//! same focus. A click on a thread focuses it and brings the timeline to it ([CommentView::open_thread]). The opened
//! thread shows its anchors, posts with state changes inline, edits with their history, and a reply box with resolve
//! or reopen. Ticked threads take a batch resolve, reopen or delete, one entry each, so the actor's undo takes them
//! back one thread at a time. Every change goes through the host's [CommentWriter]: its [Editor](eventfull_view::edit::Editor),
//! or the commands of the process that writes the project.

mod thread;

use std::collections::{BTreeMap, BTreeSet};

use egui::{Button, ComboBox, RichText, Role, ScrollArea, TextEdit, Ui, WidgetInfo};
use eventfull_core::{ActorId, EntryRef, ThreadState, TrackId};
use eventfull_store::{Openness, ReadView, Scope, Store, ThreadFilter, Tracks, ViewClock};
use eventfull_view::ViewState;
use eventfull_view::comments::{
    AnchorEnv, Batch, CommentFilter, CommentView, CommentWriter, ShownThread, author_name, first_line, post_author, thread_time,
};

use crate::theme::Theme;
use ve_theme::segments::{Segment, Segments};

/// The share of the panel's height the thread list takes while a thread is open.
const LIST_SHARE: f32 = 0.45;
/// The width of a filter's control.
const CONTROL_PX: f32 = 200.0;
/// Rows a text box shows before it scrolls.
const TEXT_ROWS: usize = 3;

/// What the panel works on for one frame: the host's store, comment view, comment writer and view.
pub struct PanelContext<'a> {
    pub store: &'a Store,
    /// The threads, their filter, the focus and the draft, shared with the commentary lane.
    pub comments: &'a mut CommentView,
    /// What every change goes to: the host's editor, or its writer over another process's commands.
    pub writer: &'a mut dyn CommentWriter,
    /// The view a thread opened is brought into.
    pub view: &'a mut ViewState,
    /// The host's clock maps, to place anchors on the view's clock.
    pub env: &'a dyn AnchorEnv,
    /// The track catalogue: track names in the scope filter and on anchors, and which clocks reach the view's.
    pub tracks: Option<&'a Tracks>,
}

/// What a frame of the panel did that the host may act on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelResponse {
    /// A thread was opened: focused, the view brought to it.
    pub opened: Option<EntryRef>,
    /// The project or the view changed: the timeline repaints.
    pub changed: bool,
}

/// Which threads the scope filter keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeChoice {
    Everywhere,
    /// Threads anchored to the view's selection.
    Selection,
    Track(TrackId),
}

/// The state filter's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateChoice {
    All,
    Open,
    Resolved,
}

/// A message the panel shows under its controls: what the last action did or why it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Status {
    text: String,
    error: bool,
}

/// The comments panel's own state between frames: filters as chosen, ticked threads, reply texts.
#[derive(Debug)]
pub struct CommentPanel {
    state: StateChoice,
    author: Option<ActorId>,
    tag: Option<String>,
    search: String,
    scope: ScopeChoice,
    /// Threads ticked for a batch action.
    ticked: BTreeSet<EntryRef>,
    /// Reply texts being written, per thread.
    replies: BTreeMap<EntryRef, String>,
    /// Authors, tags and tracks of every thread read so far: a filter's choices stay while it hides them.
    authors: BTreeMap<ActorId, String>,
    tags: BTreeSet<String>,
    scopes: BTreeSet<TrackId>,
    status: Option<Status>,
    /// What the panel reads for.
    reads: ReadView,
}

impl Default for CommentPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl CommentPanel {
    /// A panel listing every thread.
    pub fn new() -> Self {
        Self {
            state: StateChoice::All,
            author: None,
            tag: None,
            search: String::new(),
            scope: ScopeChoice::Everywhere,
            ticked: BTreeSet::new(),
            replies: BTreeMap::new(),
            authors: BTreeMap::new(),
            tags: BTreeSet::new(),
            scopes: BTreeSet::new(),
            status: None,
            reads: ReadView::new(),
        }
    }

    /// The threads ticked for a batch action, in root order.
    pub fn ticked(&self) -> impl Iterator<Item = EntryRef> + '_ {
        self.ticked.iter().copied()
    }

    /// The panel's filter as the comment view takes it.
    fn filter(&self, view: &ViewState) -> CommentFilter {
        let threads = ThreadFilter {
            state: match self.state {
                StateChoice::All => None,
                StateChoice::Open => Some(Openness::Open),
                StateChoice::Resolved => Some(Openness::Resolved),
            },
            author: self.author,
            tag: self.tag.clone(),
            text: (!self.search.trim().is_empty()).then(|| self.search.trim().to_owned()),
            on: match self.scope {
                ScopeChoice::Track(t) => Some(Scope::Track(t)),
                ScopeChoice::Everywhere | ScopeChoice::Selection => None,
            },
        };
        let selection = (self.scope == ScopeChoice::Selection).then(|| view.selection().clone());
        CommentFilter { threads, selection }
    }

    /// Draws the panel into `ui`, filling it: filters, batch actions, the thread list, and the focused thread below.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, cx: PanelContext<'_>) -> PanelResponse {
        // the panel waits for no other PC (TL-378)
        let reads = self.reads.clone();
        reads.read(|| crate::theme::within(ui, |ui| self.show_in(ui, theme, cx)))
    }

    /// [Self::show] with every read on this thread made for the panel.
    fn show_in(&mut self, ui: &mut Ui, theme: &Theme, cx: PanelContext<'_>) -> PanelResponse {
        let PanelContext { store, comments, writer, view, env, tracks } = cx;
        let mut out = PanelResponse::default();
        comments.set_filter(self.filter(view));
        let view_clock = tracks.map(|tracks| ViewClock { clock: view.clock().key(), tracks });
        // threads on another PC are read again at the next frame: those shown stay
        if let Err(e) = comments.refresh(store, view_clock, env)
            && !e.is_away()
        {
            self.status = Some(Status { text: e.to_string(), error: true });
        }
        self.learn(comments.threads());
        let shown: BTreeSet<EntryRef> = comments.threads().iter().map(ShownThread::root).collect();
        self.ticked.retain(|r| shown.contains(r));

        let mut status = self.status.take();
        let mut act = Act {
            store,
            comments,
            writer,
            view,
            out: &mut out,
            status: &mut status,
        };
        Self::heading(ui, theme, &mut act);
        self.filters(ui, theme, tracks);
        self.batch(ui, theme, &mut act);
        if let Some(s) = act.status.as_ref() {
            let color = if s.error { theme.colors.error } else { theme.colors.ink2 };
            ui.label(RichText::new(&s.text).font(theme.ui_font()).color(color));
        }
        ui.separator();
        let focused = act.comments.focused();
        let list_px = if focused.is_some() {
            ui.available_height() * LIST_SHARE
        } else {
            ui.available_height()
        };
        ScrollArea::vertical()
            .id_salt("comment-panel-list")
            .max_height(list_px)
            .auto_shrink([false, true])
            .show(ui, |ui| self.list(ui, theme, &mut act));
        if let Some(root) = act.comments.focused() {
            ui.separator();
            ScrollArea::vertical()
                .id_salt("comment-panel-thread")
                .auto_shrink([false, false])
                .show(ui, |ui| thread::show(self, ui, theme, root, tracks, &mut act));
        }
        self.status = status;
        out
    }

    /// Keeps the authors, tags and tracks of `threads` as filter choices.
    fn learn(&mut self, threads: &[ShownThread]) {
        for t in threads {
            let root = &t.thread().root;
            self.authors.insert(root.author.id, author_name(&root.author));
            self.tags.extend(root.comment.tags.iter().cloned());
            self.scopes.extend(t.thread().anchors.iter().filter_map(|a| a.on.track()));
        }
    }

    fn heading(ui: &mut Ui, theme: &Theme, act: &mut Act<'_>) {
        ui.horizontal(|ui| {
            let threads = act.comments.threads();
            let open = threads.iter().filter(|t| !t.thread().is_resolved()).count();
            ui.label(RichText::new("Comments").font(theme.heading_font()).color(theme.colors.ink));
            ui.label(
                RichText::new(format!("{} shown · {open} open", threads.len()))
                    .font(theme.ui_font())
                    .color(theme.colors.ink2),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let undo = ui
                    .button("Undo")
                    .on_hover_text("Takes back your newest edit: a post, a resolve, a delete or a batch's last thread");
                if undo.clicked() {
                    match act.comments.undo(act.writer, act.store) {
                        Ok(_) => act.done("undone".to_owned()),
                        Err(e) => act.failed(&e),
                    }
                }
            });
        });
    }

    /// The filters as a grid: a label and its control a row each, so a narrow panel stays as wide as its room.
    fn filters(&mut self, ui: &mut Ui, theme: &Theme, tracks: Option<&Tracks>) {
        let label = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).font(theme.ui_font()).color(theme.colors.ink2));
        egui::Grid::new("comment-panel-filters").num_columns(2).show(ui, |ui| {
            label(ui, "State");
            let states = [
                (StateChoice::All, Segment::text("All", "Every thread")),
                (StateChoice::Open, Segment::text("Open", "Threads no one resolved yet")),
                (StateChoice::Resolved, Segment::text("Resolved", "Threads marked as resolved")),
            ];
            let picked = Segments::new("comment-panel-state")
                .choice(&self.state, states)
                .look(theme.segment_look())
                .show(ui)
                .picked;
            self.state = picked.unwrap_or(self.state);
            ui.end_row();

            let l = label(ui, "Author");
            let name = |a: Option<ActorId>| a.and_then(|a| self.authors.get(&a).cloned()).unwrap_or_else(|| "anyone".to_owned());
            let combo = ComboBox::from_id_salt("comment-panel-author").width(CONTROL_PX).selected_text(name(self.author));
            let r = combo.show_ui(ui, |ui| {
                crate::theme::compact(ui);
                ui.selectable_value(&mut self.author, None, "anyone");
                for (id, n) in &self.authors {
                    ui.selectable_value(&mut self.author, Some(*id), n);
                }
            });
            r.response.labelled_by(l.id);
            ui.end_row();

            let l = label(ui, "Tag");
            let tag = self.tag.as_ref().map_or_else(|| "any".to_owned(), |t| format!("#{t}"));
            let r = ComboBox::from_id_salt("comment-panel-tag").width(CONTROL_PX).selected_text(tag).show_ui(ui, |ui| {
                crate::theme::compact(ui);
                ui.selectable_value(&mut self.tag, None, "any");
                for t in &self.tags {
                    ui.selectable_value(&mut self.tag, Some(t.clone()), format!("#{t}"));
                }
            });
            r.response.labelled_by(l.id);
            ui.end_row();

            let l = label(ui, "Scope");
            let combo = ComboBox::from_id_salt("comment-panel-scope")
                .width(CONTROL_PX)
                .selected_text(scope_text(self.scope, tracks));
            let r = combo.show_ui(ui, |ui| {
                crate::theme::compact(ui);
                let tracks_seen = self.scopes.iter().map(|t| ScopeChoice::Track(*t));
                for s in [ScopeChoice::Everywhere, ScopeChoice::Selection].into_iter().chain(tracks_seen) {
                    ui.selectable_value(&mut self.scope, s, scope_text(s, tracks));
                }
            });
            r.response.labelled_by(l.id);
            ui.end_row();

            let l = label(ui, "Search");
            let search = TextEdit::singleline(&mut self.search).hint_text("text of any post").desired_width(CONTROL_PX);
            crate::theme::field(ui, |ui| ui.add(search)).labelled_by(l.id);
            ui.end_row();
        });
    }

    fn batch(&mut self, ui: &mut Ui, theme: &Theme, act: &mut Act<'_>) {
        ui.horizontal_wrapped(|ui| {
            let shown: Vec<EntryRef> = act.comments.threads().iter().map(ShownThread::root).collect();
            let mut all = !shown.is_empty() && shown.iter().all(|r| self.ticked.contains(r));
            let tick_all = ui.add_enabled(!shown.is_empty(), egui::Checkbox::new(&mut all, "all shown"));
            if tick_all.changed() {
                if all {
                    self.ticked.extend(shown.iter().copied());
                } else {
                    self.ticked.clear();
                }
            }
            let roots: Vec<EntryRef> = self.ticked.iter().copied().collect();
            let n = roots.len();
            let why = "Tick threads in the list first";
            let button = |ui: &mut Ui, text: &str| {
                ui.add_enabled(n > 0, Button::new(RichText::new(format!("{text} ({n})")).font(theme.ui_font())))
                    .on_disabled_hover_text(why)
                    .clicked()
            };
            if button(ui, "Resolve selected") {
                let b = act.comments.set_state_all(&roots, ThreadState::Resolved, act.writer, act.store);
                act.batch(&b, "resolved");
            }
            if button(ui, "Reopen selected") {
                let b = act.comments.set_state_all(&roots, ThreadState::Reopened, act.writer, act.store);
                act.batch(&b, "reopened");
            }
            if button(ui, "Delete selected") {
                let b = act.comments.delete_all(&roots, act.writer, act.store);
                act.batch(&b, "deleted");
                for (root, _) in &b.done {
                    self.ticked.remove(root);
                }
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, theme: &Theme, act: &mut Act<'_>) {
        let focused = act.comments.focused();
        let mut open = None;
        if act.comments.threads().is_empty() {
            ui.label(RichText::new("No thread passes the filters").font(theme.ui_font()).color(theme.colors.ink3));
        }
        for t in act.comments.threads() {
            let root = t.root();
            let title = first_line(&t.thread().root).to_owned();
            ui.horizontal(|ui| {
                let mut ticked = self.ticked.contains(&root);
                let tick = ui.checkbox(&mut ticked, "");
                tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, ticked, format!("tick {title}")));
                if tick.changed() {
                    if ticked {
                        self.ticked.insert(root);
                    } else {
                        self.ticked.remove(&root);
                    }
                }
                let job = row_text(t, &title, act.view, theme);
                // one line cut at the panel's edge: a row as wide as its text would widen the panel past its room
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                let row = ui.selectable_label(focused == Some(root), job);
                if row.clicked() {
                    open = Some(root);
                }
            });
        }
        if let Some(root) = open {
            match act.comments.open_thread(root, act.view) {
                Ok(()) => act.out.opened = Some(root),
                Err(e) => act.failed(&e),
            }
            act.out.changed = true;
        }
    }
}

/// The scope filter's text for `s`: a track by its name in the catalogue, else its id.
fn scope_text(s: ScopeChoice, tracks: Option<&Tracks>) -> String {
    match s {
        ScopeChoice::Everywhere => "everywhere".to_owned(),
        ScopeChoice::Selection => "on the selection".to_owned(),
        ScopeChoice::Track(t) => track_name(t, tracks),
    }
}

/// A track's name in the catalogue, else "track 3".
fn track_name(t: TrackId, tracks: Option<&Tracks>) -> String {
    tracks.and_then(|ts| ts.get(t)).map_or_else(|| format!("track {}", t.0), |f| f.display.clone())
}

/// A thread's row: its state, where it starts, who started it, its first line, tags and replies.
fn row_text(t: &ShownThread, title: &str, view: &ViewState, theme: &Theme) -> egui::text::LayoutJob {
    let thread = t.thread();
    let resolved = thread.is_resolved();
    let mut job = egui::text::LayoutJob::default();
    let format = |color| egui::TextFormat::simple(theme.ui_font(), color);
    let (mark, mark_color) = if resolved {
        ("○ ", theme.colors.ink3)
    } else {
        ("● ", theme.colors.ink)
    };
    job.append(mark, 0.0, format(mark_color));
    let when = thread_time(t, view).unwrap_or_else(|| "not placed".to_owned());
    job.append(&format!("{when} · {} · ", post_author(&thread.root)), 0.0, format(theme.colors.ink2));
    let title_color = if resolved { theme.colors.ink3 } else { theme.colors.ink };
    job.append(title, 0.0, format(title_color));
    let tags: Vec<String> = thread
        .root
        .comment
        .tags
        .iter()
        .map(|t| format!("#{t}"))
        .filter(|t| !title.contains(t.as_str()))
        .collect();
    if !tags.is_empty() {
        job.append(&format!("  {}", tags.join(" ")), 0.0, format(theme.colors.ink2));
    }
    let replies = thread.replies.iter().filter(|p| !p.comment.text.trim().is_empty()).count();
    if replies > 0 {
        let s = if replies == 1 { "reply" } else { "replies" };
        job.append(&format!("  · {replies} {s}"), 0.0, format(theme.colors.ink3));
    }
    job
}

/// What an action needs: the host's store, view and writer, and where it reports.
struct Act<'a> {
    store: &'a Store,
    comments: &'a mut CommentView,
    writer: &'a mut dyn CommentWriter,
    view: &'a mut ViewState,
    out: &'a mut PanelResponse,
    status: &'a mut Option<Status>,
}

impl Act<'_> {
    fn done(&mut self, text: String) {
        *self.status = Some(Status { text, error: false });
        self.out.changed = true;
    }

    fn failed(&mut self, e: &dyn std::error::Error) {
        *self.status = Some(Status { text: e.to_string(), error: true });
    }

    fn batch(&mut self, b: &Batch, verb: &str) {
        let first = b.failed.first().map(|(_, e)| format!(": {e}")).unwrap_or_default();
        *self.status = Some(Status {
            text: format!("{}{first}", b.summary(verb)),
            error: !b.failed.is_empty(),
        });
        self.out.changed = true;
    }
}
