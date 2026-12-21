//! The lanes left out, by a person or a producer's hint, and the submenu of every lane's menu that brings one back
//! (TRK-25).

use egui::{Button, Ui};
use eventfull_store::Tracks;
use eventfull_view::LayoutOwned;

use super::lane_id::LaneId;

/// The hidden lanes, each with its name: the tracks' lanes `layout` hides or a producer's hint does, by name, then the
/// `views` it hides, of those the host registered by id and name.
pub(super) fn hidden<'a>(tracks: &Tracks, views: impl Iterator<Item = (&'a str, &'a str)>, layout: &LayoutOwned) -> Vec<(LaneId, String)> {
    let of_tracks = tracks.facts().filter(|facts| layout.hides(facts.lane(), &facts.hints));
    let mut out: Vec<_> = of_tracks.map(|facts| (LaneId::Track(facts.lane()), facts.display.clone())).collect();
    out.sort_by(|(_, a), (_, b)| a.cmp(b));
    let of_views = views.filter(|(id, _)| layout.view(id).is_some_and(|view| view.hidden));
    out.extend(of_views.map(|(id, name)| (LaneId::from(id), name.to_owned())));
    out
}

/// The submenu listing the `hidden` lanes: a click on one shows it again in `layout`.
pub(super) fn show(ui: &mut Ui, hidden: &[(LaneId, String)], layout: &mut LayoutOwned) {
    if hidden.is_empty() {
        ui.add_enabled(false, Button::new("Show hidden lane")).on_disabled_hover_text("No lane is hidden.");
        return;
    }
    ui.menu_button("Show hidden lane", |ui| {
        for (lane, name) in hidden {
            if ui.button(name).on_hover_text("Shows this lane again, where it stood.").clicked() {
                lane.show(layout);
                ui.close();
            }
        }
    })
    .response
    .on_hover_text("The lanes left out: hidden by you, or by the program that recorded them.");
}
