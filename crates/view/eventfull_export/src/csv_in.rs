//! Time-only threads read from CSV and put as new threads.

use core::error::Error;
use core::fmt;
use std::collections::BTreeMap;

use eventfull_core::{
    ACTOR_NAME_BYTES_MAX, Actor, AnchorOwned, CallOwned, CommentOwned, EntryRef, EntryTrack, NewItemOwned, OnOwned, PUT_ITEMS_MAX, Place,
    PutItemsOwned, TAG_BYTES_MAX, TAGS_MAX, TEXT_BYTES_MAX, ThreadState, Tick, TickSpan, UserItemOwned,
};
use eventfull_store::{CallMadeError, Store, StoreError};
use eventfull_time::Clock;
use eventfull_view::{IntentError, typed};

use crate::csv_out::{FORMULA_STARTS, QUOTE};
use crate::time;

/// Bytes of a CSV an import reads.
pub const CSV_BYTES_MAX: usize = 1 << 20;
/// Columns of a CSV an import reads.
pub const CSV_COLUMNS_MAX: usize = 32;

/// A thread read from a CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvThread {
    /// Its time anchor; none for a thread about the whole project.
    pub place: Option<Place>,
    /// The root first.
    pub comments: Vec<CsvComment>,
}

/// One comment of a [CsvThread].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvComment {
    /// Who the CSV says wrote it.
    pub author: Option<String>,
    pub comment: CommentOwned,
}

/// What of a CSV an import leaves out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Skipped {
    /// Threads whose root is not on time alone: on a track, on items, on a user item, or without a place.
    pub threads: usize,
    /// Their comments.
    pub comments: usize,
}

/// What [import_csv] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The entry that put every thread; none when the CSV holds none to put.
    pub entry: Option<EntryRef>,
    /// Threads put.
    pub threads: usize,
    /// Their comments.
    pub comments: usize,
    pub skipped: Skipped,
}

/// Why a CSV was refused; nothing is put.
#[derive(Debug)]
pub enum ImportError {
    /// Longer than [CSV_BYTES_MAX].
    TooLarge,
    /// More columns than [CSV_COLUMNS_MAX].
    TooManyColumns,
    /// More rows than one entry puts items ([PUT_ITEMS_MAX]).
    TooManyRows,
    /// A needed column is not in the header.
    NoColumn(&'static str),
    /// Not CSV: rows of unequal length, or bytes that are not UTF-8.
    Csv(csv::Error),
    /// A row that does not read, by the line it starts on.
    Row { line: u64, why: RowError },
    /// A comment did not encode.
    Encode(IntentError),
    /// The store refused the entry.
    Store(StoreError),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the CSV is longer than {CSV_BYTES_MAX} bytes"),
            Self::TooManyColumns => write!(f, "the CSV has more than {CSV_COLUMNS_MAX} columns"),
            Self::TooManyRows => write!(f, "the CSV has more than {PUT_ITEMS_MAX} rows"),
            Self::NoColumn(name) => write!(f, "the CSV has no column `{name}`"),
            Self::Csv(e) => write!(f, "{e}"),
            Self::Row { line, why } => write!(f, "line {line}: {why}"),
            Self::Encode(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl Error for ImportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Csv(e) => Some(e),
            Self::Row { why, .. } => Some(why),
            Self::Encode(e) => Some(e),
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<csv::Error> for ImportError {
    fn from(e: csv::Error) -> Self {
        Self::Csv(e)
    }
}

/// Why a row does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowError {
    /// `start_s` or `end_s` is not a time in seconds.
    Time,
    EndBeforeStart,
    /// A thread on time has no `start_s`.
    NoStart,
    /// The state is none of `open`, `resolved` and `reopened`.
    State,
    /// The text is longer than [TEXT_BYTES_MAX].
    TextTooLong,
    /// More than [TAGS_MAX] tags, or one longer than [TAG_BYTES_MAX].
    Tags,
    /// The author is longer than [ACTOR_NAME_BYTES_MAX].
    AuthorTooLong,
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Time => f.write_str("start_s or end_s is not a time in seconds"),
            Self::EndBeforeStart => f.write_str("the end is before the start"),
            Self::NoStart => f.write_str("a thread on time has no start_s"),
            Self::State => f.write_str("the state is none of open, resolved and reopened"),
            Self::TextTooLong => write!(f, "the text is longer than {TEXT_BYTES_MAX} bytes"),
            Self::Tags => write!(f, "more than {TAGS_MAX} tags, or a tag longer than {TAG_BYTES_MAX} bytes"),
            Self::AuthorTooLong => write!(f, "the author is longer than {ACTOR_NAME_BYTES_MAX} bytes"),
        }
    }
}

