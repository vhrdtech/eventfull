//! The commentary lane (MRK-5): threads drawn from a [CommentView] under the ruler, a focused thread's anchors lit on
//! their lanes, its card with the posts and anchors, and the composer that posts a new thread, a reply or an edit.
//!
//! C (the editor's [EditCommand::Comment](eventfull_view::edit::EditCommand::Comment), else the input map's
//! `comments.compose`) opens the composer on the view's selection, else the hovered item, else the cursor. The keys of
//! [COMMENT_COMMANDS], as the host's input map binds them (IX-11), step between threads and between the focused
//! thread's anchors; Escape drops the focus. Every post goes to the host's comment writer, else to
//! the timeline's editor as one edit, which its undo takes back.
//!
//! The widget reads no clock maps: an anchor on a clock other than the view's is listed in the card, not placed.

mod card;
mod lane;

pub(super) use card::CardScene;
pub(super) use lane::{COMMENTS_NAME, CommentLane};

use core::num::NonZeroUsize;
use std::collections::BTreeMap;

use egui::{Key, Modifiers, Rect, Ui};
use eventfull_core::{ActorId, ClockKey, EntryRef, ItemRef, OnOwned, TrackId};
use eventfull_store::{AnchorState, GoneWhy, Post, Store, Tracks, ViewClock};
use eventfull_time::TickSpan;
use eventfull_view::comments::{
    AnchorEnv, COMMENT_COMMANDS, CommentCommand, CommentError, CommentView, CommentWriter, LaneLayout, Written,
};
use eventfull_view::edit::EditError;
use eventfull_view::{TimeAxis, ViewState};

use super::EditEvent;
use super::edit::Editing;
use crate::theme::Theme;

/// The most rows the commentary lane stacks overlapping threads in, however large a person sizes it.
const LANE_ROWS_MAX: u8 = 16;

/// Points between the commentary lane's edges and its rows.
const LANE_PAD_PX: f32 = 1.0;

/// The commentary lane's thickness across time in `theme` by default: one row.
pub(super) fn lane_px(theme: &Theme) -> f32 {
    theme.sizes.comment_row_px + 2.0 * LANE_PAD_PX
}

/// The rows a commentary lane `across` points thick holds in `theme`: overlapping threads stack in them, and the last
/// row groups what the others cannot hold. One at least, [LANE_ROWS_MAX] at most.
fn rows_fit(theme: &Theme, across: f32) -> NonZeroUsize {
    let fits = |n: u8| f32::from(n) * theme.sizes.comment_row_px + 2.0 * LANE_PAD_PX <= across;
    let n = (2..=LANE_ROWS_MAX).rev().find(|&n| fits(n)).unwrap_or(1);
    NonZeroUsize::new(usize::from(n)).unwrap_or(NonZeroUsize::MIN)
}

/// The widget's comments between frames: the view model, the lane as laid out and drawn, and the composer's state.
pub(super) struct Commenting {
    pub(super) view: CommentView,
    /// The lane as last laid out.
    lane: LaneLayout,
    /// Each mark of `lane` where it was drawn last frame, in its order.
    rects: Vec<Rect>,
    /// The lane on screen last frame.
    area: Option<Rect>,
    /// What the last comment action refused, shown in the open card or composer until the next action.
    error: Option<String>,
    /// A new thread waits for the layout to read the spans of these items, sorted.
    waiting: Option<Vec<ItemRef>>,
    /// The composer's text takes the keyboard focus on its next frame.
    focus_text: bool,
    /// Discard was clicked once: the composer asks to confirm before the draft is dropped.
    confirm_discard: bool,
    /// The anchor chip of the focused thread's card under the pointer.
    chip_hover: Option<usize>,
    /// The comment key was pressed this frame while editing is off.
    compose_asked: bool,
}

/// Draws what a host knows of a thread in its card, under the posts: called each frame the card shows, with the
/// thread's root.
pub type ThreadPart = Box<dyn FnMut(&mut Ui, EntryRef) + Send>;

/// Who posts the cards' changes, and the names the host gave actors.
pub(in super::super) struct Hand<'a> {
    pub(in super::super) names: Option<&'a BTreeMap<ActorId, String>>,
    /// The host's comment writer, else the editor; none while neither is on.
    pub(in super::super) writer: Option<&'a mut dyn CommentWriter>,
    /// What the host adds to a thread's card.
    pub(in super::super) part: Option<&'a mut ThreadPart>,
}

impl Commenting {
    pub(super) fn new(view: CommentView) -> Self {
        Self {
            view,
            lane: LaneLayout::default(),
            rects: Vec::new(),
            area: None,
            error: None,
            waiting: None,
            focus_text: false,
            confirm_discard: false,
            chip_hover: None,
            compose_asked: false,
        }
    }

    /// The commentary lane's rect on screen last frame.
    pub(super) fn lane_rect(&self) -> Option<Rect> {
        self.area
    }

