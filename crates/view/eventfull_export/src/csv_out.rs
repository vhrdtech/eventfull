//! Threads as CSV: a row per comment.

use eventfull_core::{AnchorOwned, OnOwned, Place, ThreadState};
use eventfull_store::Post;
use eventfull_view::comments::ShownThread;

use crate::{Export, ExportError, time};

/// The columns of the CSV an export writes, in order.
pub(crate) const COLUMNS: [&str; 9] = ["thread", "author", "time", "state", "tags", "on", "start_s", "end_s", "text"];
/// Characters a spreadsheet may take to start a formula, and the mark that stops it.
pub(crate) const FORMULA_STARTS: [char; 7] = ['=', '+', '-', '@', '\t', '\r', QUOTE];
pub(crate) const QUOTE: char = '\'';

/// The threads of `export` as CSV, a row per comment, a thread's root first.
///
/// `thread` numbers the threads from 1. `time` is when the comment was posted, in UTC. A root's `on` says what its
/// first anchor is on (`time`, `track`, `items`, `user`, `other`, `unplaced` for one without a map to the view's
/// clock, `project` for no anchor), and `start_s` and `end_s` where that anchor lies, in seconds of the export's clock.
/// Tags are separated by `;`. A text a spreadsheet would take for a formula starts with `'`.
///
/// # Errors
///
/// [ExportError::OtherClock] for a clock that is not the view's.
///
/// # Panics
///
/// Never: every field written is a str.
pub fn csv(export: &Export<'_>) -> Result<String, ExportError> {
    export.check()?;
    let mut out = csv::Writer::from_writer(Vec::new());
    out.write_record(COLUMNS)?;
    for (n, thread) in export.view.threads().iter().enumerate() {
        let number = (n + 1).to_string();
        for (k, post) in thread.thread().posts().enumerate() {
            let [on, start, end] = if k == 0 { placed(export, thread) } else { Default::default() };
            out.write_record([
                &number,
                &guarded(post.byline().unwrap_or_default()),
                &time::utc_of_wall(post.wall),
                state(post),
                &guarded(&tags(&post.comment.tags)),
                &on,
                &start,
                &end,
                &guarded(&post.comment.text),
            ])?;
        }
    }
    let bytes = out.into_inner().map_err(|e| ::csv::Error::from(e.into_error()))?;
    Ok(String::from_utf8(bytes).expect("every field written is a str"))
}

/// The `on`, `start_s` and `end_s` of `thread`'s root.
fn placed(export: &Export<'_>, thread: &ShownThread) -> [String; 3] {
    let Some(anchor) = thread.thread().anchors.first() else {
        return ["project".to_owned(), String::new(), String::new()];
    };
    let Some(span) = thread.on_view.first().copied().flatten() else {
        return ["unplaced".to_owned(), String::new(), String::new()];
    };
    let end = if is_instant(anchor) {
        String::new()
    } else {
        time::seconds(export.clock, span.end()).unwrap_or_default()
    };
    [
        on_word(&anchor.on).to_owned(),
        time::seconds(export.clock, span.start()).unwrap_or_default(),
        end,
    ]
}

fn is_instant(anchor: &AnchorOwned) -> bool {
    matches!(anchor.place, Place::At(_))
}

fn on_word(on: &OnOwned) -> &'static str {
    match on {
        OnOwned::Time => "time",
        OnOwned::Track(_) => "track",
        OnOwned::Items { .. } => "items",
        OnOwned::User(_) => "user",
        OnOwned::Unknown(_) => "other",
    }
}

/// The state `post` sets; empty when it sets none.
fn state(post: &Post) -> &'static str {
    match post.comment.state {
        Some(ThreadState::Resolved) => "resolved",
        Some(ThreadState::Reopened) => "reopened",
        _ => "",
    }
}

/// `tags` joined by `;`, a `;` or `\` of a tag behind a `\`.
fn tags(tags: &[String]) -> String {
    let escaped: Vec<String> = tags.iter().map(|t| t.replace('\\', "\\\\").replace(';', "\\;")).collect();
    escaped.join(";")
}

/// `text` as a cell no spreadsheet reads as a formula.
fn guarded(text: &str) -> String {
    if text.starts_with(FORMULA_STARTS) {
        format!("{QUOTE}{text}")
    } else {
        text.to_owned()
    }
}
