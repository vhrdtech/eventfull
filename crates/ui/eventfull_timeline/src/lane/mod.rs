//! One lane of a track: what it reads and how it is laid out. The [widget](crate::widget), a track's info window and a
//! folded group's strips lay their lanes out here.

pub(crate) mod glyphs;
pub(crate) mod layout;
mod number;
pub(crate) mod reads;
pub(crate) mod routes;
