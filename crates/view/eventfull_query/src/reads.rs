//! What an opening of a project reads, by step, and what the blocks read hold.
//!
//! No [Question](crate::Question): a store that is open has read its files already. The project is opened anew here.

use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU64, NonZeroUsize};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::layout::parse_stream_file;
use eventfull_store::{
    BytePlace, BytesRead, Catalogue, ChainReader, Follow, LAYOUT_SPANS_MAX, LayoutSpan, NotedFiles, OpenFiles, PieceFiles, ReadMode,
    SpanKind, SpanOwner, Store, StoreOptions, Tracks,
};
use serde::Serialize;

use crate::error::QueryError;
use crate::names::{RunName, RunNames, track_name};
use crate::source::read_options;
use crate::text;

/// Files kept open while the blocks read are looked at.
const FILES_OPEN: NonZeroUsize = NonZeroUsize::new(1).expect("one is not zero");

/// What each step of an opening reads.
///
/// Counted are bytes no step before has read, and the blocks of the disk or link that hold them. Bytes that this process
/// holds from an opening before are not read again: a count is true for the first opening of a process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadsAnswer {
    /// Bytes of a block.
    pub block_bytes: u64,
    /// The run the last step opens; none in a project without runs.
    pub run: Option<RunName>,
    /// The steps, in the order they are done.
    pub steps: Vec<ReadStep>,
    /// What the blocks hold: for each step its rows, those with the most blocks first.
    pub rows: Vec<ReadRow>,
}

/// A step of an opening.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadStep {
    /// `open` the project, `catalogue` its tracks, open one `run` with its tracks.
    pub step: &'static str,
    /// Blocks first read by it.
    pub blocks: u64,
    /// Those of the project file.
    pub project_blocks: u64,
    /// The files beside the project file of which it read blocks first.
    pub other_files: u64,
    /// Bytes first read by it.
    pub bytes: u64,
}

/// What a step read of one kind of bytes in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadRow {
    /// The step.
    pub step: &'static str,
    /// The file's name.
    pub file: String,
    /// The run a stream file is of; none for the project file.
    pub run: Option<RunName>,
    /// The piece of the file, from 1; none for bytes of no piece.
    pub piece: Option<u64>,
    /// Whose bytes: a track's name, `definitions`, `state`, `entries and logs`, `index`, `piece` or `unknown`.
    pub owner: String,
    /// What they are: `chunk`, `overview`, `summary`, `records`, `index`, `piece head`, `piece end`, `other` or `no block`.
    pub kind: &'static str,
    /// Blocks first read that hold such bytes. A block that holds several kinds counts in the row of each.
    pub blocks: u64,
    /// Bytes first read of them.
    pub bytes: u64,
}

/// What a step read first, by file.
struct Step {
    name: &'static str,
    new: BytesRead,
}

/// Opens the project at `path` to read, lists its tracks and opens a run, and says what each step read.
///
/// Blocks are of `block` bytes. The run is `run` by the first digits of its id, without it the one begun last.
/// `program` is the name of the program asking.
///
/// Then looks at the blocks read to say what they hold; `tell` hears of each file how many bytes of how many were
/// passed.
///
/// # Errors
///
/// The project does not open, or has no run named `run`.
pub fn reads_of_opening(
    path: &Path,
    run: Option<&str>,
    block: NonZeroU64,
    program: &str,
    tell: &mut dyn FnMut(&Path, u64, u64),
) -> Result<ReadsAnswer, QueryError> {
    if path.is_dir() {
        return Err(QueryError::Nothing(
            "reads are counted of a project in one file, not of a folder of pieces".to_owned(),
        ));
    }
    let files = Arc::new(NotedFiles::default());
    let options = StoreOptions { files: Arc::clone(&files) as Arc<_>, ..read_options(program) };
    let refused = |source| QueryError::Open { path: path.to_owned(), source: Box::new(source) };
    let store = Store::open_read(path, options, Follow::OnRefresh).map_err(refused)?;
    let opened = files.read();
    let mut catalogue = Catalogue::new();
    catalogue.refresh(&store, &[])?;
    let listed = files.read();

    let closed: Vec<RunId> = store.snapshot()?.closed.iter().copied().collect();
    let names = RunNames::new(closed.clone());
    let chosen = if let Some(typed) = run {
        Some(names.find(typed)?)
    } else {
        let state = store.project().state();
        let began = |r: &RunId| state.runs.get(r).filter(|s| !s.removed).map(|s| s.began);
        closed.iter().copied().filter(|r| began(r).is_some()).max_by_key(began)
    };
    let before = files.read();
    if let Some(run) = chosen {
        store.read_run(run)?;
    }
    let steps = [
        Step { name: "open", new: opened.clone() },
        Step { name: "catalogue", new: without(&listed, &opened) },
        Step { name: "run", new: without(&files.read(), &before) },
    ];

    let mut rows = Vec::new();
    for (file, all) in files.read() {
        rows.extend(rows_of(&file, &all, &steps, block, catalogue.tracks(), &names, tell)?);
    }
    let place = |step: &str| steps.iter().position(|s| s.name == step);
    rows.sort_by(|a, b| (place(a.step), b.blocks, b.bytes, &a.file, a.piece).cmp(&(place(b.step), a.blocks, a.bytes, &b.file, b.piece)));
    let mut seen = BTreeSet::new();
    Ok(ReadsAnswer {
        block_bytes: block.get(),
        run: chosen.map(|r| names.of(r)),
        steps: steps.iter().map(|s| s.summed(path, block, &mut seen)).collect(),
        rows,
    })
}

