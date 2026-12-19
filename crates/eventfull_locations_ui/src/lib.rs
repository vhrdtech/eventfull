//! The storage locations widget: an app's drives online or why not, their free space, the projects of each, and a
//! project's move with its progress and a cancel that asks first.
//!
//! The app fills a [`LocationsModel`] each frame from
//! [`Locations::states`](eventfull_locations::Locations::states), its own list of projects and the snapshot of each
//! running move. [`LocationsView`] draws it and returns what the person asked for as an [`Intent`]: move a project,
//! cancel a move, add, remove or forget a location, send new projects to one. The widget never acts: each app turns
//! an intent into its own command, the one an agent reaches too.
//!
//! Every control that cannot run now is drawn off and says why: a move to an offline location or one without room,
//! the removal of a location that holds projects, a cancel after the copy is placed.
//!
//! Its item in `FEATURES.md`: `LOC-4`.

mod intent;
mod model;
mod text;
mod view;
mod why;

pub use crate::intent::Intent;
pub use crate::model::{LocationRow, LocationsModel, MoveEnded, MoveRow, ProjectRow};
pub use crate::view::{LocationsView, RAIL_WIDTH};
