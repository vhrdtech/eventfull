//! How a track's chunks pack: the bytes of each part beside those of the plain numbers, and what everything else in
//! the file takes.

use std::collections::BTreeMap;

use eventfull_core::TrackId;
use eventfull_store::{GridIndex, Tracks};
use ww_tape::Codec;
use ww_tape::chunk::ColumnKind;

use super::file::{FileFold, Owner, SummaryLevel, Taken};

/// A part of a track's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// A column of its chunks.
    Column(ColumnKind),
    /// The column of the relation of this name; empty where the definition names none.
    Relation(String),
    /// What its chunks hold beside their columns: heads, padding and checksums.
    Around,
    /// The blocks of a summary level.
    Level(SummaryLevel),
}

/// A part of a track's bytes as stored in one codec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRow {
    /// Which part.
    pub part: Part,
    /// How it is packed; none for what is no column.
    pub codec: Option<Codec>,
    /// Its bytes in the file.
    pub stored: u64,
    /// The bytes of the plain numbers; None where the file doesn't say.
    pub plain: Option<u64>,
}

impl PackRow {
    /// How many times smaller than the plain numbers it is stored.
    pub fn times_smaller(&self) -> Option<f64> {
        #[expect(clippy::cast_precision_loss, reason = "a ratio shown to two digits")]
        self.plain.filter(|_| self.stored > 0).map(|p| p as f64 / self.stored as f64)
    }
}

/// What one owner takes of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerRow {
    /// Whose bytes.
    pub owner: Owner,
    /// The track's name, for another track of the project's.
    pub name: Option<String>,
    /// Its blocks and bytes.
    pub taken: Taken,
}

/// The parts of the chunks and summaries `file` has walked, the largest column first, then what is no column.
/// `relations` are the names of the definition's relations, `cells_plain` the plain bytes of a grid's cells.
pub(super) fn rows(file: &FileFold, relations: &[String], cells_plain: Option<u64>) -> Vec<PackRow> {
    let sample_codecs = file.columns().iter().filter(|c| c.kind == ColumnKind::Samples).count();
    let mut rows: Vec<PackRow> = file
        .columns()
        .iter()
        .map(|c| PackRow {
            part: match c.kind {
                ColumnKind::Relation => Part::Relation(relations.get(usize::from(c.relation)).cloned().unwrap_or_default()),
                kind => Part::Column(kind),
            },
            codec: Some(c.codec),
            stored: c.stored,
            // a grid's cells are counted over all its chunks: with one codec alone they are that codec's
            plain: c.plain.or(cells_plain.filter(|_| c.kind == ColumnKind::Samples && sample_codecs == 1)),
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.stored));
    let other = |part, stored| PackRow { part, codec: None, stored, plain: None };
    rows.extend((file.around() > 0).then(|| other(Part::Around, file.around())));
    rows.extend(file.levels().iter().map(|l| other(Part::Level(l.level), l.bytes)));
    rows
}

/// The bytes the cells of `index`'s written chunks take as plain numbers.
pub(super) fn cells_plain(index: &GridIndex) -> Option<u64> {
    let shape = index.shape();
    let cell = u64::from(shape.shape.element.container_bits()).checked_mul(shape.lanes as u64)? / 8;
    let mut sum = 0u64;
    for (tile, c) in index.cell_chunks() {
        sum = sum.checked_add(c.count.checked_mul(shape.layout.tile_cells(&tile)?)?)?;
    }
    sum.checked_mul(cell)
}

/// What everything takes of a file: the track first, then other tracks from the largest, then what is no track's.
pub(super) fn owners(taken: &BTreeMap<Owner, Taken>, tracks: &Tracks) -> Vec<OwnerRow> {
    let name = |id: TrackId| tracks.parts(id).next().map(|f| f.display.clone());
    let mut rows: Vec<OwnerRow> = taken
        .iter()
        .map(|(owner, taken)| OwnerRow {
            owner: *owner,
            name: if let Owner::Track(id) = owner { name(*id) } else { None },
            taken: *taken,
        })
        .collect();
    let group = |o: Owner| match o {
        Owner::Chunks => 0,
        Owner::Summaries => 1,
        Owner::OtherRuns => 2,
        Owner::Track(_) => 3,
        _ => 4,
    };
    rows.sort_by_key(|r| (group(r.owner), std::cmp::Reverse(r.taken.bytes)));
    rows
}
