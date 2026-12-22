//! The lanes left out, by a person or a producer's hint, and the submenu of every lane's menu that brings one back
//! (TRK-25).

use egui::Ui;
use egui::containers::menu::SubMenu;
use eventfull_store::Tracks;
use eventfull_view::LayoutOwned;
use ve_theme::menu::{LinkButton, Picture};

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

/// The button, with `picture`, whose submenu lists the `hidden` lanes: a click on one shows it again in `layout`.
pub(super) fn show(ui: &mut Ui, picture: Picture, hidden: &[(LaneId, String)], layout: &mut LayoutOwned) {
    let button = LinkButton::new(format!("Hidden: {}", hidden.len()))
        .picture(picture)
        .tooltip("The lanes left out: hidden by you, or by the program that recorded them. A click on one shows it again.")
        .disabled_because(hidden.is_empty().then_some("No lane is hidden."));
    let resp = ui.add(button);
    if hidden.is_empty() {
        return;
    }
    SubMenu::new().show(ui, &resp, |ui| {
        for (lane, name) in hidden {
            if ui.button(name).on_hover_text("Shows this lane again, where it stood.").clicked() {
                lane.show(layout);
                ui.close();
            }
        }
    });
}
