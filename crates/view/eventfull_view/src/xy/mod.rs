//! The XY view's model (TL-150): a path in the plane from two series, x and y, with an optional heading, beside the
//! timeline.
//!
//! - [XyPath]: timed world points cut into pieces, grown by [XyPath::push] or read from a run by [read_path] and [XyRead]. A
//!   hierarchy of boxes over runs of its samples answers what a frame asks in time that grows with what is on screen:
//!   the points to draw at a zoom ([XyPath::trace]), the sample under the pointer ([XyPath::nearest]) or along a drag
//!   ([XyPath::nearest_along]), the sample at a tick and the samples of a stretch of time.
//! - [XyTransform]: world to screen, one scale for both axes, with pan, zoom about a point and fit.
//! - [Beam]: the light a phosphor screen keeps of a path (TL-329), its decay and its exposure, for a GPU to draw;
//!   [XyLook] is a view's choice between lines and phosphor, saved in the layout as [XyDef].
//! - [XyTube]: the real phosphors that light can have (TL-355), their colours, decay times and uses.
//! - [XyScreen]: the ground the path is drawn on (TL-361), among them real tubes' faces with the beam off.
//! - [XyGrid]: the grid under a path (TL-355), laid out by [GridLayout] for a frame's transform: lines or dots on round
//!   values, a scope's graticule, rings and spokes, or a modulation's decision grid.
//! - [runs_with]: the runs holding the same series, whose paths a view draws dimmed as ghosts.
//!
//! The view itself, its pointer and its link to the timeline through a [ViewContext](crate::ViewContext), is
//! `eventfull_timeline::xy`.

mod beam;
mod grid;
mod look;
mod path;
mod read;
mod screen;
mod transform;
mod tube;

pub use beam::{Beam, BeamInput, BeamSegment, Decay, EPOCH_DECAYS, LIGHT_MARGIN_PX, SPOT_SIGMA_PX, TraceChange};
pub use grid::{GridAnchor, GridInput, GridLabel, GridLayout, GridLine, GridWeight, XyGrid, XyModulation};
pub use look::{GRID_STRENGTH, PERSISTENCE_CHOICES, XyDef, XyDefOwned, XyGridLook, XyLook, XyStyle, persistence_text};
pub use path::{ALONG_SAMPLES_MAX, Bounds, LEAF_SAMPLES, TRACE_STEP_MIN_PX, Trace, TraceView, XyPath, XyPathError};
pub use read::{XyChannel, XyError, XyRead, XyReadOn, XyRuns, XyTracks, read_path, runs_with};
pub use screen::XyScreen;
pub use transform::{FIT_MARGIN, PX_PER_UNIT_MAX, PX_PER_UNIT_MIN, XyTransform, YAxis};
pub use tube::{TubeLight, XyTube};
