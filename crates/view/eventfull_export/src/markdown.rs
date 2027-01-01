//! Threads as Markdown review notes.

use core::fmt::Write as _;

use eventfull_core::{ClockOrigin, ItemRef, OnOwned, Place, ThreadState, Tick, TickSpan, TrackId};
use eventfull_store::{AnchorState, Catalogue, GoneWhy, Post, Resolution, Store, StoreError, Tracks};
use eventfull_view::Texts;
use eventfull_view::comments::ShownThread;
use eventfull_view::decode::{Decoders, RunAt};

use crate::{Export, ExportError, time};

/// Items of one anchor described; the rest are counted.
pub const ITEMS_DESCRIBED_MAX: u64 = 20;
/// Characters of a thread's heading.
const TITLE_CHARS_MAX: usize = 80;

struct Page<'a> {
    export: &'a Export<'a>,
    store: &'a Store,
    decoders: &'a Decoders,
    tracks: &'a Tracks,
    out: String,
}

/// The threads of `export` as Markdown review notes.
///
/// A section per thread: state, tags, anchors as track names and times on the export's clock, the items named as
/// `decoders` describe them, and the comments with author and date.
///
/// Times of a clock counted from the Unix epoch read as UTC dates, of any other as seconds from its tick 0. A
/// comment's text is quoted as written, so its Markdown stays inside the quote.
///
/// # Errors
///
/// [ExportError::OtherClock] for a clock that is not the view's; [ExportError::Store] where a track or an item does
/// not read.
pub fn markdown(export: &Export<'_>, store: &Store, decoders: &Decoders) -> Result<String, ExportError> {
    export.check()?;
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[])?;
    let threads = export.view.threads();
    let mut page = Page {
        export,
        store,
        decoders,
        tracks: catalogue.tracks(),
        out: String::new(),
    };
    let unit = if is_dated(export) { "UTC" } else { "seconds" };
    page.line(format_args!("# Review notes"));
    page.line(format_args!(""));
    page.line(format_args!(
        "Times on clock `{}`, in {unit}. Threads: {}.",
        code(export.clock.label()),
        threads.len()
    ));
    for (n, thread) in threads.iter().enumerate() {
        page.thread(n + 1, thread)?;
    }
    Ok(page.out)
}

fn is_dated(export: &Export<'_>) -> bool {
    export.clock.origin() == ClockOrigin::UnixEpoch
}

