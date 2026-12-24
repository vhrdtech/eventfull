//! The submenu of every lane's menu that brings a hidden lane back (TRK-25).

use egui::Ui;
use egui::containers::menu::SubMenu;
use eventfull_view::LayoutOwned;
use ve_theme::menu::{LinkButton, Picture};

use super::hidden::Hidden;

/// The button, with `picture`, whose submenu lists the `hidden` lanes: a click on one shows it again in `layout`.
pub(super) fn show(ui: &mut Ui, picture: Picture, hidden: &[Hidden], layout: &mut LayoutOwned) {
    let button = LinkButton::new(format!("Hidden: {}", hidden.len()))
        .picture(picture)
        .tooltip("The lanes left out: hidden by you, or by the program that recorded them. A click on one shows it again.")
        .disabled_because(hidden.is_empty().then_some("No lane is hidden."));
    let resp = ui.add(button);
    if hidden.is_empty() {
        return;
    }
    SubMenu::new().show(ui, &resp, |ui| {
        for Hidden { lane, name, .. } in hidden {
            if ui.button(name).on_hover_text("Shows this lane again, where it stood.").clicked() {
                lane.show(layout);
                ui.close();
            }
        }
    });
}
