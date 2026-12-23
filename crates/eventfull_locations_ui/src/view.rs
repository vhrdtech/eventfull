//! The widget: a rail of locations and the projects of the one picked, intents out.

use egui::{Align, Layout, ProgressBar, ScrollArea, Ui, vec2};
use eventfull_locations::{LocationId, LocationState, Offline};
use exact_units::Bytes;
use ve_theme::{ActionButton, ConfirmButton, Tone, UiExt as _};

use crate::model::{LocationRow, LocationsModel, MoveEnded, MoveRow, ProjectRow};
use crate::{Intent, text, why};

/// The width of the rail of locations in [`LocationsView::show`], in points.
pub const RAIL_WIDTH: f32 = 260.0;

/// The height of a free space or progress bar, in points.
const BAR_HEIGHT: f32 = 6.0;

/// The widget over a [`LocationsModel`], intents out.
///
/// It draws each location online or why not, its free space and its projects, a move with its progress and a cancel
/// that asks first. It returns what the person asked for as an [`Intent`] and never acts; it keeps only which
/// location is picked.
#[derive(Debug, Clone, Default)]
pub struct LocationsView {
    picked: Option<LocationId>,
}

impl LocationsView {
    /// A view with the base picked.
    pub fn new() -> Self {
        Self::default()
    }

    /// The location picked, while `model` holds it; else the base.
    pub fn picked(&self, model: &LocationsModel) -> Option<LocationId> {
        let held = self.picked.filter(|id| model.location(*id).is_some());
        held.or_else(|| model.locations.first().map(|l| l.state.location.id))
    }

    /// Picks the location `id`, as a click on it in the rail does.
    pub fn pick(&mut self, id: LocationId) {
        self.picked = Some(id);
    }

    /// The rail ([`LocationsView::rail`]) on the left, [`RAIL_WIDTH`] wide, and the projects of the location picked
    /// ([`LocationsView::projects`]) beside it, each scrolling on its own.
    pub fn show(&mut self, ui: &mut Ui, model: &LocationsModel) -> Option<Intent> {
        let mut intent = None;
        ui.horizontal_top(|ui| {
            let size = vec2(RAIL_WIDTH, ui.available_height());
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                ui.set_width(RAIL_WIDTH);
                ScrollArea::vertical().id_salt("locations rail").show(ui, |ui| intent = self.rail(ui, model));
            });
            ui.separator();
            ui.vertical(|ui| {
                ScrollArea::vertical().id_salt("locations projects").show(ui, |ui| {
                    intent = self.projects(ui, model).or(intent.take());
                });
            });
        });
        intent
    }

    /// Each location with its state, free space and what its projects take; a click on a name picks it. Add at the
    /// end.
    pub fn rail(&mut self, ui: &mut Ui, model: &LocationsModel) -> Option<Intent> {
        let picked = self.picked(model);
        for row in &model.locations {
            let id = row.state.location.id;
            ui.push_id(id, |ui| {
                if card(ui, row, model.free_min, picked == Some(id)) {
                    self.picked = Some(id);
                }
            });
        }
        ui.add_space(ui.spacing().item_spacing.y);
        let add = ActionButton::new("Add location…", "Makes an empty folder, on any drive, a location: it writes the marker there")
            .disabled_because(why::add_off(model));
        ui.add(add).clicked().then_some(Intent::Add)
    }

    /// The location picked: its state, its actions and its projects, each with its move.
    pub fn projects(&mut self, ui: &mut Ui, model: &LocationsModel) -> Option<Intent> {
        let Some(row) = self.picked(model).and_then(|id| model.location(id)) else {
            ui.muted_label("No location: the app has none to show.");
            return None;
        };
        let id = row.state.location.id;
        ui.push_id(("projects of", id), |ui| {
            let mut intent = header(ui, row);
            if let Err(why) = &row.state.online
                && row.projects.is_empty()
            {
                ui.muted_label(format!("Its projects show while it is online. {}.", sentence(&why.to_string())));
            } else if row.projects.is_empty() {
                ui.muted_label("No projects here.");
            }
            for project in &row.projects {
                ui.separator();
                ui.push_id(&project.path, |ui| {
                    intent = project_row(ui, model, row, project).or(intent.take());
                });
            }
            intent
        })
        .inner
    }
}

