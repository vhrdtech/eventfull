//! Why an action cannot run now, in words: each control that is off says it.

use eventfull_locations::{LOCATIONS_MAX, Offline, Refusal};

use crate::model::{LocationRow, LocationsModel, ProjectRow};
use crate::text;

/// Why no move of `project` in `from` can start now; none where one can.
pub(crate) fn move_off(model: &LocationsModel, from: &LocationRow, project: &ProjectRow) -> Option<String> {
    if let Some(held) = &project.held {
        return Some(held.clone());
    }
    if let Err(why) = &from.state.online {
        return Some(offline(&from.state.location.name, why));
    }
    if model.locations.len() < 2 {
        return Some("there is one location: add another first".to_owned());
    }
    None
}

/// Why `project`, in `from`, cannot move to `to`; none where it can.
pub(crate) fn move_to_off(from: &LocationRow, project: &ProjectRow, to: &LocationRow) -> Option<String> {
    let name = &to.state.location.name;
    if to.state.location.id == from.state.location.id {
        return Some("it lies here".to_owned());
    }
    if let Err(why) = &to.state.online {
        return Some(offline(name, why));
    }
    match (to.state.free, project.size) {
        (Some(free), Some(size)) if free < size => Some(format!(
            "`{name}` has {} free and the project takes {}: free some space there",
            text::bytes(free),
            text::bytes(size)
        )),
        _ => None,
    }
}

/// Why `location` cannot be removed now; none where it can.
pub(crate) fn remove_off(location: &LocationRow) -> Option<String> {
    let name = location.state.location.name.clone();
    if location.state.base {
        return Some(Refusal::Base.to_string());
    }
    if let Err(why) = &location.state.online {
        return Some(format!("{}; plug its drive in to remove its marker", offline(&name, why)));
    }
    if location.state.new_projects {
        return Some(Refusal::NewProjects { name }.to_string());
    }
    if !location.projects.is_empty() {
        return Some(Refusal::HoldsFiles { name }.to_string());
    }
    None
}

/// Why `location` cannot be forgotten now; none where it can.
pub(crate) fn forget_off(location: &LocationRow) -> Option<String> {
    let name = location.state.location.name.clone();
    if location.state.base {
        return Some(Refusal::Base.to_string());
    }
    if location.state.online.is_ok() {
        return Some(Refusal::Online { name }.to_string());
    }
    None
}

/// Why new projects cannot be sent to `location` now; none where they can.
pub(crate) fn new_projects_off(location: &LocationRow) -> Option<String> {
    let name = &location.state.location.name;
    if location.state.new_projects {
        return Some(format!("new projects go to `{name}` already"));
    }
    if let Err(why) = &location.state.online {
        return Some(offline(name, why));
    }
    None
}

/// Why no location can be added now; none where one can.
pub(crate) fn add_off(model: &LocationsModel) -> Option<String> {
    if let Some(why) = &model.add_off {
        return Some(why.clone());
    }
    // beside the base
    (model.locations.len() > LOCATIONS_MAX).then(|| Refusal::TooMany { max: LOCATIONS_MAX }.to_string())
}

/// `name` is offline and why.
pub(crate) fn offline(name: &str, why: &Offline) -> String {
    format!("`{name}` is offline: {why}")
}
