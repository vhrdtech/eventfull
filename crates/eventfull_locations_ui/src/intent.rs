//! What a person asked for in the widget: the app turns each into its own command.

use std::path::PathBuf;

use eventfull_locations::LocationId;

/// What a person asked for in the widget this frame. The widget never acts: the app turns an intent into its own
/// command, the same one an agent reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// Move a project to another location.
    Move {
        /// The location it lies in.
        from: LocationId,
        /// Its path relative to that location's folder.
        path: PathBuf,
        /// The location to move it to.
        to: LocationId,
    },
    /// Stop a running move, after the person confirmed: the project stays where it was.
    CancelMove {
        /// The location the project lies in.
        from: LocationId,
        /// Its path relative to that location's folder.
        path: PathBuf,
    },
    /// Make a folder a location: the app asks for the folder.
    Add,
    /// Remove a location's marker, after the person confirmed: it is a location on no PC any more.
    Remove {
        /// The location.
        location: LocationId,
    },
    /// Forget an offline location on this PC, after the person confirmed: it shows again when its drive comes back.
    Forget {
        /// The location.
        location: LocationId,
    },
    /// Send new projects to a location.
    NewProjects {
        /// The location.
        location: LocationId,
    },
}
