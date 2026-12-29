//! What the authors' kits of all contracts share (MOD-14).
//!
//! - [About] is what a module says about itself, and [Level] answers with it for any contract.
//! - [Group] is a group of settings.
//! - [Jobs] are the works that run side by side.
//! - [Talk] runs a work written as one async function, whose waits are the calls of the host.
//! - [Desk] is the end of the app that a work over rows has.
//! - [Numbers] gathers the rows that come in, and [share] says how much of a work is done.
//! - [Item] is a type whose values are items of a track, [items!] makes one of it, [When] says where an item lies.
//! - [failed], [unfit], [too_large] and [own_fault] are the errors of steps, readers and charts.
#![forbid(unsafe_code)]

mod about;
mod desk;
mod group;
mod item;
mod job_error;
mod jobs;
mod rows;
mod talk;

pub use about::{About, Describes, Level};
pub use desk::{Desk, Question, Reply};
pub use group::{Group, Refused, describe, read, value};
#[doc(hidden)]
pub use item::type_name;
pub use item::{Item, ItemType, When};
pub use job_error::{Answer, Result, answer, failed, own_fault, too_large, unfit};
pub use jobs::{JOBS_MAX, Jobs};
pub use rows::{Numbers, share};
pub use talk::{Line, Talk, Turn, Work};
