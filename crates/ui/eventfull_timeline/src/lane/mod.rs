//! One lane of a track: what it reads and how it is laid out. The [widget](crate::widget), a track's info window and a
//! folded group's strips lay their lanes out here. [Small lanes](crate::small) read through a [LaneReader].

pub(crate) mod glyphs;
pub(crate) mod layout;
mod number;
pub(crate) mod orientation;
mod reader;
pub(crate) mod reads;
pub(crate) mod refine;
pub(crate) mod routes;
pub(crate) mod shade;

pub use reader::LaneReader;
pub(crate) use reader::{Found, Laid, Turn, is_pending, is_range_waiting};
pub use refine::REFINE_BYTES_PER_VIEW;
