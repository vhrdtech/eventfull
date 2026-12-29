//! The focused thread's card (its posts, its anchors to step to, reply and resolve) and the composer of a new thread, a
//! reply or an edit. A control that cannot act now is shown disabled and says why.

use egui::{Key, Modifiers, Pos2, RichText, Ui, vec2};
use eventfull_core::{EntryRef, ThreadState};
use eventfull_store::{Store, Tracks};
use eventfull_view::comments::{CommentCommand, CommentLimit, DraftOf, ShownThread};
use eventfull_view::{Orientation, ViewState};

use super::super::EditEvent;
use super::lane::{author_ink, state_note};
use super::{Commenting, Hand, anchor_note, anchor_text, author};
use crate::theme::Theme;

/// Width of the thread card and the composer, in points.
const CARD_PX: f32 = 320.0;
/// Points between the card and the lane or the mark.
const CARD_GAP_PX: f32 = 6.0;
/// Rows of the composer's text box.
const TEXT_ROWS: usize = 3;
/// Why posting, replying and resolving are off without a writer.
const NO_EDITOR: &str = "Needs an editor: the host has not turned editing or a comment writer on";

/// What one frame of the cards reads from the timeline.
pub(in super::super) struct CardScene<'a> {
    pub(in super::super) theme: &'a Theme,
    pub(in super::super) o: Orientation,
    pub(in super::super) store: &'a Store,
    pub(in super::super) tracks: &'a Tracks,
    /// Whether the timeline takes the keys (TL-316).
    pub(in super::super) keys: bool,
}

/// What a click in the thread card asks for.
#[derive(Clone, Copy)]
enum CardAction {
    Reply(EntryRef),
    SetState(EntryRef, ThreadState),
    GoTo(usize),
    ShowAll,
    Close,
}

/// What a click or a key in the composer asks for.
#[derive(Clone, Copy)]
enum ComposerAction {
    Post,
    Cancel,
    Discard,
    RemoveAnchor(usize),
}

