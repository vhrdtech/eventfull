//! An open project answering a window.
//!
//! [Answerer] gives the pages of the answer to one ask. [LocalSource] is the source of a window in the same program.

mod answerer;
mod calls;
mod items;
mod known;
mod local;
mod pages;
mod questions;
mod rows;

pub use answerer::{Answerer, Giving};
pub use calls::{CallCame, Calls};
pub use known::Moves;
pub use local::LocalSource;
pub use questions::{QuestionWork, Questions};
