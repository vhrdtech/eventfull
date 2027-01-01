//! The fields of an events track's items, counted.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_field::{Field, Reading};
use eventfull_follow::{EventsInput, LateInput};
use eventfull_store::{ChainReader, EventReads, JoinedReads, Late, PieceSources, StoreError};

use crate::columns::Stat;
use crate::counter::{Error, Open, SPREADS_MAX, Tally};
use crate::detail::{Items, Quiet};
use crate::spread::Spread;

/// Items of one piece at most.
const ITEMS_MAX: u64 = 1 << 14;
/// Bytes of payloads after which a piece ends.
const BYTES_MAX: usize = 4 << 20;

/// Items whose times one piece looks at again at most.
const QUIET_MAX: u64 = 1 << 18;

/// What a piece of late items did.
pub(crate) struct LatePiece {
    pub counted: u64,
    pub left: u64,
    /// Whether nothing is left to do with what is there now
    pub is_whole: bool,
}

/// Counts each of `fields` of an item's `payload`.
fn count_fields(fields: &[Field], payload: &[u8], spreads: &mut [Spread], columns: &mut [Stat]) {
    for ((field, spread), column) in fields.iter().zip(spreads).zip(columns) {
        match field.read(payload) {
            Reading::Number(x) => {
                spread.add(x);
                if x.is_finite() {
                    column.add(x, 1);
                }
            }
            Reading::Absent => spread.add_absent(1),
            Reading::Unread => spread.add_unread(1),
        }
    }
}

/// An events track's fields being counted.
pub(crate) struct Fields {
    track: TrackId,
    fields: Vec<Field>,
    items: Items,
    /// The late items; None before the first look at them
    late: Option<LateInput>,
    /// Late items said as not read
    late_lost: u64,
    has_late: bool,
    quiet: Quiet,
}

impl core::fmt::Debug for Fields {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Fields")
            .field("track", &self.track)
            .field("fields", &self.fields.len())
            .finish_non_exhaustive()
    }
}

impl Fields {
    pub fn new<P: PieceSources>(
        reader: &ChainReader<P>,
        track: TrackId,
        paths: Vec<String>,
        resolve: ww_self::signature::Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let input = EventsInput::of(reader, track)?;
        if paths.len() > SPREADS_MAX {
            return Err(Error::TooMany { asked: paths.len() });
        }
        let bundles = &reader.described().bundles;
        let field = |path: String| Field::new(&input.def, bundles, &path, resolve).map_err(|why| Error::Field { path, why });
        Ok(Self {
            track,
            items: Items::new(paths.len()),
            late: None,
            late_lost: 0,
            has_late: false,
            quiet: Quiet::default(),
            fields: paths.into_iter().map(field).collect::<Result<_, _>>()?,
        })
    }

    pub fn detail(&self) -> &Items {
        &self.items
    }

    /// Count the next items; the end of those to count.
    pub fn read_piece<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, open: Open, tally: &mut Tally<'_>) -> Result<u64, Error> {
        let reads = reader.event_reads(self.track)?;
        let held = match open {
            Open::Leave => reads.open_first(),
            Open::Count => reads.end_ordinal(),
        };
        let before = *tally.at;
        tally.skip_dropped(reads.first_ordinal().unwrap_or(held).min(held));
        let to_hole = tally.skip_holes(&reads.dropped_between(), held);
        if *tally.at > before {
            self.items.pass(0);
        }
        let end = to_hole.min(tally.at.saturating_add(ITEMS_MAX));
        let mut bytes = 0;
        while *tally.at < end && bytes < BYTES_MAX {
            let from = *tally.at;
            let damage = self.read_items(&reads, end, &mut bytes, tally)?;
            if damage.is_none() && *tally.at > from {
                continue;
            }
            // nothing handed out and no damage named: nothing more is read of the piece
            let damage = damage.unwrap_or(from..end);
            // the items between the last one handed out and the damage are read by themselves
            let from = *tally.at;
            if from < damage.start {
                self.read_items(&reads, damage.start.min(end), &mut bytes, tally)?;
                if *tally.at > from {
                    continue;
                }
            }
            let past = damage.end.max(from + 1).min(end);
            self.pass_unread(past - from, tally);
        }
        Ok(held)
    }

    /// Count some of the late items of `run` that `late` gives, once its own that `reader` holds are counted: how many it
    /// counted and how many are left. With `open` closed the quiet between all items is counted anew after them.
    pub fn read_late<P: PieceSources + Sync>(
        &mut self,
        (reader, run): (&ChainReader<P>, RunId),
        late: Option<&Arc<Late>>,
        open: Open,
        tally: &mut Tally<'_>,
    ) -> Result<LatePiece, Error> {
        let own = || Ok::<_, StoreError>(JoinedReads::new(run, reader.event_reads(self.track)?, None));
        let input = self.late.get_or_insert_with(|| LateInput::after((run, self.track)));
        let (fields, items) = (&self.fields, &mut self.items);
        let mut counted = 0;
        let left = input.take::<Error>(late.cloned(), own()?, ITEMS_MAX, |_, item| {
            counted += 1;
            count_fields(fields, &item.payload, tally.spreads, items.add_late(item.start, item.end));
            Ok(())
        })?;
        self.has_late |= counted > 0;
        // bytes of a closed run still on their way are said as not read: nothing tells when they are here
        let on_way = late.map_or(0, |l| l.unread());
        let is_read = left == 0 || (counted == 0 && left <= on_way);
        let lost = input.left() + if is_read && open == Open::Count { on_way } else { 0 };
        tally.unread(lost.saturating_sub(self.late_lost));
        self.items.lose(lost.saturating_sub(self.late_lost));
        self.late_lost = self.late_lost.max(lost);
        if !is_read || open == Open::Leave || !self.has_late {
            return Ok(LatePiece { counted, left, is_whole: is_read });
        }
        let reads = JoinedReads::new(run, reader.event_reads(self.track)?, late.cloned());
        let quiet = self.quiet.read_piece(&reads, QUIET_MAX)?;
        let is_whole = quiet.is_some();
        if let Some(quiet) = quiet {
            self.items.quiet = quiet;
            self.has_late = false;
        }
        Ok(LatePiece { counted, left, is_whole })
    }

    /// Pass the next `items` items as not read.
    fn pass_unread(&mut self, items: u64, tally: &mut Tally<'_>) {
        if items > 0 {
            tally.pass_unread(items);
            self.items.pass(items);
        }
    }

    /// Count items up to `end` until enough bytes are read; the ordinals of the damage that stopped it.
    fn read_items(
        &mut self,
        reads: &EventReads<'_>,
        end: u64,
        bytes: &mut usize,
        tally: &mut Tally<'_>,
    ) -> Result<Option<Range<u64>>, Error> {
        for item in reads.iter_items(*tally.at..end) {
            let item = match item {
                Ok(item) => item,
                Err(StoreError::Damaged(d)) => return Ok(Some(d.ordinals.map_or(0..end, |o| o.first..o.past))),
                Err(e) => return Err(e.into()),
            };
            // items no chunk holds any more
            self.pass_unread(item.ordinal.saturating_sub(*tally.at), tally);
            let columns = self.items.add(item.start, item.end);
            count_fields(&self.fields, &item.payload, tally.spreads, columns);
            *tally.at += 1;
            *bytes += item.payload.len();
            if *bytes >= BYTES_MAX {
                break;
            }
        }
        Ok(None)
    }
}
