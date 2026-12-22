//! The XY view's model (TL-150): a path in the plane from two series, x and y, with an optional heading, beside the
//! timeline.
//!
//! - [XyPath]: timed world points cut into pieces, grown by [XyPath::push] or read from a run by [read_path] and [XyRead]. A
//!   hierarchy of boxes over runs of its samples answers what a frame asks in time that grows with what is on screen:
//!   the points to draw at a zoom ([XyPath::trace]), the sample under the pointer ([XyPath::nearest]) or along a drag
//!   ([XyPath::nearest_along]), the sample at a tick and the samples of a stretch of time.
//! - [XyTransform]: world to screen, one scale for both axes, with pan, zoom about a point and fit.
//! - [runs_with]: the runs holding the same series, whose paths a view draws dimmed as ghosts.
//!
//! The view itself, its pointer and its link to the timeline through a [ViewContext](crate::ViewContext), is
//! `eventfull_timeline::xy`.

mod path;
mod read;
mod transform;

pub use path::{ALONG_SAMPLES_MAX, Bounds, LEAF_SAMPLES, TRACE_STEP_MIN_PX, Trace, TraceView, XyPath, XyPathError};
pub use read::{XyChannel, XyError, XyRead, XyReadOn, XyRuns, XyTracks, read_path, runs_with};
pub use transform::{FIT_MARGIN, PX_PER_UNIT_MAX, PX_PER_UNIT_MIN, XyTransform, YAxis};