    /// Where the mark holding the thread of `root` was drawn last frame.
    pub(super) fn mark_rect(&self, root: EntryRef) -> Option<Rect> {
        let index = self.view.threads().iter().position(|t| t.root() == root)?;
        let at = self.lane.marks.iter().position(|m| m.threads.contains(&index))?;
        self.rects.get(at).copied()
    }

    /// The items whose spans the layout is asked to read: a new thread's, while it waits for them.
    pub(super) fn spans_asked(&self) -> &[ItemRef] {
        self.waiting.as_deref().unwrap_or_default()
    }

    /// Reads the threads again when the project changed, placed on `view`'s clock.
    pub(super) fn refresh(&mut self, store: &Store, view: &ViewState, tracks: &Tracks) {
        self.view.set_clock(view.clock().key());
        let env = Env { tracks, spans: &[] };
        let clock = ViewClock { clock: view.clock().key(), tracks };
        if let Err(e) = self.view.refresh(store, Some(clock), &env) {
            self.error = Some(format!("comments did not read: {e}"));
        }
    }

    /// Lays the lane out over `axis` in as many rows as `across` points hold in `theme`: the lane's size across time
    /// as arranged, none while it is not placed.
    pub(super) fn lay_out(&mut self, axis: &TimeAxis, view: &ViewState, (theme, across): (&Theme, Option<f32>)) {
        let rows = rows_fit(theme, across.unwrap_or_else(|| lane_px(theme)));
        self.lane = self.view.lane(axis, view.clock(), rows);
    }

    /// Runs the comment command of a key pressed this frame, and Escape drops the focus; none while a text edit has the
    /// keys. `editing` is the timeline's, whose gesture or tool Escape leaves to the editor; without it, the editor's
    /// comment key opens the composer when `writer` says a comment writer takes the posts.
    pub(super) fn keys(&mut self, ui: &Ui, view: &mut ViewState, editing: Option<&Editing>, writer: bool) {
        if ui.ctx().memory(|m| m.focused().is_some()) {
            return;
        }
        if editing.is_none() && writer && crate::input::pressed(ui, "comments.compose") {
            self.compose_asked = true;
            return;
        }
        let busy = editing.is_some_and(|e| e.editor.gesture().is_some() || e.editor.tool().is_some());
        if self.view.focused().is_some() && !busy && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.view.unfocus();
            return;
        }
        let pressed = command_keys(ui.ctx())
            .into_iter()
            .find(|(m, k, _)| ui.input_mut(|i| i.consume_key(*m, *k)))
            .map(|(.., c)| c);
        if let Some(c) = pressed {
            self.command(c, view);
        }
    }

    /// Runs `command` on `view`; a refusal is shown.
    fn command(&mut self, command: CommentCommand, view: &mut ViewState) {
        self.error = self.view.command(command, view).err().map(|e| refusal(&e));
    }

    /// Opens the composer on a new thread on `view`'s selection, else `hovered`, else its cursor: at once when the
    /// layout read the spans of the items it names, else once it has.
    pub(super) fn compose(&mut self, view: &mut ViewState, hovered: Option<ItemRef>) {
        view.set_hover(hovered);
        let mut items: Vec<ItemRef> = view.selection().items().to_vec();
        if view.selection().is_empty() {
            items.extend(hovered);
        }
        items.sort_unstable();
        items.dedup();
        self.waiting = Some(items);
    }

    /// Opens a waiting composer once `spans` answers its items.
    pub(super) fn take_spans(&mut self, view: &ViewState, tracks: &Tracks, spans: &[(ItemRef, Option<TickSpan>)]) {
        let Some(items) = &self.waiting else { return };
        if spans.len() != items.len() || spans.iter().zip(items).any(|((s, _), i)| s != i) {
            return;
        }
        self.waiting = None;
        let env = Env { tracks, spans };
        match self.view.compose(view, &env) {
            Ok(_) => {
                self.error = None;
                self.focus_text = true;
            }
            Err(e) => self.error = Some(refusal(&e)),
        }
    }

    /// Asks for the composer on the view's selection, as the comment key does: the selection's menu (TL-207).
    pub(super) fn ask_compose(&mut self) {
        self.compose_asked = true;
    }

    /// Whether the comment key asked for the composer since the last call, while editing is off.
    pub(super) fn take_compose_asked(&mut self) -> bool {
        core::mem::take(&mut self.compose_asked)
    }

    /// Whether a new thread waits for the layout.
    pub(super) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Opens the composer on a reply to the thread of `root`.
    fn compose_reply(&mut self, root: EntryRef) {
        match self.view.compose_reply(root) {
            Ok(_) => {
                self.error = None;
                self.focus_text = true;
            }
            Err(e) => self.error = Some(refusal(&e)),
        }
    }

    /// The outcome of a comment action as the timeline reports it; a refusal is shown too.
    fn outcome(&mut self, r: Result<Written, CommentError>) -> EditEvent {
        match r {
            Ok(Written::Made(at)) => {
                self.error = None;
                EditEvent::Made(at)
            }
            Ok(Written::Sent) => {
                self.error = None;
                EditEvent::Sent
            }
            Err(e) => {
                let text = refusal(&e);
                self.error = Some(text.clone());
                match e {
                    CommentError::Edit(EditError::Conflict) => EditEvent::Conflict,
                    _ => EditEvent::Refused(text),
                }
            }
        }
    }
}

