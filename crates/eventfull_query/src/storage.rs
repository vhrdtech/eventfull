//! What a track's bytes are used for.

use std::sync::atomic::AtomicBool;

use eventfull_store::{LAYOUT_BUCKETS_MAX, LAYOUT_SPANS_MAX, LaneTrack, LayoutFold, SpanKind, SpanOwner, StoreError};
use eventfull_view::inspect::storage::{Owner, Part, StorageAsk, StorageReader, codec_name};
use serde::{Deserialize, Serialize};
use ww_tape::chunk::ColumnKind;

use crate::error::QueryError;
use crate::names::{RunName, TrackName};
use crate::source::{Tape, View};
use crate::text;

/// The most rows of each list.
const LISTED_MAX: usize = 200;

/// Which track's bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageArgs {
    /// The track.
    pub track: String,
    /// The run; the newest one shown without it.
    pub run: Option<String>,
    /// All the runs the track is shown from.
    pub every_run: bool,
}

/// The answer to the question `storage`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StorageAnswer {
    /// The track.
    pub track: TrackName,
    /// The run the bytes are of.
    pub run: RunName,
    /// Whether the track has a file of its own.
    pub own_file: bool,
    /// Bytes of the file or files it is in, other tracks' included.
    pub file_bytes: u64,
    /// The track's own bytes.
    pub bytes: u64,
    /// Its blocks of items.
    pub chunks: u64,
    /// What its bytes are: its columns and summary levels, the largest first.
    pub parts: Vec<PartRow>,
    /// What the file's bytes are used for.
    pub owners: Vec<OwnerRow>,
    /// Damage met, a sentence each.
    pub damage: Vec<String>,
}

/// A kind of a track's bytes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PartRow {
    /// What it is: a column, a summary level.
    pub part: String,
    /// How it is packed; none for what is not.
    pub codec: Option<String>,
    /// Bytes as stored.
    pub bytes: u64,
    /// Bytes as plain values; none where that is not known.
    pub plain: Option<u64>,
    /// How many times smaller packing makes it.
    pub times_smaller: Option<f64>,
}

/// A use of a file's bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerRow {
    /// Whose they are.
    pub owner: String,
    /// Blocks.
    pub blocks: u64,
    /// Bytes.
    pub bytes: u64,
}

pub(crate) fn answer(view: &View<'_>, args: &StorageArgs) -> Result<StorageAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let p = match view {
        View::Tape(t) => return of_tape(t, chosen.name),
        View::Project(p) => p,
    };
    let lane = p.facts(chosen.id).map_or_else(|| LaneTrack::of(chosen.id), eventfull_store::TrackFacts::lane);
    let run = chosen.asked.or_else(|| p.store.layers(chosen.id).last().map(|l| l.run)).unwrap_or(chosen.run);
    let ask = StorageAsk { lane, run, every_run: args.every_run };
    let read = StorageReader::new(p.store).read(p.store, &p.tracks, ask, &AtomicBool::new(false))?;
    let s = read.ok_or_else(|| QueryError::Nothing("the bytes were not read to the end".to_owned()))?;
    let own = |o: &&eventfull_view::inspect::storage::OwnerRow| matches!(o.owner, Owner::Chunks | Owner::Summaries);
    Ok(StorageAnswer {
        run: p.runs.of(s.run),
        own_file: s.own_file,
        file_bytes: s.file.bytes,
        bytes: s.owners.iter().filter(own).map(|o| o.taken.bytes).sum(),
        chunks: s.file.chunk_count,
        parts: s
            .parts
            .iter()
            .take(LISTED_MAX)
            .map(|r| PartRow {
                part: text::name(&r.part.to_string()),
                codec: r.codec.map(codec_name),
                bytes: r.stored,
                plain: r.plain,
                times_smaller: r.times_smaller(),
            })
            .collect(),
        owners: s
            .owners
            .iter()
            .take(LISTED_MAX)
            .map(|o| OwnerRow {
                owner: text::name(&o.text(&chosen.name.name)),
                blocks: o.taken.blocks,
                bytes: o.taken.bytes,
            })
            .collect(),
        damage: s.damage.iter().take(LISTED_MAX).map(|d| text::line(d)).collect(),
        track: chosen.name,
    })
}

fn of_tape(tape: &Tape<'_>, track: TrackName) -> Result<StorageAnswer, QueryError> {
    let mut fold = LayoutFold::new(LAYOUT_BUCKETS_MAX);
    while !tape.chain.fold_layout(&mut fold, LAYOUT_SPANS_MAX)? {}
    let mut out = StorageAnswer {
        track,
        run: tape.runs.of(tape.run),
        own_file: true,
        file_bytes: fold.bytes(),
        bytes: 0,
        chunks: 0,
        parts: Vec::new(),
        owners: Vec::new(),
        damage: tape
            .chain
            .damage()
            .into_iter()
            .take(LISTED_MAX)
            .map(|d| StoreError::Damaged(d).to_string())
            .collect(),
    };
    let mut around = 0;
    for (owner, kind, part) in fold.parts() {
        let own = matches!(owner, SpanOwner::Track { id, .. } if id == tape.track);
        let name = match owner {
            _ if own => out.track.name.clone(),
            SpanOwner::Track { id, .. } => crate::names::track_id(id),
            SpanOwner::Definitions => "definitions and types".to_owned(),
            SpanOwner::State | SpanOwner::Records => "records".to_owned(),
            SpanOwner::Index | SpanOwner::Piece => "index".to_owned(),
            SpanOwner::Unknown => "damaged".to_owned(),
        };
        match out.owners.iter_mut().find(|o| o.owner == name) {
            Some(o) => (o.blocks, o.bytes) = (o.blocks + part.blocks, o.bytes + part.bytes),
            None => out.owners.push(OwnerRow { owner: name, blocks: part.blocks, bytes: part.bytes }),
        }
        if !own {
            continue;
        }
        out.bytes += part.bytes;
        let plain = |part: String, codec, bytes| PartRow { part, codec, bytes, plain: None, times_smaller: None };
        match kind {
            SpanKind::Chunk => {
                out.chunks += part.blocks;
                around += part.bytes.saturating_sub(part.columns.iter().map(|c| c.bytes).sum());
                out.parts.extend(part.columns.iter().map(|c| {
                    let what = if c.kind == ColumnKind::Relation {
                        Part::Relation(String::new())
                    } else {
                        Part::Column(c.kind)
                    };
                    plain(what.to_string(), Some(codec_name(c.codec)), c.bytes)
                }));
            }
            SpanKind::Overview(level) => out.parts.push(plain(format!("overview level {level}"), None, part.bytes)),
            SpanKind::Summary(level) => out.parts.push(plain(format!("summary level {level}"), None, part.bytes)),
            _ => around += part.bytes,
        }
    }
    if around > 0 {
        out.parts.push(PartRow {
            part: Part::Around.to_string(),
            codec: None,
            bytes: around,
            plain: None,
            times_smaller: None,
        });
    }
    out.parts.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    out.parts.truncate(LISTED_MAX);
    out.owners.truncate(LISTED_MAX);
    Ok(out)
}
