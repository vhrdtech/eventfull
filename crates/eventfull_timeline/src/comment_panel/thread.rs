//! The opened thread: its anchors as chips, its posts with state changes inline, each post's edit and history, and
//! the reply box with resolve or reopen.

use egui::{Button, CollapsingHeader, RichText, TextEdit, Ui};
use eventfull_core::{EntryRef, OnOwned, ThreadState};
use eventfull_store::{AnchorState, Post, Tracks};
use eventfull_view::EditIntent;
use eventfull_view::comments::{CommentError, Draft, DraftOf, author_name, post_author, state_change, thread_time, wall_text};
use eventfull_view::edit::EditAction;

use super::{Act, CommentPanel, TEXT_ROWS, track_name};
use crate::theme::Theme;

/// Draws the thread of `root` as the comment view last read it.
pub(super) fn show(panel: &mut CommentPanel, ui: &mut Ui, theme: &Theme, root: EntryRef, tracks: Option<&Tracks>, act: &mut Act<'_>) {
    let Some(t) = act.comments.thread(root).cloned() else { return };
    let thread = t.thread();
    ui.horizontal_wrapped(|ui| {
        let (state, color) = if thread.is_resolved() {
            ("Resolved", theme.colors.ink3)
        } else {
            ("Open", theme.colors.accent)
        };
        ui.label(RichText::new(state).font(theme.label_bold_font()).color(color));
        for tag in &thread.root.comment.tags {
            ui.label(RichText::new(format!("#{tag}")).font(theme.ui_font()).color(theme.colors.accent));
        }
        if let Some(when) = thread_time(&t, act.view) {
            ui.label(RichText::new(when).font(theme.ui_font()).color(theme.colors.ink2));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Close").on_hover_text("Drops the focus; the thread stays").clicked() {
                act.comments.unfocus();
                act.out.changed = true;
            }
        });
    });
    anchors(ui, theme, &t, tracks, act);
    if !thread.drawings.is_empty() {
        let n = thread.drawings.len();
        CollapsingHeader::new(format!("{n} drawing{}", if n == 1 { "" } else { "s" }))
            .id_salt(("comment-drawings", root))
            .default_open(false)
            .show(ui, |ui| {
                for d in &thread.drawings {
                    ui.label(RichText::new(d.payload.ty.path.as_str()).font(theme.ui_font()).color(theme.colors.ink2));
                }
            });
    }
    ui.separator();
    for post in thread.posts() {
        self::post(ui, theme, post, post.id == root, act);
    }
    ui.separator();
    reply_box(panel, ui, theme, root, thread.is_resolved(), act);
}

/// One chip per anchor: where it is and whether what it names is shown; a click brings the view to it.
fn anchors(ui: &mut Ui, theme: &Theme, t: &eventfull_view::comments::ShownThread, tracks: Option<&Tracks>, act: &mut Act<'_>) {
    let anchors = t.thread().anchors.iter().zip(&t.thread.resolved).zip(&t.on_view);
    ui.horizontal_wrapped(|ui| {
        if t.thread().anchors.is_empty() {
            ui.label(RichText::new("about the whole project").font(theme.ui_font()).color(theme.colors.ink3));
        }
        for (index, ((a, r), on_view)) in anchors.enumerate() {
            let what = match &a.on {
                OnOwned::Time => "time".to_owned(),
                OnOwned::Track(tr) => track_name(*tr, tracks),
                OnOwned::Items { first, count, field } => {
                    let items = if *count == 1 {
                        format!("item {}", first.ordinal)
                    } else {
                        format!("{count} items")
                    };
                    let field = if field.is_empty() { String::new() } else { format!(".{field}") };
                    format!("{items}{field} of {}", track_name(first.track, tracks))
                }
                OnOwned::User(_) => "a user item".to_owned(),
                OnOwned::Unknown(_) => "an anchor of a newer writer".to_owned(),
            };
            let state = match &r.state {
                AnchorState::Exact => "",
                AnchorState::OlderResult { .. } => " · older result",
                AnchorState::Gone(_) => " · gone",
                AnchorState::NoMap => " · no map",
                AnchorState::Unknown => " · unknown",
            };
            let text = format!("[{}] {what}{state}", index + 1);
            let chip = ui.add_enabled(on_view.is_some(), Button::new(RichText::new(text).font(theme.ui_font())).small());
            let chip = chip.on_disabled_hover_text("Not placed on the view's clock: no map to it, or nothing left to place");
            if chip.clicked() {
                match act.comments.go_to_anchor(index, act.view) {
                    Ok(()) => act.out.changed = true,
                    Err(e) => act.failed(&e),
                }
            }
        }
    });
}