/// What a person reads for a refused comment action.
fn refusal(e: &CommentError) -> String {
    match e {
        CommentError::NoMark => "no comment that way".to_owned(),
        CommentError::NothingToAnchor => "nothing to comment on: select a range or items, or put the cursor".to_owned(),
        e => e.to_string(),
    }
}

/// The chords of the comment commands in `ctx`'s input map, the chords with more modifiers first.
fn command_keys(ctx: &egui::Context) -> Vec<(Modifiers, Key, CommentCommand)> {
    let mut keys: Vec<(Modifiers, Key, CommentCommand)> = COMMENT_COMMANDS
        .iter()
        .flat_map(|(c, spec)| crate::input::key_chords(ctx, spec.id).into_iter().map(|(m, k)| (m, k, *c)))
        .collect();
    keys.sort_by_key(|(m, ..)| core::cmp::Reverse(u8::from(m.command) + u8::from(m.shift) + u8::from(m.alt)));
    keys
}

/// What the comment view needs of the timeline's data: track clocks from the catalogue, item spans the layout read.
struct Env<'a> {
    tracks: &'a Tracks,
    /// Sorted by item.
    spans: &'a [(ItemRef, Option<TickSpan>)],
}

impl AnchorEnv for Env<'_> {
    fn track_clock(&self, track: TrackId) -> Option<ClockKey> {
        self.tracks.parts(track).next().map(|f| f.clock)
    }

    fn map(&self, _span: TickSpan, _from: ClockKey, _to: ClockKey) -> Option<TickSpan> {
        None
    }

    fn item_span(&self, item: &ItemRef) -> Option<TickSpan> {
        let at = self.spans.binary_search_by(|(i, _)| i.cmp(item)).ok()?;
        self.spans.get(at).and_then(|(_, s)| *s)
    }
}

/// The name shown for a post's author: its definition's, else the one the host gave, else its id.
fn author(post: &Post, names: Option<&BTreeMap<ActorId, String>>) -> String {
    let id = post.author.id;
    post.author
        .name
        .clone()
        .or_else(|| names.and_then(|n| n.get(&id).cloned()))
        .unwrap_or_else(|| format!("actor {:x}", id.0))
}

/// The category colour of an author.
fn author_category(post: &Post) -> u8 {
    let n = post.author.id.0 % crate::theme::CATEGORIES as u64;
    u8::try_from(n).expect("a remainder of CATEGORIES fits a byte")
}

/// What an anchor points at, for its chip.
fn anchor_text(index: usize, on: &OnOwned, tracks: &Tracks) -> String {
    let name = |t: TrackId| tracks.parts(t).next().map_or_else(|| format!("track {:x}", t.0), |f| f.display.clone());
    let what = match on {
        OnOwned::Time => "time".to_owned(),
        OnOwned::Track(t) => name(*t),
        OnOwned::Items { first, count: 1, .. } => format!("item {} of {}", first.ordinal, name(first.track)),
        OnOwned::Items { first, count, .. } => format!("{count} items of {}", name(first.track)),
        OnOwned::User(_) => "a user item".to_owned(),
        OnOwned::Unknown(_) => "something a newer version names".to_owned(),
    };
    format!("[{}] {what}", index + 1)
}

/// Why an anchor is not lit as named; none for one that is.
fn anchor_note(state: &AnchorState, placed: bool) -> Option<String> {
    let why = match state {
        AnchorState::Exact if placed => return None,
        AnchorState::Exact => "not on the view's clock",
        AnchorState::OlderResult { shown } if shown.is_empty() => "no run shows there now",
        AnchorState::OlderResult { .. } => "a newer run shows there now",
        AnchorState::Gone(GoneWhy::UnknownRun) => "its run is not in the project",
        AnchorState::Gone(GoneWhy::Deleted) => "its run was deleted; restoring it brings the items back",
        AnchorState::Gone(GoneWhy::Removed) => "its run's bytes were removed",
        AnchorState::Gone(GoneWhy::Pruned) => "its track was pruned",
        AnchorState::Gone(GoneWhy::NoTrack) => "no layer shows its track",
        AnchorState::Gone(_) => "what it names is gone",
        AnchorState::NoMap => "its clock has no map to the view's clock",
        AnchorState::Unknown => "a newer version of eventfull made it",
    };
    Some(why.to_owned())
}
