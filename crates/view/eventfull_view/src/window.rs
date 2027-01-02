//! The visible window: [FloatSecs] from an [AxisAnchor] on the reference clock, and its conversion to pixels.

use core::fmt;

use eventfull_time::{ANCHOR_DISTANCE_SPANS_MAX, AxisAnchor, Clock, ClockKey, FloatSecs, Rounding, Tick, TickSpan};

/// The shortest visible span of the default settings.
pub const SPAN_MIN_DEFAULT: FloatSecs = FloatSecs::of(1e-15);
/// How much one zoom step of the default settings scales the span.
pub const ZOOM_STEP_DEFAULT: f64 = 2.0;
/// The room a fit of the default settings leaves on each side, as a fraction of the range.
pub const FIT_MARGIN_DEFAULT: f64 = 0.05;
/// The largest fit margin: half the range on each side would leave no room for the range itself.
pub const FIT_MARGIN_MAX: f64 = 0.5;
/// How long a stretch where no track has data lasts at least before the default settings fold it (TL-50).
pub const IDLE_MIN_DEFAULT: FloatSecs = FloatSecs::of(0.5);

/// Limits and steps of navigation, checked when made: [ViewSettings::default] or [ViewSettings::new].
#[derive(Debug, Clone, Copy)]
pub struct ViewSettings {
    span_min: FloatSecs,
    span_max: Option<FloatSecs>,
    zoom_step: f64,
    fit_margin: f64,
    idle_min: FloatSecs,
}

impl PartialEq for ViewSettings {
    /// Equal values, as `f64` compares them: the settings are checked finite when made.
    fn eq(&self, other: &Self) -> bool {
        self.span_min.get() == other.span_min.get()
            && self.span_max.map(FloatSecs::get) == other.span_max.map(FloatSecs::get)
            && self.zoom_step == other.zoom_step
            && self.fit_margin == other.fit_margin
            && self.idle_min.get() == other.idle_min.get()
    }
}

/// Why settings were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// A value that is not finite.
    NotFinite,
    /// A shortest span that is not above zero.
    SpanMin,
    /// A longest span below the shortest.
    SpanOrder,
    /// A zoom step that is not above 1.
    ZoomStep,
    /// A fit margin below zero or from [FIT_MARGIN_MAX] up.
    FitMargin,
    /// A shortest idle stretch below zero.
    IdleMin,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "a view setting is not finite"),
            Self::SpanMin => write!(f, "the shortest span is not above zero"),
            Self::SpanOrder => write!(f, "the longest span is below the shortest"),
            Self::ZoomStep => write!(f, "the zoom step is not above 1"),
            Self::FitMargin => write!(f, "the fit margin is outside 0 to {FIT_MARGIN_MAX}"),
            Self::IdleMin => write!(f, "the shortest idle stretch to fold is below zero"),
        }
    }
}

impl core::error::Error for SettingsError {}

impl ViewSettings {
    /// Spans from `span_min` to `span_max`, a zoom step of `zoom_step` and a fit margin of `fit_margin`. No longest
    /// span leaves the reference clock's whole `i64` range as the limit. Idle stretches fold from [IDLE_MIN_DEFAULT]
    /// up; [Self::with_idle_min] sets another length.
    pub fn new(span_min: FloatSecs, span_max: Option<FloatSecs>, zoom_step: f64, fit_margin: f64) -> Result<Self, SettingsError> {
        let (min, max) = (span_min.get(), span_max.map_or(f64::MAX, FloatSecs::get));
        if ![min, max, zoom_step, fit_margin].iter().all(|v| v.is_finite()) {
            return Err(SettingsError::NotFinite);
        }
        if min <= 0.0 {
            return Err(SettingsError::SpanMin);
        }
        if max < min {
            return Err(SettingsError::SpanOrder);
        }
        if zoom_step <= 1.0 {
            return Err(SettingsError::ZoomStep);
        }
        if !(0.0..FIT_MARGIN_MAX).contains(&fit_margin) {
            return Err(SettingsError::FitMargin);
        }
        Ok(Self {
            span_min,
            span_max,
            zoom_step,
            fit_margin,
            idle_min: IDLE_MIN_DEFAULT,
        })
    }