impl Error for RowError {}

/// The columns of a CSV, by where each lies.
struct Columns {
    thread: Option<usize>,
    author: Option<usize>,
    state: Option<usize>,
    tags: Option<usize>,
    on: Option<usize>,
    start: usize,
    end: Option<usize>,
    text: usize,
}

impl Columns {
    fn of(header: &csv::StringRecord) -> Result<Self, ImportError> {
        if header.len() > CSV_COLUMNS_MAX {
            return Err(ImportError::TooManyColumns);
        }
        let at = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
        Ok(Self {
            thread: at("thread"),
            author: at("author"),
            state: at("state"),
            tags: at("tags"),
            on: at("on"),
            start: at("start_s").ok_or(ImportError::NoColumn("start_s"))?,
            end: at("end_s"),
            text: at("text").ok_or(ImportError::NoColumn("text"))?,
        })
    }
}

/// The threads of the CSV `bytes`, their times in seconds of `clock`, and what was left out.
///
/// A header names the columns; `start_s` and `text` are needed, `end_s`, `author`, `tags` (separated by `;`), `state`,
/// `thread` and `on` are read when there, any other is ignored. Rows with the same `thread` are one thread, the first
/// of them its root; a row without one is a thread of its own. A root whose `on` is `time` or empty is anchored on
/// time, from `start_s` to `end_s`, or at `start_s` without an end; `project` makes a thread without an anchor; any
/// other word leaves the thread out.
///
/// # Errors
///
/// [ImportError] for a CSV past a limit, without a needed column, or with a row that does not read.
pub fn read_csv(bytes: &[u8], clock: &Clock) -> Result<(Vec<CsvThread>, Skipped), ImportError> {
    if bytes.len() > CSV_BYTES_MAX {
        return Err(ImportError::TooLarge);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut reader = csv::Reader::from_reader(bytes);
    let columns = Columns::of(reader.headers()?)?;
    let mut threads: Vec<CsvThread> = Vec::new();
    let mut skipped = Skipped::default();
    // where each thread named lies in `threads`; none for one left out
    let mut named: BTreeMap<String, Option<usize>> = BTreeMap::new();
    for (n, record) in reader.records().enumerate() {
        if n >= PUT_ITEMS_MAX {
            return Err(ImportError::TooManyRows);
        }
        let record = record?;
        let line = record.position().map_or(0, csv::Position::line);
        let refused = |why| ImportError::Row { line, why };
        let cell = |at: Option<usize>| at.and_then(|at| record.get(at)).unwrap_or_default();
        let name = cell(columns.thread).trim();
        let comment = comment_of(cell(columns.author), cell(columns.state), cell(columns.tags), cell(Some(columns.text)));
        let comment = comment.map_err(refused)?;
        if let Some(known) = named.get(name) {
            match known.and_then(|at| threads.get_mut(at)) {
                Some(t) => t.comments.push(comment),
                None => skipped.comments += 1,
            }
            continue;
        }
        let place = match cell(columns.on).trim() {
            "" | "time" => Some(Some(place_of(clock, cell(Some(columns.start)), cell(columns.end)).map_err(refused)?)),
            "project" => Some(None),
            _ => None,
        };
        let at = place.is_some().then_some(threads.len());
        if let Some(place) = place {
            threads.push(CsvThread { place, comments: vec![comment] });
        } else {
            skipped.threads += 1;
            skipped.comments += 1;
        }
        if !name.is_empty() {
            named.insert(name.to_owned(), at);
        }
    }
    Ok((threads, skipped))
}

fn comment_of(author: &str, state: &str, tags: &str, text: &str) -> Result<CsvComment, RowError> {
    let author = unguarded(author);
    if author.len() > ACTOR_NAME_BYTES_MAX {
        return Err(RowError::AuthorTooLong);
    }
    let text = unguarded(text);
    if text.len() > TEXT_BYTES_MAX {
        return Err(RowError::TextTooLong);
    }
    let state = match state.trim() {
        "" | "open" => None,
        "resolved" => Some(ThreadState::Resolved),
        "reopened" => Some(ThreadState::Reopened),
        _ => return Err(RowError::State),
    };
    let tags = tags_of_cell(unguarded(tags));
    if tags.len() > TAGS_MAX || tags.iter().any(|t| t.len() > TAG_BYTES_MAX) {
        return Err(RowError::Tags);
    }
    Ok(CsvComment {
        author: (!author.is_empty()).then(|| author.to_owned()),
        comment: CommentOwned { text: text.to_owned(), tags, state },
    })
}

/// The tags of a cell: split at each `;` not behind a `\`, trimmed, empty ones dropped.
fn tags_of_cell(cell: &str) -> Vec<String> {
    let mut tags = vec![String::new()];
    let mut chars = cell.chars();
    while let Some(c) = chars.next() {
        let c = match c {
            ';' => {
                tags.push(String::new());
                continue;
            }
            '\\' => chars.next().unwrap_or('\\'),
            c => c,
        };
        tags.last_mut().expect("starts with one tag").push(c);
    }
    tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).map(str::to_owned).collect()
}

