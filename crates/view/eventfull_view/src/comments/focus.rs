//! The focused thread: its anchors lit on their own lanes, those outside the window counted for edge arrows, and the
//! jumps between threads and between a thread's anchors.

use eventfull_core::{EntryRef, ItemRef, OnOwned, TrackId};
use eventfull_store::AnchorState;
use eventfull_time::{Tick, TickSpan};

use super::{CommentError, CommentView};
use crate::command::{CommandSpec, Direction};
use crate::input::{WIDGET, default_chord};
use crate::state::ViewState;

/// The thread in focus, and the anchor lit alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Focus {
    pub(super) root: EntryRef,
    /// The anchor a jump stepped to or a `[n]` link is hovered on, by its index in the thread's anchors.
    pub(super) hot: Option<usize>,
}

/// One anchor of the focused thread as the lanes light it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lit {
    /// Its index in the thread's anchors: `[n]` in a comment's text names anchor n + 1.
    pub index: usize,
    /// What it points at: a time alone lights every lane.
    pub on: OnOwned,
    /// Its span on the view's clock; none for an anchor not placed there.
    pub span: Option<TickSpan>,
    /// The items it names from the first, while a shown layer holds them: outlined on their lane.
    pub items: Option<(ItemRef, u64)>,
    /// Whether what it names is shown, or why not.
    pub state: AnchorState,
    /// Whether it is the anchor a jump stepped to or a link is hovered on; the others dim while one is.
    pub hot: bool,
}

impl Lit {
    /// Whether it lights the lane of `track`: an anchor on the track, or on time alone.
    pub fn is_on(&self, track: TrackId) -> bool {
        match &self.on {
            OnOwned::Time => true,
            on => on.track() == Some(track),
        }
    }

    /// The field it names in its items' tooltip; none for whole items or another anchor.
    pub fn field(&self) -> Option<&str> {
        match &self.on {
            OnOwned::Items { field, .. } if !field.is_empty() => Some(field),
            _ => None,
        }
    }
}

/// How many of the focused thread's placed anchors lie outside the window, for the arrows at its edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OffScreen {
    /// Anchors ending before the window.
    pub before: usize,
    /// Anchors starting after the window.
    pub after: usize,
}

/// A comment command: jumps and focus, by stable id, beside the view's [COMMANDS](crate::COMMANDS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentCommand {
    /// Focuses the next thread after the cursor and puts the cursor at its start.
    NextThread,
    /// Focuses the previous thread before the cursor and puts the cursor at its start.
    PreviousThread,
    /// Steps to the focused thread's next anchor.
    NextAnchor,
    /// Steps to the focused thread's previous anchor.
    PreviousAnchor,
    /// Fits the window to the focused thread's anchors.
    ShowAllAnchors,
    /// Drops the focus.
    Unfocus,
}

/// Every comment command with its stable id, title, description and default key, in palette order.
pub const COMMENT_COMMANDS: &[(CommentCommand, CommandSpec)] = &[
    spec(
        CommentCommand::NextThread,
        "nav.next_thread",
        "Next comment",
        "Focuses the next comment thread the lane shows after the cursor and puts the cursor at its start.",
        WIDGET,
    ),
    spec(
        CommentCommand::PreviousThread,
        "nav.previous_thread",
        "Previous comment",
        "Focuses the previous comment thread the lane shows before the cursor and puts the cursor at its start.",
        WIDGET,
    ),
    spec(
        CommentCommand::NextAnchor,
        "nav.next_anchor",
        "Next anchor",
        "Steps to the focused thread's next anchor and lights it alone.",
        WIDGET,
    ),
    spec(
        CommentCommand::PreviousAnchor,
        "nav.previous_anchor",
        "Previous anchor",
        "Steps to the focused thread's previous anchor and lights it alone.",
        WIDGET,
    ),
    spec(
        CommentCommand::ShowAllAnchors,
        "comment.show_all_anchors",
        "Show all anchors",
        "Fits the window to every anchor of the focused thread.",
        WIDGET,
    ),
    spec(
        CommentCommand::Unfocus,
        "comment.unfocus",
        "Unfocus comment",
        "Drops the focus on a comment thread.",
        WIDGET,
    ),
];

const fn spec(
    command: CommentCommand,
    id: &'static str,
    title: &'static str,
    description: &'static str,
    key: Option<&'static str>,
) -> (CommentCommand, CommandSpec) {
    (command, CommandSpec { id, title, description, key: default_chord(id, key), args: &[] })
}

impl CommentCommand {
    /// The command with stable id `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        COMMENT_COMMANDS.iter().find(|(_, s)| s.id == id).map(|(c, _)| *c)
    }

    /// Its stable id.
    ///
    /// # Panics
    ///
    /// Never: [COMMENT_COMMANDS] lists every command.
    pub fn id(self) -> &'static str {
        COMMENT_COMMANDS
            .iter()
            .find(|(c, _)| *c == self)
            .map(|(_, s)| s.id)
            .expect("COMMENT_COMMANDS lists every command")
    }
}

impl CommentView {
    /// The focused thread's root.
    pub fn focused(&self) -> Option<EntryRef> {
        self.focus.map(|f| f.root)
    }

    /// Focuses the thread whose root is `root`, no anchor lit alone.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view does not show it.
    pub fn focus(&mut self, root: EntryRef) -> Result<(), CommentError> {
        self.index(root).ok_or(CommentError::NoThread(root))?;
        self.focus = Some(Focus { root, hot: None });
        Ok(())
    }

    /// Drops the focus.
    pub fn unfocus(&mut self) {
        self.focus = None;
    }

    /// Lights anchor `index` of the focused thread alone, as a hovered `[n]` link does, or all of them again.
    pub fn set_hot(&mut self, index: Option<usize>) {
        if let Some(f) = &mut self.focus {
            f.hot = index;
        }
    }