impl Page<'_> {
    fn line(&mut self, line: core::fmt::Arguments<'_>) {
        writeln!(self.out, "{line}").expect("a String takes every write");
    }

    fn thread(&mut self, number: usize, shown: &ShownThread) -> Result<(), StoreError> {
        let thread = shown.thread();
        let title = thread.root.comment.text.lines().next().unwrap_or_default();
        let cut: String = title.chars().take(TITLE_CHARS_MAX).collect();
        let more = if cut.len() < title.len() { "…" } else { "" };
        self.line(format_args!(""));
        self.line(format_args!("## {number}. {}{more}", plain(&cut)));
        self.line(format_args!(""));
        self.line(format_args!("- State: {}", if thread.is_resolved() { "resolved" } else { "open" }));
        if !thread.root.comment.tags.is_empty() {
            let tags: Vec<String> = thread.root.comment.tags.iter().map(|t| plain(t)).collect();
            self.line(format_args!("- Tags: {}", tags.join(", ")));
        }
        if thread.anchors.is_empty() {
            self.line(format_args!("- Anchors: none, about the whole project"));
        } else {
            self.line(format_args!("- Anchors:"));
        }
        // the items the thread's anchors name: one a stretch and an anchor of its own both name is listed once
        let named: Vec<(ItemRef, u64)> = shown.thread.resolved.iter().filter_map(|r| r.items).collect();
        for ((anchor, resolved), on_view) in thread.anchors.iter().zip(&shown.thread.resolved).zip(&shown.on_view) {
            self.anchor(&anchor.on, anchor.place, resolved, *on_view, &named)?;
        }
        for post in thread.posts() {
            self.post(post);
        }
        Ok(())
    }

    fn anchor(
        &mut self,
        on: &OnOwned,
        place: Place,
        resolved: &Resolution,
        on_view: Option<TickSpan>,
        named: &[(ItemRef, u64)],
    ) -> Result<(), StoreError> {
        let what = match on {
            OnOwned::Time => "time".to_owned(),
            OnOwned::Track(track) => format!("track `{}`", self.track(*track)),
            OnOwned::Items { first, count, field } => {
                let items = if *count == 1 { "item" } else { "items" };
                let field = if field.is_empty() {
                    String::new()
                } else {
                    format!(", field `{}`", code(field))
                };
                format!("{count} {items} of track `{}`{field}", self.track(first.track))
            }
            OnOwned::User(_) => "another note".to_owned(),
            OnOwned::Unknown(_) => "something a newer version made".to_owned(),
        };
        let when = match on_view {
            Some(span) if matches!(place, Place::At(_)) => format!(" at {}", self.time(span.start())),
            Some(span) => format!(" from {} to {}", self.time(span.start()), self.time(span.end())),
            None => String::new(),
        };
        let state = match state_note(&resolved.state) {
            "" if on_view.is_none() => " (not placed on this clock)",
            note => note,
        };
        self.line(format_args!("  - {what}{when}{state}"));
        if let Some((first, count)) = resolved.items {
            self.items(first, count, named)?;
        }
        Ok(())
    }

    /// A line per item from `first`, as the track's decoder labels it, late items that lie among them with them and
    /// marked. The anchor names items of one run by their numbers, a late one as an item of its backfill run, which reads
    /// as a run without late items of its own. A late item that another anchor of `named` names is left to that one.
    fn items(&mut self, first: ItemRef, count: u64, named: &[(ItemRef, u64)]) -> Result<(), StoreError> {
        let described = self.store.described(first.run)?;
        let Some(def) = described.track_by_id(first.track) else {
            return Ok(());
        };
        let joined = self.store.read_joined(first.run)?;
        let decoder = self.decoders.for_run_def(def, RunAt::new(first.run, joined.run()));
        let reads = joined.events(first.track)?;
        let end = reads.own().end_ordinal();
        if count == 0 || first.ordinal >= end {
            return Ok(());
        }
        let last = first.ordinal.saturating_add(count - 1).min(end - 1);
        let places = reads.own_place(first.ordinal)?..reads.own_place(last)?.saturating_add(1);
        // the late items between the named ones, past those the anchor counts
        let late = (places.end.saturating_sub(places.start)).saturating_sub(last - first.ordinal + 1);
        let mut texts = Texts::default();
        for place in places.start..places.end.min(places.start.saturating_add(ITEMS_DESCRIBED_MAX)) {
            let Some(times) = reads.times(place)? else {
                continue;
            };
            let late_item = reads.item(place)?.filter(|(run, _)| *run != first.run);
            let is_named_apart = late_item.is_some_and(|(run, ordinal)| {
                named.iter().any(|(from, n)| {
                    from.run == run && from.track == first.track && ordinal.checked_sub(from.ordinal).is_some_and(|k| k < *n)
                })
            });
            if is_named_apart {
                continue;
            }
            texts.clear();
            let start = texts.list_start();
            if reads.with_payload(place, |p| decoder.labels(p, times.flags, &mut texts))?.is_none() {
                continue;
            }
            if let Some(label) = texts.list(texts.list_since(start)).next() {
                let label = code(label);
                let mark = if late_item.is_some() { " (late)" } else { "" };
                self.line(format_args!("    - `{label}`{mark}"));
            }
        }
        let total = count.saturating_add(late);
        if total > ITEMS_DESCRIBED_MAX {
            self.line(format_args!("    - and {} more", total - ITEMS_DESCRIBED_MAX));
        }
        Ok(())
    }

    fn track(&self, id: TrackId) -> String {
        self.tracks.get(id).map_or_else(|| format!("{:016x}", id.0), |facts| code(&facts.display))
    }

    fn time(&self, tick: Tick) -> String {
        let clock = self.export.clock;
        if is_dated(self.export)
            && let Some(at) = time::since_epoch(clock, tick)
        {
            time::utc(at)
        } else {
            time::seconds(clock, tick).map_or_else(|| format!("tick {}", tick.0), |s| format!("{s} s"))
        }
    }

    fn post(&mut self, post: &Post) {
        let author = post.byline().map_or_else(|| format!("actor {}", post.author.id.0), plain);
        let mut head = format!("**{author}**, {}", time::utc_of_wall(post.wall));
        if post.credit.is_some() {
            let by = post.author.name.as_deref().map_or_else(|| format!("actor {}", post.author.id.0), plain);
            write!(head, ", imported by {by}").expect("a String takes every write");
        }
        if let Some(edited) = &post.edited {
            write!(head, ", edited {}", time::utc_of_wall(edited.wall)).expect("a String takes every write");
        }
        match post.comment.state {
            Some(ThreadState::Resolved) => head.push_str(", resolved the thread"),
            Some(ThreadState::Reopened) => head.push_str(", reopened the thread"),
            _ => {}
        }
        self.line(format_args!(""));
        self.line(format_args!("{head}:"));
        self.line(format_args!(""));
        let text = post.comment.text.replace("\r\n", "\n");
        for line in text.split(['\n', '\r']) {
            let line = format!("> {line}");
            self.line(format_args!("{}", line.trim_end()));
        }
    }
}

fn state_note(state: &AnchorState) -> &'static str {
    match state {
        AnchorState::Exact | AnchorState::Unknown => "",
        AnchorState::OlderResult { .. } => " (of an older result)",
        AnchorState::NoMap => " (no map to this clock)",
        AnchorState::Gone(why) => match why {
            GoneWhy::Deleted => " (gone: the run is deleted)",
            GoneWhy::Removed | GoneWhy::Pruned => " (gone: the data is removed)",
            GoneWhy::ItemGone => " (gone: the note is deleted)",
            GoneWhy::UnknownRun | GoneWhy::Missing(_) | GoneWhy::NoTrack | GoneWhy::OtherClock(_) => " (gone: not shown)",
        },
    }
}

/// `text` for a code span: no backtick and no line break.
fn code(text: &str) -> String {
    text.replace('`', "'").replace(['\r', '\n'], " ")
}

/// `text` for a line of Markdown that says it as written.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\r' | '\n' => out.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|' | '~' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}
