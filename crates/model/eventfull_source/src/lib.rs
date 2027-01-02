//! A project as a window sees it, wherever it lies.
//!
//! A [ViewSource] answers the asks of `eventfull_marks_api`. One over a store of this program and one over a link to
//! another PC behave alike.
//! [FarSource] is the second. [Laid] shows an app's own edits over the answers of either until they have them.

mod answer;
mod collect;
mod far;
mod laid;
pub mod link;
mod news;
mod source;
mod user;

pub use answer::{Answer, Held, LaneHeld};
pub use collect::{Collect, Wrong};
pub use far::FarSource;
pub use laid::{EDITS_MAX, Edit, EditId, EditPhase, Laid, NotLaid};
pub use news::{NewsLog, Seen, concerns};
pub use source::{CallGot, Got, Here, LinkState, NotTaken, Question, QuestionGot, ViewSource, asks_of};
pub use user::{Reach, is_asked, reach};
