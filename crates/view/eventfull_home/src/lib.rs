//! An open project answering a window.
//!
//! [Home] answers windows over links, each as far as its [Grant] goes. [Answerer] gives the pages of the answer to one ask. [LocalSource] is the source of a window in the same program.

mod answerer;
mod calls;
mod count;
mod grant;
mod home;
mod items;
mod known;
mod local;
mod pages;
mod peer;
mod questions;
mod rows;

pub use answerer::{Answerer, Giving};
pub use calls::{CallCame, Calls, NotEnded};
pub use grant::{Grant, LanesGranted, RunsGranted, UserGranted};
pub use home::{Full, Grants, Home, HomeLimits, Outgoing, PeerId};
pub use known::Moves;
pub use local::LocalSource;
pub use questions::{QuestionWork, Questions};