/// A location in the rail, `free_min` the free space it keeps; true when its name was clicked.
fn card(ui: &mut Ui, row: &LocationRow, free_min: Bytes<u64>, picked: bool) -> bool {
    let state = &row.state;
    egui::Frame::group(ui.style())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let clicked = ui
                .horizontal_wrapped(|ui| {
                    let name = ui
                        .selectable_label(picked, &state.location.name)
                        .on_hover_text(format!("{}: click to see its projects", state.location.root.display()));
                    badges(ui, state);
                    name.clicked()
                })
                .inner;
            match &state.online {
                Ok(()) => space(ui, state, free_min),
                Err(why) => {
                    ui.muted_label(sentence(&why.to_string()));
                }
            }
            ui.muted_label(format!("Projects: {}, {}", row.projects.len(), text::size(row.projects_size())));
            if state.new_projects {
                ui.muted_label("New projects go here.");
            }
            clicked
        })
        .inner
}

/// The badges of a location: online or offline with why, and the base.
fn badges(ui: &mut Ui, state: &LocationState) {
    let (text, tone, meaning) = presence(&state.online);
    ui.badge(text, tone, meaning);
    if state.base {
        ui.badge("base", Tone::Neutral, "The app's own folder: it is never removed or forgotten");
    }
}

/// A location's state as a badge's text, tone and what it means.
fn presence(online: &Result<(), Offline>) -> (&'static str, Tone, String) {
    match online {
        Ok(()) => ("online", Tone::Good, "Its marker is there: its projects open and move".to_owned()),
        Err(why @ Offline::NoMarker) => ("offline", Tone::Off, sentence(&why.to_string())),
        Err(why @ Offline::Unreadable(_)) => ("offline", Tone::Crit, sentence(&why.to_string())),
        Err(why) => ("offline", Tone::Warn, sentence(&why.to_string())),
    }
}

/// A location's free space: a bar of the drive filled with what is taken, with the free space and the drive's size;
/// in the warning tone below `free_min`.
fn space(ui: &mut Ui, state: &LocationState, free_min: Bytes<u64>) {
    match (state.free, state.capacity) {
        (Some(free), Some(capacity)) if capacity.get() > 0 => {
            let taken = capacity.get().saturating_sub(free.get());
            #[expect(clippy::cast_precision_loss, reason = "a bar's fill")]
            let fill = taken as f64 / capacity.get() as f64;
            #[expect(clippy::cast_possible_truncation, reason = "a fraction of 0 to 1")]
            let fill = fill as f32;
            let label = format!("{} free of {}", text::size_of(free, capacity), text::size(capacity));
            let tone = if free < free_min { Tone::Warn } else { Tone::Accent };
            bar(ui, fill, tone).on_hover_text("The drive's size, filled with what is taken; free is what this user may still write");
            ui.label(label);
        }
        (Some(free), _) => {
            ui.label(format!("{} free", text::size(free)));
        }
        (None, _) => {
            ui.muted_label("Its free space does not read.");
        }
    }
}

/// A slim bar filled to `fill` (0 to 1) in `tone`; its numbers go in a label beside it, legible on any fill.
fn bar(ui: &mut Ui, fill: f32, tone: Tone) -> egui::Response {
    let color = tone.color(&ui.tokens());
    ui.add(ProgressBar::new(fill).fill(color).desired_height(BAR_HEIGHT))
}

/// The picked location's name, folder, state and actions.
fn header(ui: &mut Ui, row: &LocationRow) -> Option<Intent> {
    let state = &row.state;
    let id = state.location.id;
    let name = &state.location.name;
    ui.horizontal_wrapped(|ui| {
        ui.strong(name);
        badges(ui, state);
    });
    ui.muted_label(state.location.root.display().to_string());
    let mut intent = None;
    ui.horizontal_wrapped(|ui| {
        let send = ActionButton::new("Send new projects here", "New projects go to this location while it is online and has room")
            .disabled_because(why::new_projects_off(row));
        if ui.add(send).clicked() {
            intent = Some(Intent::NewProjects { location: id });
        }
        let remove = ConfirmButton::new(("remove", id), "Remove…", "Deletes its marker: it is a location on no PC any more")
            .question(format!("Remove {name}? Its marker is deleted; its folder stays."))
            .confirm("Remove location", "Deletes its marker; its folder stays")
            .disabled_because(why::remove_off(row))
            .show(ui);
        if remove.confirmed {
            intent = Some(Intent::Remove { location: id });
        }
        let forget = ConfirmButton::new(("forget", id), "Forget…", "Drops it from this PC's list until its drive comes back")
            .question(format!("Forget {name} on this PC? It shows again when its drive is plugged in."))
            .confirm("Forget location", "Drops it from this PC's list; its drive keeps its marker")
            .disabled_because(why::forget_off(row))
            .show(ui);
        if forget.confirmed {
            intent = Some(Intent::Forget { location: id });
        }
    });
    intent
}

