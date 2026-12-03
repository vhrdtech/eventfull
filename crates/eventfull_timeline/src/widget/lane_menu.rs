//! A lane's menu, opened by a secondary click on its name: the lane's own settings of the layout.
//!
//! Where an events lane draws an item alone (TL-142): where it shows, a packet at its presentation time, or at its
//! start, the packets in decode order. A lane whose items show at their start has the choice disabled, saying why.

use egui::Ui;
use eventfull_core::TrackId;
use eventfull_store::{TrackFacts, TrackShape};
use eventfull_view::LayoutOwned;
use eventfull_view::events::ItemTime;

/// What the menu knows of a lane besides its track: whether its items may show elsewhere than their start, as last
/// laid out; None before its first layout or for a lane that is not an events lane.
pub(super) type Moves = Option<bool>;

/// The menu of `track`'s lane, its choices written into `layout`.
pub(super) fn show(ui: &mut Ui, (track, facts): (TrackId, Option<&TrackFacts>), moves: Moves, layout: &mut LayoutOwned) {
    let why = match (facts.map(|f| f.kind), moves) {
        (Some(TrackShape::Events { .. }), Some(true)) => None,
        (Some(TrackShape::Events { .. }), Some(false)) => Some("Its items show at their start: their decoder gives no other time."),
        (Some(TrackShape::Events { .. }), None) => Some("Not laid out yet: shown once the lane is drawn."),
        (Some(TrackShape::Series { .. }), _) => Some("A series lane draws samples at their ticks."),
        (None, _) => Some("The track is not in the catalogue."),
    };
    let time = layout.lane(track).map_or(ItemTime::Shown, |d| d.time);
    ui.label("Items drawn at");
    let mut chosen = time;
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, ItemTime::Shown, "presentation time")
            .on_hover_text("Where each item shows: a packet at its frame's presentation time, its keyframe's key on it.");
        ui.radio_value(&mut chosen, ItemTime::Start, "decode order")
            .on_hover_text("At each item's start: packets at their decode time, in the order they decode.");
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != time {
        layout.lane_mut(track).time = chosen;
        ui.close();
    }
}