    /// These settings with idle stretches folded from `idle_min` up (TL-50): a stretch where no track has data and
    /// shorter than that keeps true time. Refused below zero or not finite.
    pub fn with_idle_min(self, idle_min: FloatSecs) -> Result<Self, SettingsError> {
        if !idle_min.get().is_finite() {
            return Err(SettingsError::NotFinite);
        }
        if idle_min.get() < 0.0 {
            return Err(SettingsError::IdleMin);
        }
        Ok(Self { idle_min, ..self })
    }

    /// The shortest visible span.
    pub fn span_min(&self) -> FloatSecs {
        self.span_min
    }

    /// The longest visible span; none is the reference clock's whole `i64` range.
    pub fn span_max(&self) -> Option<FloatSecs> {
        self.span_max
    }

    /// How much one zoom step scales the span, above 1.
    pub fn zoom_step(&self) -> f64 {
        self.zoom_step
    }

    /// Room left on each side when a view fits a range, as a fraction of the range.
    pub fn fit_margin(&self) -> f64 {
        self.fit_margin
    }

    /// How long a stretch where no track has data lasts at least to fold (TL-50).
    pub fn idle_min(&self) -> FloatSecs {
        self.idle_min
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            span_min: SPAN_MIN_DEFAULT,
            span_max: None,
            zoom_step: ZOOM_STEP_DEFAULT,
            fit_margin: FIT_MARGIN_DEFAULT,
            idle_min: IDLE_MIN_DEFAULT,
        }
    }
}

/// The length along the time axis a view draws its window in, in points: finite and above zero. The axis may run
/// across or down; the view model never names a direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    len_px: f64,
}

impl Viewport {
    /// A viewport `len_px` long; `None` unless finite and above zero.
    pub fn new(len_px: f64) -> Option<Self> {
        (len_px.is_finite() && len_px > 0.0).then_some(Self { len_px })
    }

    /// The length along the time axis in points.
    pub fn len_px(&self) -> f64 {
        self.len_px
    }
}

/// Why a window or a move of it was refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowError {
    /// A value that is not finite: NaN or infinite.
    NotFinite,
    /// A span or a zoom factor that is not above zero.
    NotPositive,
    /// A window or tick on another clock than the view's reference clock.
    ClockMismatch {
        /// The view's reference clock.
        expected: ClockKey,
        /// The clock given.
        got: ClockKey,
    },
    /// A tick past what `i64` holds.
    Overflow,
    /// A span too short for f64 to tell the window's end from its start, so far from the anchor.
    Unresolved,
    /// A shortest span of the settings above the reference clock's whole `i64` range.
    SpanMinPastClock,
    /// A saved window without the reference clock it counts.
    NoReference,
    /// A span outside what the view shows: its settings' limits or the reference clock's range.
    SpanOutside,
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "a window value is not finite"),
            Self::NotPositive => write!(f, "a span or zoom factor is not above zero"),
            Self::ClockMismatch { expected, got } => write!(f, "clock {} where the view counts clock {}", got.0, expected.0),
            Self::Overflow => write!(f, "a tick past i64"),
            Self::Unresolved => write!(f, "a span too short to tell its end from its start this far from the anchor"),
            Self::SpanMinPastClock => write!(f, "the shortest span is longer than the clock's whole range"),
            Self::NoReference => write!(f, "a saved window without its reference clock"),
            Self::SpanOutside => write!(f, "a span outside the view's limits"),
        }
    }
}

impl core::error::Error for WindowError {}

/// The visible window: `start` to `start + span` from an anchor tick of the reference clock.
///
/// The anchor keeps f64 offsets precise: [Window::rebased] moves it to the window when it falls more than
/// [ANCHOR_DISTANCE_SPANS_MAX](eventfull_time::ANCHOR_DISTANCE_SPANS_MAX) spans away.
#[derive(Debug, Clone, Copy)]
pub struct Window {
    anchor: AxisAnchor,
    start: FloatSecs,
    span: FloatSecs,
}

impl PartialEq for Window {
    /// The same anchor and equal offsets, as `f64` compares them: a window's offsets are checked finite when made.
    fn eq(&self, other: &Self) -> bool {
        self.anchor == other.anchor && self.start.get() == other.start.get() && self.span.get() == other.span.get()
    }
}