impl Step {
    /// Its figures; the blocks in `seen` were read before it, and its own join them.
    fn summed<'a>(&'a self, project: &Path, block: NonZeroU64, seen: &mut BTreeSet<(&'a Path, u64)>) -> ReadStep {
        let mut out = ReadStep {
            step: self.name,
            blocks: 0,
            project_blocks: 0,
            other_files: 0,
            bytes: 0,
        };
        for (file, stretches) in &self.new {
            let new = stretches.iter().flat_map(|s| blocks_of(s, block)).filter(|b| seen.insert((file, *b))).count() as u64;
            out.blocks += new;
            if file == project {
                out.project_blocks += new;
            } else {
                out.other_files += u64::from(new > 0);
            }
            out.bytes += stretches.iter().map(|s| s.end - s.start).sum::<u64>();
        }
        out
    }
}

/// The blocks that hold the bytes `stretch`, which has at least one.
fn blocks_of(stretch: &Range<u64>, block: NonZeroU64) -> std::ops::RangeInclusive<u64> {
    stretch.start / block..=stretch.end.saturating_sub(1) / block
}

/// The bytes of `all` that are not in `before`.
fn without(all: &BytesRead, before: &BytesRead) -> BytesRead {
    let mut out = BytesRead::new();
    for (file, stretches) in all {
        let held = before.get(file).map_or(&[][..], Vec::as_slice);
        let mut left = Vec::new();
        for s in stretches {
            let mut from = s.start;
            for h in within(held, s) {
                if from < h.start {
                    left.push(from..h.start);
                }
                from = from.max(h.end);
            }
            if from < s.end {
                left.push(from..s.end);
            }
        }
        if !left.is_empty() {
            out.insert(file.clone(), left);
        }
    }
    out
}

/// The parts of `stretches`, ascending and apart, that lie in `of`.
fn within<'a>(stretches: &'a [Range<u64>], of: &Range<u64>) -> impl Iterator<Item = Range<u64>> + use<'a> {
    let Range { start, end } = *of;
    let first = stretches.partition_point(|s| s.end <= start);
    let rest = stretches.get(first..).unwrap_or_default();
    rest.iter().take_while(move |s| s.start < end).map(move |s| s.start.max(start)..s.end.min(end))
}