/// A post: author and date, its text or change of state, edited with its history, and its edit and delete.
fn post(ui: &mut Ui, theme: &Theme, post: &Post, root: bool, act: &mut Act<'_>) {
    let meta = |ui: &mut Ui| {
        let line = with_wall(post_author(post), post.wall);
        ui.label(RichText::new(line).font(theme.label_bold_font()).color(theme.colors.ink));
    };
    let editing = matches!(act.comments.draft(), Some(d) if matches!(&d.of, DraftOf::Edit { item, .. } if item.id == post.id));
    if editing {
        meta(ui);
        edit_box(ui, theme, act);
        return;
    }
    let text = post.comment.text.trim();
    let change = state_change(post);
    if text.is_empty()
        && let Some(change) = &change
    {
        ui.label(RichText::new(change).font(theme.ui_font()).italics().color(theme.colors.ink2));
        return;
    }
    ui.horizontal(|ui| {
        meta(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let delete = if root { "Delete thread" } else { "Delete" };
            let hint = if root {
                "Deletes the thread with its replies and drawings, as one edit"
            } else {
                "Deletes this reply"
            };
            if ui.small_button(delete).on_hover_text(hint).clicked() {
                match act.comments.delete(post.id, act.editor, act.store) {
                    Ok(_) => act.done(if root {
                        "thread deleted".to_owned()
                    } else {
                        "reply deleted".to_owned()
                    }),
                    Err(e) => act.failed(&e),
                }
            }
            if ui.small_button("Edit").clicked() {
                act.comments.cancel();
                if let Err(e) = act.comments.compose_edit(post.id) {
                    act.failed(&e);
                }
            }
        });
    });
    ui.label(RichText::new(text).font(theme.ui_font()).color(theme.colors.ink));
    if let Some(change) = change {
        ui.label(RichText::new(change).font(theme.ui_font()).italics().color(theme.colors.ink2));
    }
    if let Some(edited) = &post.edited {
        let header = with_wall(format!("edited by {}", author_name(&edited.by)), edited.wall);
        CollapsingHeader::new(RichText::new(header).font(theme.ui_font()).color(theme.colors.ink3))
            .id_salt(("comment-history", post.id))
            .default_open(false)
            .show(ui, |ui| history(ui, theme, post, act));
    }
}

/// Every earlier version of `post`, oldest first, each with who wrote it and when.
fn history(ui: &mut Ui, theme: &Theme, post: &Post, act: &Act<'_>) {
    let versions = act.store.post_history(post.id);
    let earlier = versions.len().saturating_sub(1);
    for (n, r) in versions.iter().take(earlier).enumerate() {
        let by = if r.version == post.made {
            post_author(post)
        } else {
            author_name(&r.by)
        };
        let line = with_wall(format!("version {} · {by}", n + 1), r.wall);
        ui.label(RichText::new(line).font(theme.ui_font()).color(theme.colors.ink2));
        ui.label(RichText::new(r.comment.text.as_str()).font(theme.ui_font()).color(theme.colors.ink3));
    }
}

/// `line`, then " · " and the wall time when the entry has one.
fn with_wall(line: String, wall: eventfull_time::Tick) -> String {
    match wall_text(wall) {
        Some(w) => format!("{line} · {w}"),
        None => line,
    }
}

/// The open edit's text, with save and cancel.
fn edit_box(ui: &mut Ui, theme: &Theme, act: &mut Act<'_>) {
    if let Some(d) = act.comments.draft_mut() {
        let label = ui.label(RichText::new("New text").font(theme.ui_font()).color(theme.colors.ink2));
        ui.add(TextEdit::multiline(&mut d.text).desired_rows(TEXT_ROWS).desired_width(f32::INFINITY))
            .labelled_by(label.id);
    }
    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            match act.comments.post(act.editor, act.store) {
                Ok(_) => act.done("edited".to_owned()),
                Err(e) => act.failed(&e),
            }
        }
        if ui
            .button("Cancel")
            .on_hover_text("Closes the edit; editing the post again brings the text back")
            .clicked()
        {
            act.comments.cancel();
        }
    });
}

/// The reply box: reply, and resolve or reopen with the reply's text, or alone when there is none.
fn reply_box(panel: &mut CommentPanel, ui: &mut Ui, theme: &Theme, root: EntryRef, resolved: bool, act: &mut Act<'_>) {
    let text = panel.replies.entry(root).or_default();
    let label = ui.label(RichText::new("Reply").font(theme.ui_font()).color(theme.colors.ink2));
    ui.add(
        TextEdit::multiline(text)
            .hint_text("Write a reply")
            .desired_rows(TEXT_ROWS)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
    let empty = text.trim().is_empty();
    let mut send = None;
    ui.horizontal(|ui| {
        let reply = ui.add_enabled(!empty, Button::new("Send reply")).on_disabled_hover_text("Write a reply first");
        if reply.clicked() {
            send = Some(None);
        }
        let (state, verb) = if resolved {
            (ThreadState::Reopened, "Reopen")
        } else {
            (ThreadState::Resolved, "Resolve")
        };
        let label = if empty {
            verb.to_owned()
        } else {
            format!("Reply and {}", verb.to_lowercase())
        };
        if ui.button(label).clicked() {
            send = Some(Some(state));
        }
    });
    let Some(state) = send else { return };
    let text = panel.replies.get(&root).cloned().unwrap_or_default();
    match reply(root, text, state, act) {
        Ok(()) => {
            panel.replies.remove(&root);
            let what = match state {
                Some(ThreadState::Resolved) => "resolved",
                Some(_) => "reopened",
                None => "replied",
            };
            act.done(what.to_owned());
        }
        Err(e) => act.failed(&e),
    }
}

/// Posts a reply to the thread of `root` through the editor as one entry, past the composer: a draft open there stays.
fn reply(root: EntryRef, text: String, state: Option<ThreadState>, act: &mut Act<'_>) -> Result<(), CommentError> {
    let draft = Draft { of: DraftOf::Reply { root }, text, tags: Vec::new(), state };
    let comment = draft.comment().map_err(CommentError::Limit)?;
    let intent = EditIntent::Post { anchors: Vec::new(), parent: Some(root), comment };
    act.editor.run(act.store, EditAction::Intent(intent))?;
    act.comments.invalidate();
    Ok(())
}
