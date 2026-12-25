//! The clocks of a project and the maps between them.

use eventfull_store::ClockNames;
use eventfull_time::{Clock, ClockKey};
use eventfull_view::inspect::time::{ClockFacts, Maps};
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::page::{Rows, page};
use crate::source::View;
use crate::text;

/// Which clocks to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClocksArgs {
    /// The most rows.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// The answer to the question `clocks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClocksAnswer {
    /// The clocks, by key.
    pub clocks: Rows<ClockRow>,
}

/// A clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClockRow {
    /// What it is told apart by, 16 hex digits. Runs may define one key as several clocks: each is a row then.
    pub key: String,
    /// Its name; its key where it has none. With its run where the key alone means the clock of another run.
    pub name: String,
    /// What its tick 0 is.
    pub origin: &'static str,
    /// Its ticks a second.
    pub rate: String,
    /// The length of a tick.
    pub tick: String,
    /// The shortest step it tells apart, where that is more than a tick.
    pub resolution: Option<String>,
    /// Its maps to other clocks.
    pub maps: Vec<MapRow>,
    /// The clocks not in `maps`, in a sentence; empty where all are.
    pub maps_left: String,
    /// What is wrong with its maps, a sentence each.
    pub trouble: Vec<String>,
}

/// A map from a clock to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapRow {
    /// The other clock's name.
    pub to: String,
    /// Its key.
    pub key: String,
    /// The most a time mapped may be off.
    pub error: String,
    /// How much faster the other clock runs.
    pub drift: String,
    /// Who says so, and the clocks it goes over.
    pub source: String,
}

/// A clock's key in hex.
pub(crate) fn key(key: ClockKey) -> String {
    format!("{:016x}", key.0)
}

/// `clock`, which goes by its name in `names`, with `maps`; none where the source knows no maps.
pub(crate) fn row(clock: &Clock, names: &ClockNames, maps: Option<Maps>) -> ClockRow {
    let facts = ClockFacts::of(clock, names);
    let (maps, maps_left, trouble) = maps.map_or_else(Default::default, |m| (m.maps, m.left, m.trouble));
    ClockRow {
        key: key(facts.key),
        name: text::name(&facts.name),
        origin: facts.origin,
        rate: facts.rate,
        tick: facts.tick,
        resolution: facts.resolution,
        maps: maps
            .into_iter()
            .map(|m| MapRow {
                to: text::name(&m.to),
                key: key(m.key),
                error: m.error,
                drift: m.drift,
                source: text::line(&m.source),
            })
            .collect(),
        maps_left: text::line(&maps_left),
        trouble: trouble.iter().map(|t| text::line(t)).collect(),
    }
}

pub(crate) fn answer(view: &View<'_>, args: &ClocksArgs) -> Result<ClocksAnswer, QueryError> {
    let at = (args.limit, args.cursor.as_deref());
    let clocks = match view {
        View::Project(p) => {
            let clocks = p.clocks();
            let all: Vec<&Clock> = clocks.iter().collect();
            let graph = p.tracks.clock_graph();
            page(&all, at, |c| Ok(row(c, clocks.names(), Some(Maps::read(graph, (&clocks, None), c, None)))))?
        }
        View::Tape(t) => {
            let all: Vec<&Clock> = t.described.clocks.values().collect();
            page(&all, at, |c| Ok(row(c, &ClockNames::default(), None)))?
        }
    };
    Ok(ClocksAnswer { clocks })
}
