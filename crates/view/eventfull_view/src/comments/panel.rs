//! What the comments panel (MRK-4) asks of the view model: a thread opened and the timeline brought to it, batch
//! resolve, reopen and delete over a list of threads, and the texts a thread's row and posts show.

use eventfull_core::{EntryRef, ThreadState};
use eventfull_store::{Author, Post, Store};
use eventfull_time::Tick;

use super::{CommentError, CommentView, CommentWriter, ShownThread, Written};
use crate::exact::{Grid, civil_from_days};
use crate::ruler::fmt_wall_exact;
use crate::state::ViewState;

/// What a batch action did: each thread changed by one entry of its own, so an undo takes them back one at a time.
#[derive(Debug, Default)]
pub struct Batch {
    /// The threads changed, in the order asked, each with what the writer did.
    pub done: Vec<(EntryRef, Written)>,
    /// The threads already as asked: resolved ones a resolve skips, open ones a reopen skips.
    pub skipped: Vec<EntryRef>,
    /// The threads the writer or the view refused, with why.
    pub failed: Vec<(EntryRef, CommentError)>,
}

impl Batch {
    /// "3 resolved · 1 already so · 1 refused".
    pub fn summary(&self, verb: &str) -> String {
        let mut parts = vec![format!("{} {verb}", self.done.len())];
        if !self.skipped.is_empty() {
            parts.push(format!("{} already so", self.skipped.len()));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} refused", self.failed.len()));
        }
        parts.join(" · ")
    }
}

impl CommentView {
    /// Focuses the thread of `root` and brings the timeline to it: the cursor at its hull's start, the window moved
    /// only when the hull is not in view. A thread with no anchor placed is focused alone.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view does not show it, [CommentError::Window] when the view refused the
    /// window; the thread is focused in both cases but the first.
    pub fn open_thread(&mut self, root: EntryRef, view: &mut ViewState) -> Result<(), CommentError> {
        self.focus(root)?;
        if let Some(hull) = self.thread(root).and_then(|t| t.hull) {
            view.reveal(hull)?;
        }
        Ok(())
    }

    /// Resolves or reopens each thread of `roots` the view shows, one entry each; threads already so are skipped.
    pub fn set_state_all(&mut self, roots: &[EntryRef], state: ThreadState, writer: &mut dyn CommentWriter, store: &Store) -> Batch {
        let mut batch = Batch::default();
        for &root in roots {
            let already = self.thread(root).map(|t| t.thread().is_resolved() == (state == ThreadState::Resolved));
            match already {
                Some(true) => batch.skipped.push(root),
                _ => match self.set_state(root, state, writer, store) {
                    Ok(at) => batch.done.push((root, at)),
                    Err(e) => batch.failed.push((root, e)),
                },
            }
        }
        batch
    }

    /// Deletes each thread of `roots` with its replies and drawings, one entry each.
    pub fn delete_all(&mut self, roots: &[EntryRef], writer: &mut dyn CommentWriter, store: &Store) -> Batch {
        let mut batch = Batch::default();
        for &root in roots {
            match self.delete(root, writer, store) {
                Ok(at) => batch.done.push((root, at)),
                Err(e) => batch.failed.push((root, e)),
            }
        }
        batch
    }
}

/// An author's name, else "actor 7" for an actor the project never named.
pub fn author_name(author: &Author) -> String {
    author.name.clone().unwrap_or_else(|| format!("actor {}", author.id.0))
}

/// Who a post is by: the author it credits, else its [author_name].
pub fn post_author(post: &Post) -> String {
    post.credit.clone().unwrap_or_else(|| author_name(&post.author))
}

/// The first line of a post's text, else what its change of state says: "resolved", "reopened", or "" for neither.
pub fn first_line(post: &Post) -> &str {
    match post.comment.text.lines().find(|l| !l.trim().is_empty()) {
        Some(line) => line.trim(),
        None => match post.comment.state {
            Some(ThreadState::Resolved) => "resolved",
            Some(ThreadState::Reopened) => "reopened",
            Some(ThreadState::Unknown(_)) => "changed its state",
            None => "",
        },
    }
}

/// What a post's change of state reads as in its thread, "Bo resolved this"; none for a post that changes none.
pub fn state_change(post: &Post) -> Option<String> {
    let verb = match post.comment.state? {
        ThreadState::Resolved => "resolved",
        ThreadState::Reopened => "reopened",
        ThreadState::Unknown(_) => "changed the state of",
    };
    Some(format!("{} {verb} this", post_author(post)))
}

/// Where a thread starts on `view`'s clock, exact on its grid; none for a thread not placed or a clock without a grid.
pub fn thread_time(thread: &ShownThread, view: &ViewState) -> Option<String> {
    let start = thread.hull?.start();
    let clock = view.clock();
    let g = Grid::of(clock)?;
    Some(fmt_wall_exact(g.tick(start), &g, clock.origin() == eventfull_time::ClockOrigin::UnixEpoch))
}

/// An entry's wall time as a date and minute in UTC, "4 Dec 2026 14:03"; none for 0, which deterministic writers put.
pub fn wall_text(wall: Tick) -> Option<String> {
    const NS_PER_MIN: i128 = 60_000_000_000;
    const MIN_PER_DAY: i128 = 24 * 60;
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if wall.0 == 0 {
        return None;
    }
    let minutes = i128::from(wall.0).div_euclid(NS_PER_MIN);
    let (days, minute) = (minutes.div_euclid(MIN_PER_DAY), minutes.rem_euclid(MIN_PER_DAY));
    let (y, m, d) = civil_from_days(days);
    let month = MONTHS.get(usize::try_from(m - 1).ok()?)?;
    Some(format!("{d} {month} {y} {:02}:{:02}", minute / 60, minute % 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_text_is_a_utc_date_and_minute() {
        assert_eq!(wall_text(Tick(0)), None);
        // 2026-12-04 14:03:59 UTC
        assert_eq!(wall_text(Tick(1_796_393_039_000_000_000)).as_deref(), Some("4 Dec 2026 14:03"));
        assert_eq!(wall_text(Tick(-60_000_000_000)).as_deref(), Some("31 Dec 1969 23:59"));
    }
}