impl Window {
    /// The window from `start` for `span` after `anchor`.
    pub fn new(anchor: AxisAnchor, start: FloatSecs, span: FloatSecs) -> Result<Self, WindowError> {
        let (s, d) = (start.get(), span.get());
        if !s.is_finite() || !d.is_finite() || !(s + d).is_finite() {
            return Err(WindowError::NotFinite);
        }
        if d <= 0.0 {
            return Err(WindowError::NotPositive);
        }
        if s + d <= s {
            return Err(WindowError::Unresolved);
        }
        Ok(Self { anchor, start, span })
    }

    /// The window showing exactly `span` of `clock`, anchored at its start; an instant is refused.
    pub fn of_ticks(clock: &Clock, span: TickSpan) -> Result<Self, WindowError> {
        let anchor = AxisAnchor::new(clock.key(), span.start());
        let end = anchor.offset_of(clock, span.end()).ok_or(WindowError::Overflow)?;
        Self::new(anchor, FloatSecs::of(0.0), end)
    }

    /// The anchor offsets count from.
    pub fn anchor(&self) -> AxisAnchor {
        self.anchor
    }

    /// The reference clock.
    pub fn clock(&self) -> ClockKey {
        self.anchor.clock
    }

    /// The same window under the name `clock` of its reference clock.
    pub(crate) fn with_clock(mut self, clock: ClockKey) -> Self {
        self.anchor.clock = clock;
        self
    }

    /// The time from the anchor to the start edge, where time is earliest.
    pub fn start(&self) -> FloatSecs {
        self.start
    }

    /// The visible span.
    pub fn span(&self) -> FloatSecs {
        self.span
    }

    /// The time from the anchor to the end edge, where time is latest.
    pub fn end(&self) -> FloatSecs {
        self.start + self.span
    }

    /// The time from the anchor to the middle.
    pub fn center(&self) -> FloatSecs {
        self.start + self.span / 2.0
    }

    /// The time from the anchor at `along_px` points along the axis from the start edge.
    pub fn offset_at_px(&self, along_px: f64, vp: Viewport) -> FloatSecs {
        self.start + self.span * (along_px / vp.len_px)
    }

    /// Points along the axis from the start edge at `offset` from the anchor.
    pub fn px_at(&self, offset: FloatSecs, vp: Viewport) -> f64 {
        (offset - self.start).get() / self.span.get() * vp.len_px
    }

    /// The time from the anchor to `t` of `clock`.
    pub fn offset_of(&self, clock: &Clock, t: Tick) -> Result<FloatSecs, WindowError> {
        self.check(clock)?;
        self.anchor.offset_of(clock, t).ok_or(WindowError::Overflow)
    }

    /// The tick of `clock` at `offset` from the anchor, rounded by `r`.
    pub fn tick_at(&self, clock: &Clock, offset: FloatSecs, r: Rounding) -> Result<Tick, WindowError> {
        self.check(clock)?;
        self.anchor.tick_at(clock, offset, r).ok_or(WindowError::Overflow)
    }

    /// The ticks the window covers, rounded outward and cut to the clock's `i64` range.
    pub fn visible(&self, clock: &Clock) -> Result<TickSpan, WindowError> {
        let start = self.tick_at_saturating(clock, self.start, Rounding::Floor)?;
        let end = self.tick_at_saturating(clock, self.end(), Rounding::Ceil)?;
        TickSpan::new(start, end).ok_or(WindowError::NotPositive)
    }

    /// The tick at `offset` from the anchor, or the clock's first or last tick when `offset` lies past them.
    fn tick_at_saturating(&self, clock: &Clock, offset: FloatSecs, r: Rounding) -> Result<Tick, WindowError> {
        match self.tick_at(clock, offset, r) {
            Err(WindowError::Overflow) if offset.get() < 0.0 => Ok(Tick(i64::MIN)),
            Err(WindowError::Overflow) => Ok(Tick(i64::MAX)),
            other => other,
        }
    }

    /// The same window with the anchor moved to its start when it sits too far away for f64 offsets: by ticks as
    /// [AxisAnchor::rebased] has it, and for a window shorter than a tick by its own span.
    pub fn rebased(&self, clock: &Clock) -> Result<Self, WindowError> {
        let visible = self.visible(clock)?;
        let mut anchor = self.anchor.rebased(visible);
        let (num, den) = clock.ticks_per_second().ok_or(WindowError::Overflow)?.parts();
        let tick_s = den as f64 / num as f64;
        if self.span.get() < tick_s && self.start.get().abs() > self.span.get() * ANCHOR_DISTANCE_SPANS_MAX as f64 {
            anchor = AxisAnchor::new(self.anchor.clock, visible.start());
        }
        if anchor == self.anchor {
            return Ok(*self);
        }
        Self::new(anchor, self.moved_start(anchor.tick, (num, den))?, self.span)
    }

