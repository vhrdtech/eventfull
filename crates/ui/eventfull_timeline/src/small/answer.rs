//! What a small lane answers its host.

use egui::Response;
use eventfull_time::Tick;

use super::Chosen;

/// What a small lane shows and what was done to it in this frame.
#[derive(Debug, Clone)]
pub struct SmallLaneAnswer {
    /// egui's answer for the whole lane.
    pub response: Response,
    /// Part of the lane is drawn from summaries, the times of its items on another PC and not here yet (TL-378).
    pub coarse: bool,
    /// What is under the pointer; none while it is elsewhere.
    pub pointer: Option<LanePoint>,
    /// The newest value it shows; none before the first.
    pub newest: Option<LanePoint>,
    /// The lowest and highest of the values it shows; none where it shows none.
    pub extremes: Option<Extremes>,
    /// How it stands.
    pub state: LaneState,
    /// What became of its [filter](super::SmallLane::filter): its count of matches, or why it takes none; None without one.
    pub filter: Option<eventfull_view::filter::FilterState>,
    /// What a person chose: by its buttons, its menu, a click or a key.
    pub chosen: Option<Chosen>,
}

/// A time on a small lane and the value there.
#[derive(Debug, Clone, PartialEq)]
pub struct LanePoint {
    /// The time on the clock of the lane's reader.
    pub tick: Tick,
    /// The value in the lane's unit; none in a gap and for an item that is no number.
    pub value: Option<f64>,
    /// The value with its unit as the lane writes it, `0.482 A`, or its [name](super::SmallLane::words); in a gap why none is there.
    pub text: String,
}

/// The lowest and highest of the values a lane shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Extremes {
    /// The lowest, in the lane's unit.
    pub lowest: f64,
    /// The highest, in the lane's unit.
    pub highest: f64,
    /// Both with their unit as the lane writes them, `0.12 to 0.48 A`, or by their [names](super::SmallLane::words); once where
    /// both read the same, `69.0 mA`.
    pub text: String,
}

/// How a small lane stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneState {
    /// Its track has no value yet, or the store has no such track.
    Waiting,
    /// It shows values up to now, or up to where its writer last said it is, a moment ago.
    Live,
    /// Its newest value is old: a gap goes on since, or nobody said for a while that it still holds.
    Quiet,
    /// The items have no field of the path asked for.
    NoField,
    /// The field is no number, so it has no graph.
    NotANumber,
    /// The host refused it, in the host's words.
    Refused(String),
    /// The track did not read, with the reason.
    Failed(String),
}
