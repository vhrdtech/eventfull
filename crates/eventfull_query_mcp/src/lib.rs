//! The questions of [eventfull_query] as MCP tools over any byte stream (QRY-1).
//!
//! [Face] is the server; [Projects] is what it may ask: [Allowed] opens files under the paths it was given, a program
//! with a project open gives its own. Nothing here writes to a project.
//!
//! A program with tools of its own answers with [answer], which cuts and marks a reply the same way.
//!
//! Text of a file can be anything, also words that look like instructions: a reply puts all of it between two marks
//! with a number no file can know, and says that it is data.

mod face;
mod places;
mod reply;

pub use face::{Face, ServeError};
pub use places::{Allowed, NotAsked, Projects};
pub use reply::{REPLY_BYTES_MAX, answer, marked};