    /// The start counted from tick `to` of the reference clock of `num / den` ticks per second. The whole seconds
    /// between the anchors go off first, so that what is left keeps its digits.
    fn moved_start(&self, to: Tick, (num, den): (u64, u64)) -> Result<FloatSecs, WindowError> {
        let ticks = i128::from(to.0) - i128::from(self.anchor.tick.0);
        let units = ticks.checked_mul(i128::from(den)).ok_or(WindowError::Overflow)?;
        let (whole, rest) = (units / i128::from(num), units % i128::from(num));
        Ok(FloatSecs::of(self.start.get() - whole as f64 - rest as f64 / num as f64))
    }

    /// The same window counted from `tick`, which lies at `about` from its anchor, where that anchor is too far from it
    /// for f64 to place a window of `span` there; with `about` counted from the new anchor.
    pub(crate) fn anchored_at(
        &self,
        clock: &Clock,
        (tick, about): (Tick, FloatSecs),
        span: FloatSecs,
    ) -> Result<(Self, FloatSecs), WindowError> {
        if about.get().abs() <= span.get() * ANCHOR_DISTANCE_SPANS_MAX as f64 {
            return Ok((*self, about));
        }
        let rate = clock.ticks_per_second().ok_or(WindowError::Overflow)?.parts();
        let start = self.moved_start(tick, rate)?;
        let about = Self { start: about, ..*self }.moved_start(tick, rate)?;
        Ok((Self::new(AxisAnchor::new(self.anchor.clock, tick), start, self.span)?, about))
    }

    /// The window moved by `d`.
    pub fn panned(&self, d: FloatSecs) -> Result<Self, WindowError> {
        Self::new(self.anchor, self.start + d, self.span)
    }

    /// The window scaled by `1 / factor` about `about`, which stays where it is on screen.
    pub fn zoomed(&self, about: FloatSecs, factor: f64) -> Result<Self, WindowError> {
        if !factor.is_finite() || !about.get().is_finite() {
            return Err(WindowError::NotFinite);
        }
        if factor <= 0.0 {
            return Err(WindowError::NotPositive);
        }
        Self::new(self.anchor, about - (about - self.start) / factor, self.span / factor)
    }

    /// The window with `span` about the same middle.
    pub fn with_span(&self, span: FloatSecs) -> Result<Self, WindowError> {
        Self::new(self.anchor, self.center() - span / 2.0, span)
    }

    /// The window moved, keeping its span, so it lies between `first` and `last` from the anchor: when it is
    /// longer, it starts at `first`.
    pub(crate) fn kept_within(&self, first: FloatSecs, last: FloatSecs) -> Result<Self, WindowError> {
        let start = self.start.get().min((last - self.span).get()).max(first.get());
        if start == self.start.get() {
            return Ok(*self);
        }
        Self::new(self.anchor, FloatSecs::of(start), self.span)
    }

    /// The window centred on `center` with the same span.
    pub fn centred(&self, center: FloatSecs) -> Result<Self, WindowError> {
        Self::new(self.anchor, center - self.span / 2.0, self.span)
    }

    /// The window with its span held inside the settings' limits, about its middle.
    pub(crate) fn limited(&self, span_min: FloatSecs, span_max: FloatSecs) -> Result<Self, WindowError> {
        if span_min.get() > span_max.get() {
            return Err(WindowError::SpanMinPastClock);
        }
        let span = self.span.get().clamp(span_min.get(), span_max.get());
        if span == self.span.get() {
            return Ok(*self);
        }
        Self::new(self.anchor, self.center() - FloatSecs::of(span) / 2.0, FloatSecs::of(span))
    }

    fn check(&self, clock: &Clock) -> Result<(), WindowError> {
        if clock.key() == self.anchor.clock {
            Ok(())
        } else {
            Err(WindowError::ClockMismatch { expected: self.anchor.clock, got: clock.key() })
        }
    }
}
