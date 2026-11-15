//! Time types of eventfull: clocks, ticks, spans, periods, clock maps, epochs and axis anchors.
#![no_std]

extern crate alloc;

mod arith;
mod clock;
mod map;
mod period;
mod tick;

pub use clock::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Resolution};
pub use exact_units::{Ratio64, Rounding};
pub use map::{ClockMap, ComposeError, ConvertError, MapError, MapSegment, Mapped, Refit, SpanImage};
pub use period::{Period, SampleRate, SeriesTiming};
pub use tick::{At, Tick, TickSpan, Ticks, TimeError};