/// A row by its step, its piece and what its bytes are.
type Key = (usize, Option<usize>, Owner, &'static str);

/// Whose bytes a row counts: a track by its id alone, whatever run or piece they are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Track(TrackId),
    Other(&'static str),
}

/// What `steps` read of `file`, of which `all` was read.
fn rows_of(
    file: &Path,
    all: &[Range<u64>],
    steps: &[Step],
    block: NonZeroU64,
    tracks: &Tracks,
    names: &RunNames,
    tell: &mut dyn FnMut(&Path, u64, u64),
) -> Result<Vec<ReadRow>, QueryError> {
    let chain = ChainReader::open(PieceFiles::new(vec![file.to_owned()], OpenFiles::new(FILES_OPEN)), ReadMode::Prefix)?;
    let read: Vec<&[Range<u64>]> = steps.iter().map(|s| s.new.get(file).map_or(&[][..], Vec::as_slice)).collect();
    let mut found: BTreeMap<Key, (BTreeSet<u64>, u64)> = BTreeMap::new();
    walk(&chain, file, all, tell, |span| {
        let (owner, kind) = said(span);
        for (step, stretches) in read.iter().enumerate() {
            for part in within(stretches, &(span.at.offset..span.end())) {
                let (blocks, bytes) = found.entry((step, span.piece, owner, kind)).or_default();
                blocks.extend(blocks_of(&part, block));
                *bytes += part.end - part.start;
            }
        }
    })?;
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let run = parse_stream_file(&name).map(|(run, _)| names.of(run));
    let row = |((step, piece, owner, kind), (blocks, bytes)): (Key, (BTreeSet<u64>, u64))| {
        Some(ReadRow {
            step: steps.get(step)?.name,
            file: text::name(&name),
            run: run.clone(),
            piece: piece.map(|p| p as u64 + 1),
            owner: match owner {
                Owner::Track(id) => track_name(id, tracks.parts(id).next().map_or("", |f| &f.display)).name,
                Owner::Other(what) => what.to_owned(),
            },
            kind,
            blocks: blocks.len() as u64,
            bytes,
        })
    };
    Ok(found.into_iter().filter_map(row).collect())
}

/// Gives `each` the spans of the pieces of `chain`, the file `file`, that hold bytes of `all`, up to the last such byte
/// of each piece. A piece nothing was read of is passed over: a long file is not walked for its last piece.
fn walk(
    chain: &ChainReader<PieceFiles>,
    file: &Path,
    all: &[Range<u64>],
    tell: &mut dyn FnMut(&Path, u64, u64),
    mut each: impl FnMut(&LayoutSpan),
) -> Result<(), QueryError> {
    let starts: Vec<u64> = chain.pieces().numbered().filter_map(|(i, _)| chain.piece_info(i)).map(|p| p.start).collect();
    let end = all.last().map_or(0, |s| s.end);
    for (i, start) in starts.iter().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(u64::MAX);
        let Some(last) = within(all, &(*start..next)).last() else {
            continue;
        };
        let mut at = Some(BytePlace { source: 0, offset: *start });
        while let Some(from) = at.filter(|a| a.offset < last.end) {
            tell(file, from.offset, end);
            let list = chain.layout_spans(from, LAYOUT_SPANS_MAX)?;
            list.spans.iter().filter(|s| s.at.offset < last.end).for_each(&mut each);
            at = list.next;
        }
    }
    Ok(())
}

/// Whose bytes `span` holds, and what they are.
fn said(span: &LayoutSpan) -> (Owner, &'static str) {
    let owner = match span.owner {
        SpanOwner::Track { id, .. } => Owner::Track(id),
        SpanOwner::Definitions => Owner::Other("definitions"),
        SpanOwner::State => Owner::Other("state"),
        SpanOwner::Records => Owner::Other("entries and logs"),
        SpanOwner::Index => Owner::Other("index"),
        SpanOwner::Piece => Owner::Other("piece"),
        SpanOwner::Unknown => Owner::Other("unknown"),
    };
    let kind = match span.kind {
        SpanKind::Chunk => "chunk",
        SpanKind::Overview(_) => "overview",
        SpanKind::Summary(_) => "summary",
        SpanKind::Records => "records",
        SpanKind::Index => "index",
        SpanKind::PieceHead => "piece head",
        SpanKind::PieceEnd => "piece end",
        SpanKind::Other(_) => "other",
        SpanKind::Blank | SpanKind::Unfinished | SpanKind::Damaged => "no block",
    };
    (owner, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(stretches: &[Range<u64>]) -> BytesRead {
        BytesRead::from([("a".into(), stretches.to_vec())])
    }

    #[test]
    fn what_was_read_before_is_cut_out() {
        let all = read(&[0..100, 200..300, 400..500]);
        let before = read(&[0..10, 50..60, 200..300, 450..500]);
        assert_eq!(without(&all, &before), read(&[10..50, 60..100, 400..450]));
        assert_eq!(without(&all, &all), BytesRead::new());
        assert_eq!(without(&all, &BytesRead::new()), all);
    }
}