impl Commenting {
    /// The focused thread's card and the composer, and what their clicks and keys did.
    pub(in super::super) fn cards(&mut self, ui: &Ui, view: &mut ViewState, s: &CardScene<'_>, mut hand: Hand<'_>) -> Option<EditEvent> {
        let mut event = None;
        // the card's width on screen: its text and the popup frame's margins
        let outer = CARD_PX + egui::Frame::popup(ui.style()).total_margin().sum().x;
        let card_at = self.card_at(s, outer);
        let mut action = None;
        let focused = self.view.focused().and_then(|r| self.view.thread(r)).cloned();
        let reply_open = self.reply_open(focused.as_ref());
        if let Some(t) = &focused {
            let can = hand.writer.is_some();
            let mut composed = None;
            egui::Area::new(ui.scope_id().with("eventfull-comment-card"))
                .fixed_pos(card_at)
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        crate::theme::compact(ui);
                        ui.set_width(CARD_PX);
                        action = self.thread_card(ui, s, t, &mut hand);
                        if reply_open {
                            ui.separator();
                            composed = self.composer(ui, s, can);
                        }
                    });
                });
            if let Some(a) = composed {
                event = self.composer_action(a, s, &mut hand);
            }
        }
        if let Some(a) = action {
            event = self.card_action(a, view, s, &mut hand).or(event);
        }
        // a reply the card's button opened this frame shows in the card from the next frame on
        if self.view.draft().is_some() && !self.reply_open(focused.as_ref()) {
            let can_post = hand.writer.is_some();
            let mut composed = None;
            egui::Area::new(ui.scope_id().with("eventfull-comment-composer"))
                .fixed_pos(if focused.is_some() {
                    card_at + vec2(outer + CARD_GAP_PX, 0.0)
                } else {
                    card_at
                })
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        crate::theme::compact(ui);
                        ui.set_width(CARD_PX);
                        composed = self.composer(ui, s, can_post);
                    });
                });
            if let Some(a) = composed {
                event = self.composer_action(a, s, &mut hand).or(event);
            }
        }
        event
    }

    /// Whether the draft is a reply to or an edit in the focused thread, which its card holds.
    fn reply_open(&self, focused: Option<&ShownThread>) -> bool {
        let (Some(t), Some(d)) = (focused, self.view.draft()) else {
            return false;
        };
        match &d.of {
            DraftOf::Reply { root } => *root == t.root(),
            DraftOf::Edit { item, .. } => t.thread().posts().any(|p| p.id == item.id),
            DraftOf::Thread { .. } => false,
        }
    }

    /// Where the card `outer` points wide opens: past the lane, beside the focused thread's mark where there is room so the anchors under
    /// the mark stay in sight, else from the mark's start; from the lane's start without a mark.
    fn card_at(&self, s: &CardScene<'_>, outer: f32) -> Pos2 {
        let lane = self.lane_rect().unwrap_or(egui::Rect::NOTHING);
        let mark = self.view.focused().and_then(|r| self.mark_rect(r)).unwrap_or(lane);
        match s.o {
            Orientation::Horizontal => {
                let x = if mark.right() + CARD_GAP_PX + outer <= lane.right() {
                    mark.right() + CARD_GAP_PX
                } else if mark.left() - CARD_GAP_PX - outer >= lane.left() {
                    mark.left() - CARD_GAP_PX - outer
                } else {
                    mark.left().max(lane.left())
                };
                egui::pos2(x, lane.bottom() + CARD_GAP_PX)
            }
            Orientation::Vertical => egui::pos2(lane.right() + CARD_GAP_PX, mark.top().max(lane.top())),
        }
    }

    /// The card of thread `t`: its posts, its anchors as chips, its buttons and the newest refusal.
    fn thread_card(&mut self, ui: &mut Ui, s: &CardScene<'_>, t: &ShownThread, hand: &mut Hand<'_>) -> Option<CardAction> {
        let theme = s.theme;
        let thread = t.thread();
        let mut action = None;
        ui.horizontal(|ui| {
            let name = RichText::new(author(&thread.root, hand.names))
                .font(theme.caption_font())
                .color(author_ink(theme, &thread.root));
            ui.label(name);
            let state = if thread.is_resolved() { "resolved" } else { "open" };
            ui.label(RichText::new(state).font(theme.label_font()).weak());
        });
        if !thread.root.comment.tags.is_empty() {
            let tags: Vec<String> = thread.root.comment.tags.iter().map(|t| format!("#{t}")).collect();
            ui.label(RichText::new(tags.join(" ")).font(theme.label_font()).weak());
        }
        for p in thread.posts() {
            if p.id != thread.root.id {
                ui.add_space(ui.spacing().item_spacing.y);
                ui.label(RichText::new(author(p, hand.names)).font(theme.heading_font()).color(author_ink(theme, p)));
            }
            if p.comment.text.is_empty() {
                ui.label(RichText::new(state_note(p)).font(theme.ui_font()).weak());
            } else {
                ui.label(RichText::new(&p.comment.text).font(theme.ui_font()));
            }
        }
        if let Some(part) = &mut hand.part {
            part(ui, t.root());
        }
        ui.separator();
        let mut hot = None;
        ui.horizontal_wrapped(|ui| {
            for (i, (a, r)) in thread.anchors.iter().zip(&t.thread.resolved).enumerate() {
                let placed = t.on_view.get(i).copied().flatten().is_some();
                let resp = ui.add_enabled(placed, egui::Button::new(anchor_text(i, &a.on, s.tracks)).small());
                let resp = match anchor_note(&r.state, placed) {
                    Some(note) if placed => resp.on_hover_text(note),
                    Some(note) => resp.on_disabled_hover_text(note),
                    None => resp.on_hover_text("go to it"),
                };
                if resp.hovered() {
                    hot = Some(i);
                }
                if resp.clicked() {
                    action = Some(CardAction::GoTo(i));
                }
            }
            if thread.anchors.is_empty() {
                ui.label(RichText::new("about the whole project").font(theme.ui_font()).weak());
            }
        });
        // a chip lights its anchor alone while hovered; leaving it lights them all again
        if hot != self.chip_hover {
            self.chip_hover = hot;
            self.view.set_hot(hot);
        }
        ui.horizontal(|ui| {
            let can = hand.writer.is_some();
            let replying = matches!(self.view.draft().map(|d| &d.of), Some(DraftOf::Reply { root }) if *root == t.root());
            let reply = ui.add_enabled(can && !replying, egui::Button::new("Reply"));
            let reply = if can {
                reply.on_disabled_hover_text("The reply is open below")
            } else {
                reply.on_disabled_hover_text(NO_EDITOR)
            };
            if reply.clicked() {
                action = Some(CardAction::Reply(t.root()));
            }
            let (label, state) = if thread.is_resolved() {
                ("Reopen", ThreadState::Reopened)
            } else {
                ("Resolve", ThreadState::Resolved)
            };
            if ui.add_enabled(can, egui::Button::new(label)).on_disabled_hover_text(NO_EDITOR).clicked() {
                action = Some(CardAction::SetState(t.root(), state));
            }
            let fit = ui.add_enabled(t.hull.is_some(), egui::Button::new("Show all"));
            if fit.on_disabled_hover_text("No anchor of it is on the view's clock").clicked() {
                action = Some(CardAction::ShowAll);
            }
            if ui.button("Close").on_hover_text("Escape").clicked() {
                action = Some(CardAction::Close);
            }
        });
        if !self.reply_open(Some(t))
            && let Some(e) = &self.error
        {
            ui.label(RichText::new(e).font(theme.ui_font()).color(ui.visuals().error_fg_color));
        }
        action
    }

    /// Runs a thread card's `action`.
    fn card_action(&mut self, action: CardAction, view: &mut ViewState, s: &CardScene<'_>, hand: &mut Hand<'_>) -> Option<EditEvent> {
        match action {
            CardAction::Reply(root) => self.compose_reply(root),
            CardAction::SetState(root, state) => {
                let w = hand.writer.as_deref_mut()?;
                let r = self.view.set_state(root, state, w, s.store);
                return Some(self.outcome(r));
            }
            CardAction::GoTo(i) => self.error = self.view.go_to_anchor(i, view).err().map(|e| super::refusal(&e)),
            CardAction::ShowAll => self.command(CommentCommand::ShowAllAnchors, view),
            CardAction::Close => self.view.unfocus(),
        }
        None
    }

    /// The composer of the open draft: what it becomes, its anchors, its text, Post and Cancel. Ctrl+Enter posts,
    /// Escape cancels and keeps the draft for the next compose of the same thing.
    fn composer(&mut self, ui: &mut Ui, s: &CardScene<'_>, can_post: bool) -> Option<ComposerAction> {
        let theme = s.theme;
        let focus = core::mem::take(&mut self.focus_text);
        let error = self.error.clone();
        let draft = self.view.draft_mut()?;
        let mut action = None;
        let title = match &draft.of {
            DraftOf::Thread { .. } => "New comment",
            DraftOf::Reply { .. } => "Your reply",
            DraftOf::Edit { .. } => "Edit comment",
        };
        ui.label(RichText::new(title).font(theme.caption_font()));
        if let DraftOf::Thread { anchors, merged, drawings } = &draft.of {
            ui.horizontal_wrapped(|ui| {
                for (i, a) in anchors.iter().enumerate() {
                    let chip = format!("{} \u{d7}", anchor_text(i, &a.on, s.tracks));
                    if ui.small_button(chip).on_hover_text("Remove this anchor").clicked() {
                        action = Some(ComposerAction::RemoveAnchor(i));
                    }
                }
                if anchors.is_empty() {
                    ui.label(RichText::new("about the whole project").font(theme.ui_font()).weak());
                }
            });
            if *merged {
                let note = "Items were merged into track anchors to stay within the anchors a thread holds";
                ui.label(RichText::new(note).font(theme.ui_font()).weak());
            }
            if !drawings.is_empty() {
                let n = drawings.len();
                let note = format!(
                    "Keeps the selection's outline: {n} drawing{}, shown when the thread is open",
                    if n == 1 { "" } else { "s" }
                );
                ui.label(RichText::new(note).font(theme.ui_font()).weak());
            }
        }
        let id = ui.scope_id().with("eventfull-comment-text");
        // the text typed in takes the key whichever timeline is active; with no text field in use, the active one does
        let typing = ui.memory(|m| m.focused());
        let post_key = typing.map_or(s.keys, |f| f == id) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let cancel_key = ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let edit = egui::TextEdit::multiline(&mut draft.text)
            .id(id)
            .desired_rows(TEXT_ROWS)
            .desired_width(f32::INFINITY)
            .hint_text("Comment; #tag adds a tag");
        let edit = crate::theme::field(ui, |ui| edit.show(ui));
        if focus {
            edit.response.request_focus();
        }
        let valid = draft.comment().map(|_| ()).map_err(limit_reason);
        if let Some(e) = error {
            ui.label(RichText::new(e).font(theme.ui_font()).color(ui.visuals().error_fg_color));
        }
        ui.horizontal(|ui| {
            let why = if can_post {
                valid.as_ref().err().cloned()
            } else {
                Some(NO_EDITOR.to_owned())
            };
            let post = ui.add_enabled(why.is_none(), egui::Button::new("Post"));
            let post = match &why {
                Some(w) => post.on_disabled_hover_text(w),
                None => post.on_hover_text("Ctrl+Enter"),
            };
            if post.clicked() || (post_key && why.is_none()) {
                action = Some(ComposerAction::Post);
            }
            if ui
                .button("Cancel")
                .on_hover_text("Escape: the draft is kept for the next comment on the same place")
                .clicked()
                || cancel_key
            {
                action = Some(ComposerAction::Cancel);
            }
            // dropping the draft cannot be undone: the first click asks, the second confirms
            if self.confirm_discard {
                let sure = ui.button("Drop the draft").on_hover_text("Click again to drop the draft; it cannot be undone");
                if sure.clicked() {
                    action = Some(ComposerAction::Discard);
                }
            } else if ui.button("Discard").on_hover_text("Drops the draft, after a second click").clicked() {
                self.confirm_discard = true;
            }
        });
        action
    }

    /// Runs a composer's `action`; a post goes through the writer.
    fn composer_action(&mut self, action: ComposerAction, s: &CardScene<'_>, hand: &mut Hand<'_>) -> Option<EditEvent> {
        match action {
            ComposerAction::Post => {
                self.confirm_discard = false;
                let w = hand.writer.as_deref_mut()?;
                let r = self.view.post(w, s.store);
                Some(self.outcome(r))
            }
            ComposerAction::Cancel => {
                self.confirm_discard = false;
                self.view.cancel();
                self.error = None;
                None
            }
            ComposerAction::Discard => {
                self.confirm_discard = false;
                self.view.discard();
                self.error = None;
                None
            }
            ComposerAction::RemoveAnchor(i) => {
                self.view.remove_anchor(i);
                None
            }
        }
    }
}

/// Why a draft cannot be posted, as its Post button says.
fn limit_reason(limit: CommentLimit) -> String {
    match limit {
        CommentLimit::Empty => "Write something first".to_owned(),
        l => format!("Too long to post: {l}"),
    }
}