/// A project: its name, size and age, then its move: the menu that starts one, or its progress and cancel.
fn project_row(ui: &mut Ui, model: &LocationsModel, from: &LocationRow, project: &ProjectRow) -> Option<Intent> {
    let mut intent = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(&project.name).on_hover_text(project.path.display().to_string());
        match project.size {
            Some(size) => ui.weak(text::size(size).to_string()),
            None => ui.weak("size unknown").on_hover_text("The app has not measured it"),
        };
        if let Some(changed) = project.changed {
            ui.weak(text::ago(changed, model.now)).on_hover_text("When it last changed");
        }
        if project.moving.is_none() {
            intent = move_menu(ui, model, from, project);
        }
    });
    if let Some(moving) = &project.moving {
        ui.indent("move", |ui| intent = progress(ui, model, from, project, moving));
    } else if let Some(ended) = &project.ended {
        ui.indent("ended", |ui| self::ended(ui, model, ended));
    }
    intent
}

/// The menu that moves `project` to another location, each target off with why where it cannot take it.
fn move_menu(ui: &mut Ui, model: &LocationsModel, from: &LocationRow, project: &ProjectRow) -> Option<Intent> {
    let label = format!("Move {}…", project.name);
    if let Some(why) = why::move_off(model, from, project) {
        ui.add(ActionButton::new(label, "Moves the project to another location").disabled_because(Some(why)));
        return None;
    }
    let mut intent = None;
    let menu = ui.menu_button(label, |ui| {
        for to in &model.locations {
            let target = &to.state.location;
            let tooltip = format!("Moves the whole project to {}; the move can be cancelled", target.root.display());
            let item = ActionButton::new(format!("To {}", target.name), tooltip).disabled_because(why::move_to_off(from, project, to));
            if ui.add(item).clicked() {
                intent = Some(Intent::Move {
                    from: from.state.location.id,
                    path: project.path.clone(),
                    to: target.id,
                });
                ui.close();
            }
        }
    });
    menu.response.on_hover_text("Moves the project to another location");
    intent
}

/// A running move: where to, its step and bytes, and its cancel, which asks first.
fn progress(ui: &mut Ui, model: &LocationsModel, from: &LocationRow, project: &ProjectRow, moving: &MoveRow) -> Option<Intent> {
    let to = model.name_of(moving.to);
    ui.label(format!("Moving to {to}"));
    let step = moving.step.as_deref().unwrap_or("waiting to start");
    let fill = if moving.total.get() == 0 {
        0.0
    } else {
        #[expect(clippy::cast_precision_loss, reason = "a bar's fill")]
        let fill = moving.done.get().min(moving.total.get()) as f64 / moving.total.get() as f64;
        fill
    };
    #[expect(clippy::cast_possible_truncation, reason = "a fraction of 0 to 1")]
    let fill = fill as f32;
    let label = format!("{step}: {} of {}", text::size_of(moving.done, moving.total), text::size(moving.total));
    bar(ui, fill, Tone::Accent);
    ui.label(label);
    let placed = (!moving.cancellable).then_some("Its copy is placed: the move finishes by itself");
    let cancel = ConfirmButton::new("cancel move", "Cancel move…", "Stops the move, after asking; the project stays where it is")
        .question(format!("Stop the move to {to}? The project stays where it is and its partial copy is removed."))
        .confirm("Stop move", "Stops the move and removes the partial copy")
        .disabled_because(placed)
        .show(ui);
    cancel
        .confirmed
        .then(|| Intent::CancelMove { from: from.state.location.id, path: project.path.clone() })
}

/// How the last move of a project ended, where it did not finish.
fn ended(ui: &mut Ui, model: &LocationsModel, ended: &MoveEnded) {
    match ended {
        MoveEnded::Failed { to, why } => {
            let crit = ui.tokens().colors.crit;
            ui.colored_label(crit, format!("The move to {} failed: {why}", model.name_of(*to)));
        }
        MoveEnded::Cancelled { to } => {
            ui.muted_label(format!("The move to {} was cancelled; the project stayed.", model.name_of(*to)));
        }
    }
}

/// `text` with its first letter upper case.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}