/// `cell` without the mark an export puts before what a spreadsheet would take for a formula.
fn unguarded(cell: &str) -> &str {
    match cell.strip_prefix(QUOTE) {
        Some(rest) if rest.starts_with(FORMULA_STARTS) => rest,
        _ => cell,
    }
}

fn place_of(clock: &Clock, start: &str, end: &str) -> Result<Place, RowError> {
    let (start, end) = (start.trim(), end.trim());
    if start.is_empty() {
        return Err(RowError::NoStart);
    }
    let start = time::parse_seconds(clock, start).ok_or(RowError::Time)?;
    if end.is_empty() {
        return Ok(Place::At(start));
    }
    let end: Tick = time::parse_seconds(clock, end).ok_or(RowError::Time)?;
    if end == start {
        return Ok(Place::At(start));
    }
    TickSpan::new(start, end).map(Place::Span).ok_or(RowError::EndBeforeStart)
}

/// The threads of the CSV `bytes` ([read_csv]) put as new threads of `store` by `actor`, anchored on `clock`, all by
/// one entry. Each comment keeps the author the CSV names as its credit.
///
/// # Errors
///
/// [ImportError]; nothing is put.
pub fn import_csv(store: &Store, actor: Actor, clock: &Clock, bytes: &[u8]) -> Result<Imported, ImportError> {
    let (threads, skipped) = read_csv(bytes, clock)?;
    let comments = threads.iter().map(|t| t.comments.len()).sum();
    let mut imported = Imported { entry: None, threads: threads.len(), comments, skipped };
    if threads.is_empty() {
        return Ok(imported);
    }
    let made = store.call_made_as(actor, |_, next| call(&threads, clock, next));
    imported.entry = Some(made.map_err(|e| match e {
        CallMadeError::Maker(e) => ImportError::Encode(e),
        CallMadeError::Store(e) => ImportError::Store(e),
    })?);
    Ok(imported)
}

/// The call that puts `threads` as the entry `next`.
fn call(threads: &[CsvThread], clock: &Clock, next: EntryRef) -> Result<CallOwned, IntentError> {
    assert_eq!(next.track(), EntryTrack::Project, "user items are put on the project track");
    let mut items = Vec::new();
    for thread in threads {
        let mut root = None;
        for c in &thread.comments {
            let id = next.item_id(items.len()).expect("read_csv holds a CSV to the rows one entry puts");
            let anchor = thread.place.filter(|_| root.is_none());
            let anchor = anchor.map(|place| AnchorOwned { clock: clock.key(), place, on: OnOwned::Time, run: None });
            let item = UserItemOwned {
                id,
                anchors: anchor.into_iter().collect(),
                parent: root,
                payload: typed("Comment", &c.comment)?,
                based_on: None,
                attachments: Vec::new(),
            };
            items.push(NewItemOwned { item, credit: c.author.clone() });
            root = root.or(Some(id));
        }
    }
    Ok(CallOwned::PutItems(PutItemsOwned { items }))
}
