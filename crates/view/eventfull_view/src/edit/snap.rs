//! Snapping a drag to the edges of items near it.

use eventfull_time::Tick;

/// Points within which a drag snaps to an edge.
pub const SNAP_PX: f64 = 6.0;

/// Edges a drag may snap to this frame: the starts and ends of the items drawn, each where it is along the axis.
///
/// The widget fills it from the marks of its event lanes and the user items it draws, a bounded number per lane, so a
/// snap costs no read of the store.
#[derive(Debug, Clone, Default)]
pub struct Snap {
    edges: Vec<(f64, Tick)>,
}

impl Snap {
    /// Forgets every edge, keeping the room.
    pub fn clear(&mut self) {
        self.edges.clear();
    }

    /// An edge at `tick`, drawn at `along`.
    pub fn add(&mut self, along: f64, tick: Tick) {
        self.edges.push((along, tick));
    }

    /// How many edges it holds.
    pub fn len(&self) -> usize {
        self.edges.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// The edge nearest `along` within `within_px`, its place along and its tick; the earlier tick of two as near.
    pub fn nearest(&self, along: f64, within_px: f64) -> Option<(f64, Tick)> {
        self.edges
            .iter()
            .filter(|(a, _)| (a - along).abs() <= within_px)
            .min_by(|(a, t), (b, u)| (a - along).abs().total_cmp(&(b - along).abs()).then(t.cmp(u)))
            .copied()
    }
}
