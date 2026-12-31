//! The host of modules: programs of others that serve an app a contract, such as an export format or a machine.
//!
//! A module is somebody else's code, so everything it says is checked and nothing runs that the person did not allow.
//! The steps, each with a type that only the step before gives:
//!
//! 1. [find] lists the programs in the module folders with their [ModuleFile], read from the shape file beside each.
//!    Nothing is started.
//! 2. [AllowList::standing] says whether the person allowed these very bytes, and [Grants] what they may use.
//! 3. [start] asks that itself, [confines](Confinement) the module and connects the contract's client.
//! 4. [Running::call] puts a time limit on each call. [Running::end] ends the module with everything it started.
//!
//! [over] takes a process of the app's own program instead, which the app started and confined itself. It is never for a
//! module of others.
//!
//! [menu_entries] gives the entries a module offers for the app's menus, each with why it is off.
//!
//! [GroupModel] merges the settings of a group over their layers, by the model the module gives.
//!
//! A browser starts no process: there only the shapes, the allow list and the settings are built.
#![forbid(unsafe_code)]

mod allow;
#[cfg(not(target_family = "wasm"))]
mod confine;
#[cfg(not(target_family = "wasm"))]
mod end;
mod entries;
#[cfg(not(target_family = "wasm"))]
pub mod feed;
mod find;
#[cfg(not(target_family = "wasm"))]
mod folder;
mod grants;
mod groups;
mod layers;
#[cfg(target_os = "linux")]
mod leftover;
#[cfg(not(target_family = "wasm"))]
mod link;
mod model;
#[cfg(not(target_family = "wasm"))]
mod own;
#[cfg(not(target_family = "wasm"))]
mod reports;
mod shape_file;
#[cfg(unix)]
mod size;
#[cfg(not(target_family = "wasm"))]
mod start;
#[cfg(not(target_family = "wasm"))]
mod timer;

pub use allow::{AllowList, AllowListError, KeptList, MissingGrants, Standing, VoidEntry};
#[cfg(windows)]
pub use confine::windows::{Contained, ContainedCommand, ContainedJob, Container};
#[cfg(not(target_family = "wasm"))]
pub use confine::{ConfineError, Confined, Confinement, MemoryRoom, OpenPart, Relay, closes_files, confine_self, relay_main, stays_open};
#[cfg(not(target_family = "wasm"))]
pub use end::{EndReason, Ended, LongCallError, Running, SAID_MAX};
pub use entries::{AppRuns, EntryOff, MenuEntry, menu_entries};
pub use find::{Found, ModuleFolder, Place, find};
#[cfg(not(target_family = "wasm"))]
pub use folder::clear_work;
pub use grants::{Grant, Grants, PersonsAct};
pub use layers::{Dropped, GroupTexts, GroupTextsError, Layer, LayerError, LayerText, Merged, Source};
#[cfg(not(target_family = "wasm"))]
pub use link::client_config;
pub use model::{GroupModel, ModelError};
#[cfg(not(target_family = "wasm"))]
pub use own::{OwnEnd, OwnProcess, over};
#[cfg(not(target_family = "wasm"))]
pub use reports::ShownReport;
pub use shape_file::{ModuleFile, ModuleFileError, ModuleHash, path_text, read_module};
#[cfg(unix)]
pub use size::grows_past;
#[cfg(not(target_family = "wasm"))]
pub use start::{ClientError, LinkError, ModuleClient, StartError, Started, Starter, start};
#[cfg(not(target_family = "wasm"))]
pub use timer::TokioTimer;
