//! The maps from the clocks of a view's lanes to the view's clock (TL-23): routes of the store's clock graph, kept
//! while the graph and the view's clock stay the same.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::{ClockGraph, RouteRefused};
use eventfull_time::{ClockKey, ClockMap};

/// Each lane clock's route to the view's clock, found once per clock graph and view clock.
#[derive(Debug, Default)]
pub(crate) struct Routes {
    /// The graph the routes were found in.
    graph: Option<Arc<ClockGraph>>,
    /// The view's clock they reach.
    to: Option<ClockKey>,
    /// The route from each clock asked for, or why there is none.
    maps: BTreeMap<ClockKey, Result<Arc<ClockMap>, RouteRefused>>,
}

impl Routes {
    /// The map from `from` to `to` in `graph`; None from `to` itself, which needs none. Routes found in another graph
    /// or to another clock are dropped first.
    pub(crate) fn get(&mut self, graph: &Arc<ClockGraph>, from: ClockKey, to: ClockKey) -> Result<Option<&Arc<ClockMap>>, RouteRefused> {
        if self.to != Some(to) || !self.graph.as_ref().is_some_and(|g| Arc::ptr_eq(g, graph)) {
            self.graph = Some(Arc::clone(graph));
            self.to = Some(to);
            self.maps.clear();
        }
        if from == to {
            return Ok(None);
        }
        let route = self.maps.entry(from).or_insert_with(|| graph.route(from, to).map(|r| Arc::new(r.map)));
        route.as_ref().map(Some).map_err(|e| *e)
    }
}
