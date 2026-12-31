//! The menu entries a module offers, as an app shows them.

use std::fmt;

use eventfull_module_api::{Element, EntryOwned, FitsOwned, PlaceOwned, RunsOwned, ShapeOwned};

/// A menu entry of a module, and whether the person can choose it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MenuEntry<'s> {
    /// The entry as the module wrote it, places of a newer kind included.
    pub entry: &'s EntryOwned,
    /// Its places of the kinds this version knows. A list of tracks may still hold a kind it does not know: no track fits
    /// that one, and it never makes the list an empty one, which fits every track.
    pub places: Vec<&'s PlaceOwned>,
    /// Why it is off. `None`: the app may show it.
    pub off: Option<EntryOff>,
}

/// Why a menu entry is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EntryOff {
    /// Every place of it is of a kind newer than the app.
    NewerPlaces,
    /// What it runs is of a kind newer than the app.
    NewerRuns,
    /// It opens a panel, and no app shows panels of modules yet.
    NoPanels,
    /// It calls the module, and the app has no host for calls ([AppRuns::calls]).
    NoCalls,
}

impl fmt::Display for EntryOff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NewerPlaces => "the places of this entry are newer than the app: update the app",
            Self::NewerRuns => "what this entry does is newer than the app: update the app",
            Self::NoPanels => "panels of modules are not available yet",
            Self::NoCalls => "this app can't call modules from a menu",
        })
    }
}

impl std::error::Error for EntryOff {}

/// What an app can do for a menu entry, beside the works and commands every app has. The default is nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct AppRuns {
    /// It calls modules, through `eventfull_call_host`.
    pub calls: bool,
}

impl AppRuns {
    /// An app that calls modules.
    #[must_use]
    pub const fn with_calls(self) -> Self {
        Self { calls: true }
    }
}

/// The menu entries of a module for an app that has what `app` says, in the module's order.
///
/// `shape` was read by [Shape::read](eventfull_module_api::Shape::read), as that of a [ModuleFile](crate::ModuleFile) was.
///
/// What only the app knows is not checked: whether it has the command an entry names and takes the arguments, and whether
/// the contract's list has the work or the call. The effect a module states for a call is its own word: an app never permits
/// anything because of it.
pub fn menu_entries(shape: &ShapeOwned, app: AppRuns) -> impl Iterator<Item = MenuEntry<'_>> {
    shape.entries.iter().map(move |entry| {
        let places: Vec<_> = entry.places.iter().filter(|place| is_known(place)).collect();
        let off = match &entry.runs {
            RunsOwned::Newer(_) => Some(EntryOff::NewerRuns),
            _ if places.is_empty() => Some(EntryOff::NewerPlaces),
            RunsOwned::Panel { .. } => Some(EntryOff::NoPanels),
            RunsOwned::Call { .. } if !app.calls => Some(EntryOff::NoCalls),
            RunsOwned::Work { .. } | RunsOwned::Host { .. } | RunsOwned::Call { .. } => None,
        };
        MenuEntry { entry, places, off }
    })
}

/// Whether this version can tell what the place is for. One that names only tracks of newer kinds is not known.
fn is_known(place: &PlaceOwned) -> bool {
    match place {
        PlaceOwned::Newer(_) => false,
        PlaceOwned::Lane { fits } | PlaceOwned::Selection { fits } => fits.is_empty() || fits.iter().any(is_known_track),
        PlaceOwned::Modules | PlaceOwned::Table { .. } | PlaceOwned::Device { .. } => true,
    }
}

fn is_known_track(fits: &FitsOwned) -> bool {
    match fits {
        FitsOwned::Newer(_) => false,
        FitsOwned::Series { elements } => elements.is_empty() || elements.iter().any(|element| !matches!(element, Element::Newer(_))),
        FitsOwned::Events { .. } => true,
    }
}
