//! The edges of a track as times.

use eventfull_core::TrackId;
use eventfull_edges::{Direction, EDGE_PATH, edge_type};
use eventfull_field::{Field, Reading};
use eventfull_follow::EventsInput;
use eventfull_store::{ChainReader, JoinedRun, PieceSources};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::Error;
use crate::take::{ItemAt, Place, Seconds, Step};

/// Edges one read takes at most: their items and times take under 100 MB.
pub const EDGES_MAX: usize = 1_000_000;

/// The edges of a track, as a chart of edge timing takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct Edges {
    /// The tick the times count from: the first edge's.
    pub origin: Tick,
    /// The time of each edge from [Self::origin] on, in seconds, in order.
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub times: Vec<f64>,
    /// The item of each edge.
    pub items: Vec<ItemAt>,
    /// Items of the span past [EDGES_MAX], not read.
    pub left: u64,
    /// Items left out because they did not decode, or late ones that do not read, are still on their way or are too many to sort.
    pub unread: u64,
}

/// The fields of an edges track's items.
struct EdgeFields {
    rest: Field,
    rising: Field,
}

impl EdgeFields {
    /// The fields of the items of `def`; None where they are not edges, so an item is at its whole tick.
    fn of<P: PieceSources>(reader: &ChainReader<P>, def: &TrackDefOwned, resolve: Resolve<'_, '_>) -> Result<Option<Self>, Error> {
        let ItemsOwned::ShrinkWrap(ty) = &def.items else { return Ok(None) };
        if ty.path != EDGE_PATH || ty.krate.crate_id != edge_type().krate.crate_id {
            return Ok(None);
        }
        let field = |path: &str| Field::new(def, &reader.described().bundles, path, resolve).map_err(|e| Error::Field(path.to_owned(), e));
        Ok(Some(Self { rest: field("rest")?, rising: field("rising")? }))
    }

    /// The part of a tick of an item and whether it rises; None where it does not decode.
    fn read(&self, payload: &[u8]) -> Option<(f64, bool)> {
        match (self.rest.read(payload), self.rising.read(payload)) {
            (Reading::Number(rest), Reading::Number(rising)) => Some((rest, rising > 0.0)),
            _ => None,
        }
    }
}

/// An edge read.
struct Row {
    start: i64,
    /// The part of a tick after it
    rest: f64,
    item: ItemAt,
}

/// The edges of a track read a step at a time: a view stops between two steps, and goes on as the run grows.
pub struct EdgesRead {
    track: TrackId,
    direction: Direction,
    span: Option<TickSpan>,
    fields: Option<EdgeFields>,
    place: Place,
    rows: Vec<Row>,
    unread: u64,
    /// None before the first step
    seconds: Option<Seconds>,
}

impl EdgesRead {
    /// A read of the edges [read_edges] takes, which has read nothing yet.
    ///
    /// # Errors
    ///
    /// For a track that is no events track, or a direction its items do not tell.
    pub fn new(
        run: &JoinedRun,
        track: TrackId,
        (direction, span): (Direction, Option<TickSpan>),
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let reader = run.run().chain_of(track);
        let input = EventsInput::of(reader, track).map_err(|e| Error::Input(track, e))?;
        let fields = EdgeFields::of(reader, &input.def, resolve)?;
        if fields.is_none() && direction != Direction::Both {
            return Err(Error::NoDirection);
        }
        Ok(Self {
            track,
            direction,
            span,
            fields,
            place: Place::new(run, track),
            rows: Vec::new(),
            unread: 0,
            seconds: None,
        })
    }

    /// Reads the next `items` items that `run`, the same run opened anew, has sealed, the late ones after its own.
    ///
    /// # Errors
    ///
    /// For a track without a time, or the store's.
    pub fn step(&mut self, run: &JoinedRun, items: usize) -> Result<Step, Error> {
        let input = EventsInput::of(run.run().chain_of(self.track), self.track).map_err(|e| Error::Input(self.track, e))?;
        if self.seconds.is_none() {
            self.seconds = Some(Seconds::from(&input.clock, self.track, 0)?);
        }
        let Self { fields, direction, rows, unread, .. } = self;
        let step = self.place.step((run, &input), (self.span, EDGES_MAX), items, |at, item| {
            let read = match fields {
                Some(fields) => fields.read(&item.payload),
                None => Some((0.0, true)),
            };
            match read {
                Some((rest, rising)) if direction.takes(rising) => rows.push(Row { start: item.start, rest, item: at }),
                Some(_) => {}
                None => *unread += 1,
            }
            Ok(())
        })?;
        let sort = |place: &Place, rows: &mut Vec<Row>| {
            rows.sort_by(|a, b| {
                let rest = || a.rest.total_cmp(&b.rest);
                let order = |row: &Row| place.order(row.start, row.item);
                a.start.cmp(&b.start).then_with(rest).then_with(|| order(a).cmp(&order(b)))
            });
        };
        self.place.settle(&mut self.rows, EDGES_MAX, sort, |row| (row.start, row.item));
        Ok(step)
    }

    /// The edges read so far.
    pub fn edges(&self) -> Edges {
        let first = self.rows.first();
        let (origin, rest) = first.map_or((0, 0.0), |row| (row.start, row.rest));
        let seconds = self.seconds.map(|s| s.since(origin));
        Edges {
            origin: Tick(origin),
            times: seconds
                .map(|s| self.rows.iter().map(|row| s.at(row.start, row.rest - rest)).collect())
                .unwrap_or_default(),
            items: self.rows.iter().map(|row| row.item).collect(),
            left: self.place.left(),
            unread: self.unread + self.place.unread(),
        }
    }
}

/// The edges of `direction` of events track `track` that start in `span`, or all, the first [EDGES_MAX] items of them.
///
/// An edges track gives each edge finer than a tick. Of any other track each item's start is an edge, and only
/// [Direction::Both] can be asked for.
///
/// # Errors
///
/// For a track that is no events track or holds no time, a direction its items do not tell, or the store's.
pub fn read_edges(
    run: &JoinedRun,
    track: TrackId,
    (direction, span): (Direction, Option<TickSpan>),
    resolve: Resolve<'_, '_>,
) -> Result<Edges, Error> {
    let mut read = EdgesRead::new(run, track, (direction, span), resolve)?;
    while read.step(run, EDGES_MAX)?.goes_on() {}
    Ok(read.edges())
}
