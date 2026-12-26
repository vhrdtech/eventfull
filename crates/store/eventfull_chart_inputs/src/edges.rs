//! The edges of a track as times.

use eventfull_core::TrackId;
use eventfull_edges::{Direction, EDGE_PATH, edge_type};
use eventfull_field::{Field, Reading};
use eventfull_follow::EventsInput;
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::{ItemsOwned, TrackDefOwned};

use crate::Error;
use crate::take::{Place, Seconds, Step, each, next};

/// Edges one read takes at most: 16 MB with their item numbers.
pub const EDGES_MAX: usize = 1_000_000;

/// The edges of a track, as a chart of edge timing takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct Edges {
    /// The tick the times count from: the first edge's.
    pub origin: Tick,
    /// The time of each edge from [Self::origin] on, in seconds, in order.
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub times: Vec<f64>,
    /// The number of each edge's item in the track.
    pub ordinals: Vec<u64>,
    /// Items of the span past [EDGES_MAX], not read.
    pub left: u64,
    /// Items left out because they did not decode.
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

/// The edges of a track read a step at a time: a view stops between two steps, and goes on as the run grows.
pub struct EdgesRead {
    track: TrackId,
    direction: Direction,
    span: Option<TickSpan>,
    fields: Option<EdgeFields>,
    place: Place,
    /// None before the first edge: seconds from it, and its part of a tick
    clock: Option<(Seconds, f64)>,
    edges: Edges,
}

impl EdgesRead {
    /// A read of the edges [read_edges] takes, which has read nothing yet.
    ///
    /// # Errors
    ///
    /// For a track that is no events track, or a direction its items do not tell.
    pub fn new<P: PieceSources>(
        reader: &ChainReader<P>,
        track: TrackId,
        (direction, span): (Direction, Option<TickSpan>),
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let input = EventsInput::of(reader, track).map_err(|e| Error::Input(track, e))?;
        let fields = EdgeFields::of(reader, &input.def, resolve)?;
        if fields.is_none() && direction != Direction::Both {
            return Err(Error::NoDirection);
        }
        let edges = Edges {
            origin: Tick(0),
            times: Vec::new(),
            ordinals: Vec::new(),
            left: 0,
            unread: 0,
        };
        Ok(Self {
            track,
            direction,
            span,
            fields,
            place: Place::default(),
            clock: None,
            edges,
        })
    }

    /// Reads the next `items` items that `reader`, a new one of the same run, has sealed.
    ///
    /// # Errors
    ///
    /// For a track without a time, or the store's.
    pub fn step<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items: usize) -> Result<Step, Error> {
        let input = EventsInput::of(reader, self.track).map_err(|e| Error::Input(self.track, e))?;
        let taken = next(reader, &input, (self.span, EDGES_MAX), (&mut self.place, items))?;
        self.edges.left = self.place.left;
        each(reader, &input, &taken, |item| {
            let read = match &self.fields {
                Some(fields) => fields.read(&item.payload),
                None => Some((0.0, true)),
            };
            let Some((rest, rising)) = read else {
                self.edges.unread += 1;
                return Ok(());
            };
            if !self.direction.takes(rising) {
                return Ok(());
            }
            let (seconds, first) = if let Some(clock) = self.clock {
                clock
            } else {
                self.edges.origin = Tick(item.start);
                *self.clock.insert((Seconds::from(&input.clock, self.track, item.start)?, rest))
            };
            self.edges.times.push(seconds.at(item.start, rest - first));
            self.edges.ordinals.push(item.ordinal);
            Ok(())
        })?;
        Ok(taken.step())
    }

    /// The edges read so far.
    pub fn edges(&self) -> &Edges {
        &self.edges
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
pub fn read_edges<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    track: TrackId,
    (direction, span): (Direction, Option<TickSpan>),
    resolve: Resolve<'_, '_>,
) -> Result<Edges, Error> {
    let mut read = EdgesRead::new(reader, track, (direction, span), resolve)?;
    read.step(reader, EDGES_MAX)?;
    Ok(read.edges)
}