    /// The focused thread's anchors as the lanes light them, in the thread's order; empty without a focus.
    pub fn lit(&self) -> Vec<Lit> {
        let Some(f) = self.focus else { return Vec::new() };
        let Some(t) = self.thread(f.root) else { return Vec::new() };
        let anchors = t.thread.thread.anchors.iter().zip(&t.thread.resolved).zip(&t.on_view);
        anchors
            .enumerate()
            .map(|(index, ((a, r), span))| Lit {
                index,
                on: a.on.clone(),
                span: *span,
                items: r.items,
                state: r.state.clone(),
                hot: f.hot == Some(index),
            })
            .collect()
    }

    /// The focused thread's anchors lit on the lane of `track`.
    pub fn lit_on(&self, track: TrackId) -> Vec<Lit> {
        let mut lit = self.lit();
        lit.retain(|l| l.is_on(track));
        lit
    }

    /// How many of the focused thread's placed anchors lie wholly before and after `visible`.
    pub fn off_screen(&self, visible: TickSpan) -> OffScreen {
        let Some(t) = self.focus.and_then(|f| self.thread(f.root)) else {
            return OffScreen::default();
        };
        let spans = t.on_view.iter().flatten();
        let before = spans.clone().filter(|s| s.end() < visible.start()).count();
        let after = spans.filter(|s| s.start() > visible.end()).count();
        OffScreen { before, after }
    }

    /// Runs `command` on `view`: a jump moves the cursor and brings its target into view; nothing moves otherwise.
    ///
    /// # Errors
    ///
    /// [CommentError::NoMark] for no thread or anchor that way, [CommentError::NoFocus] for an anchor step or a fit
    /// without a focus, [CommentError::Window] when the view refused the window.
    pub fn command(&mut self, command: CommentCommand, view: &mut ViewState) -> Result<(), CommentError> {
        match command {
            CommentCommand::NextThread => self.step_thread(Direction::Forward, view),
            CommentCommand::PreviousThread => self.step_thread(Direction::Backward, view),
            CommentCommand::NextAnchor => self.step_anchor(Direction::Forward, view),
            CommentCommand::PreviousAnchor => self.step_anchor(Direction::Backward, view),
            CommentCommand::ShowAllAnchors => {
                let root = self.focused().ok_or(CommentError::NoFocus)?;
                let hull = self.thread(root).and_then(|t| t.hull).ok_or(CommentError::NoMark)?;
                view.fit(hull)?;
                Ok(())
            }
            CommentCommand::Unfocus => {
                self.unfocus();
                Ok(())
            }
        }
    }

    /// Focuses the next placed thread from the cursor (else the window's start) in `dir`, past the focused one when the
    /// cursor is at its start, and reveals it.
    fn step_thread(&mut self, dir: Direction, view: &mut ViewState) -> Result<(), CommentError> {
        let from = match view.cursor() {
            Some(t) => t,
            None => view.visible()?.start(),
        };
        // each placed thread by its start, then by its order
        let placed = || self.threads.iter().enumerate().filter_map(|(i, t)| t.hull.map(|h| ((h.start(), i), h, t.root())));
        let focused = self.focused().and_then(|r| placed().find(|(.., root)| *root == r)).map(|(k, ..)| k);
        let focused = focused.filter(|(start, _)| *start == from);
        let next = match dir {
            Direction::Forward => {
                let key = focused.unwrap_or((from, usize::MAX));
                placed().filter(|(k, ..)| *k > key).min_by_key(|(k, ..)| *k)
            }
            Direction::Backward => {
                let key = focused.unwrap_or((from, 0));
                placed().filter(|(k, ..)| *k < key).max_by_key(|(k, ..)| *k)
            }
        };
        let (_, hull, root) = next.ok_or(CommentError::NoMark)?;
        view.reveal(hull)?;
        self.focus = Some(Focus { root, hot: None });
        Ok(())
    }

    /// Steps the focused thread's hot anchor to the next placed one in `dir`, in order of their starts, and reveals it.
    fn step_anchor(&mut self, dir: Direction, view: &mut ViewState) -> Result<(), CommentError> {
        let f = self.focus.ok_or(CommentError::NoFocus)?;
        let t = self.thread(f.root).ok_or(CommentError::NoFocus)?;
        let mut order: Vec<(Tick, usize)> = t.on_view.iter().enumerate().filter_map(|(i, s)| s.map(|s| (s.start(), i))).collect();
        order.sort_unstable();
        let at = f.hot.and_then(|h| order.iter().position(|(_, i)| *i == h));
        let next = match (dir, at) {
            (Direction::Forward, None) => order.first(),
            (Direction::Forward, Some(p)) => order.get(p + 1),
            (Direction::Backward, None) => order.last(),
            (Direction::Backward, Some(p)) => p.checked_sub(1).and_then(|p| order.get(p)),
        };
        let &(_, index) = next.ok_or(CommentError::NoMark)?;
        self.go_to_anchor(index, view)
    }

    /// Lights anchor `index` of the focused thread alone and reveals it, as a click on its chip does.
    ///
    /// # Errors
    ///
    /// [CommentError::NoFocus] without a focus, [CommentError::NoMark] for an anchor not placed on the view's clock.
    pub fn go_to_anchor(&mut self, index: usize, view: &mut ViewState) -> Result<(), CommentError> {
        let root = self.focused().ok_or(CommentError::NoFocus)?;
        let span = self
            .thread(root)
            .and_then(|t| t.on_view.get(index).copied().flatten())
            .ok_or(CommentError::NoMark)?;
        view.reveal(span)?;
        if let Some(f) = &mut self.focus {
            f.hot = Some(index);
        }
        Ok(())
    }
}
