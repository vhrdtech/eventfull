//! The maps from the clocks of a view's lanes to the view's clock (TL-23): routes of the store's clock graph, kept
//! while the graph and the view's clock stay the same.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{ClockGraph, RouteRefused};
use eventfull_time::{ClockKey, ClockMap};

/// Each lane clock's route to the view's clock, found once per clock graph and view clock.
#[derive(Debug, Default)]
pub(crate) struct Routes {
    /// The graph the routes were found in.
    graph: Option<Arc<ClockGraph>>,
    /// The view's clock they reach.
    to: Option<ClockKey>,
    /// The route from each clock asked for, or why there is none; by the run too where the run gives maps of its own.
    maps: BTreeMap<(Option<RunId>, ClockKey), Result<Arc<ClockMap>, RouteRefused>>,
}

impl Routes {
    /// The map from `from` to `to` in `graph` for the data of `run`; None from `to` itself, which needs none. Routes
    /// found in another graph or to another clock are dropped first.
    pub(crate) fn get(
        &mut self,
        graph: &Arc<ClockGraph>,
        run: RunId,
        from: ClockKey,
        to: ClockKey,
    ) -> Result<Option<&Arc<ClockMap>>, RouteRefused> {
        if self.to != Some(to) || !self.graph.as_ref().is_some_and(|g| Arc::ptr_eq(g, graph)) {
            self.graph = Some(Arc::clone(graph));
            self.to = Some(to);
            self.maps.clear();
        }
        if from == to {
            return Ok(None);
        }
        let key = (graph.has_own_maps(run).then_some(run), from);
        let route = self.maps.entry(key).or_insert_with(|| graph.route_for(run, from, to).map(|r| Arc::new(r.map)));
        route.as_ref().map(Some).map_err(|e| *e)
    }
}
