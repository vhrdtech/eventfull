//! Time types of eventfull: clocks, ticks, spans, periods, clock maps, epochs and axis anchors.
//!
//! - A [Clock] has a stable [ClockKey], a [ClockOrigin] and an exact [Rate] and [Resolution] (exact_units
//!   `MagnitudeOf` values). Its ticks are `i64`: [Tick] is a point, [Ticks] an amount, [At] a point on a named clock,
//!   [TickSpan] a half-open span.
//! - A [Period] is an exact number of ticks per sample, so 48 kHz on a 1 ns clock (`62500/3`) and 60000/1001 fps on
//!   its 60 kHz time base (`1001`) are exact. A position is rounded only where a caller names a [Rounding].
//! - A [ClockMap] relates two clocks: [MapSegment]s with a [Ratio64] slope and an error bound, gaps where nothing is
//!   known. A two-way map is strictly increasing, inverts exactly, composes along a [MapPath] and converts query spans
//!   outward. A one-way map may map several source ranges onto one (an edit timeline's replay) and converts forward
//!   only; a query on its target clock takes its [MapPiece]s. [Mapped::order] orders two points within their bounds.
//!   [MapFit] fits a map to pairs of ticks seen on both clocks, such as a capture's frames and their arrival.
//! - A [Moment] is an exact point between two ticks: where a tick of a fast clock lies on a slow one. [ExactTicks] is the
//!   difference of two. A conversion of one tells where it had to round.
//! - An [EpochChain] joins clocks of one counter by exact offsets, read through an `i128` [WideTick], for captures
//!   longer than an `i64` covers at their tick.
//! - An [AxisAnchor] gives a view f64 seconds from a tick of its reference clock, and an [Affine] per map segment.
//! - Display goes through exact_units: [Clock::display] shows the digits a clock resolves.
//!
//! ```
//! use eventfull_time::{At, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Rounding, Tick};
//! use exact_units::Magnitude;
//!
//! let host = ClockKey(1);
//! let camera = ClockKey(2);
//! // the camera's 60 kHz time base on the 1 ns host clock: 50000/3 ns per tick, tick 0 at host 1 ms
//! let slope = Ratio64::new(50_000, 3).unwrap();
//! let seg = MapSegment::new(Tick(0), None, Tick(1_000_000), slope, 0).unwrap();
//! let map = ClockMap::new(camera, host, vec![seg]).unwrap();
//! // frame 3 at 60000/1001 fps is camera tick 3003, host tick 51 050 000 exactly
//! let frame = map.convert(At::new(camera, Tick(3003)), Rounding::Floor).unwrap();
//! assert_eq!(frame.at, At::new(host, Tick(51_050_000)));
//! let ns = Clock::with_tick_resolution(host, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).unwrap();
//! assert_eq!(ns.display(frame.at.tick, Rounding::NearestEven).unwrap().to_string(), "51.050000 ms");
//! ```
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

mod arith;
mod axis;
mod clock;
mod date;
mod epoch;
mod fraction;
mod map;
mod moment;
mod period;
mod text;
mod tick;
#[cfg(feature = "shrink_wrap")]
mod wire;

pub use axis::{ANCHOR_DISTANCE_SPANS_MAX, Affine, AxisAnchor, FloatSecs};
pub use clock::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Resolution};
pub use date::{civil_from_days, days_from_civil};
pub use epoch::{Epoch, EpochChain, EpochError, WideTick};
pub use exact_units::{Ratio64, Rounding};
pub use map::{
    ClockMap, ComposeError, ConvertError, FitError, MapError, MapFit, MapPath, MapPiece, MapSegment, Mapped, Refit, SpanImage, TimeOrder,
};
pub use moment::{ExactError, ExactTicks, FractionError, MappedMoment, Moment};
pub use period::{Period, SampleRate, SeriesTiming};
pub use text::PushArgs;
pub use tick::{At, ClockSpan, Tick, TickSpan, Ticks, TimeError};
#[cfg(feature = "shrink_wrap")]
pub use wire::{ClockDef, ClockMapDef, MomentDef};
#[cfg(all(feature = "shrink_wrap", feature = "std"))]
pub use wire::{ClockDefOwned, ClockMapDefOwned};
