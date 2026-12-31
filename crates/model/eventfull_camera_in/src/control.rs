//! A camera's controls: exposure, gain, focus and what else its driver lets a program set.

use core::fmt;

use exact_units::Nanos;
use shrink_wrap::prelude::*;

/// What a control sets, for the ones an app treats in a way of its own.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ControlKind {
    /// How long each picture collects light, a [ControlSetting::Time].
    Exposure,
    /// Whether the camera picks the exposure by itself: a switch, or a list of what it picks.
    AutoExposure,
    /// Whether the camera may lower its frame rate for a longer exposure: on, dim light gives fewer frames.
    MaySlowDown,
    /// The gain of the sensor.
    Gain,
    /// The distance in focus.
    Focus,
    /// Whether the camera focuses by itself.
    AutoFocus,
    /// The white balance's colour temperature.
    WhiteBalance,
    /// Whether the camera balances white by itself.
    AutoWhiteBalance,
    /// The mains frequency whose flicker the camera avoids.
    PowerLine,
    /// Any other, told apart by its name.
    Other,
}

/// What a control is set to.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum ControlSetting<'i> {
    /// A number in the driver's own unit.
    Int {
        /// The number.
        value: i64,
    },
    /// On or off.
    Switch {
        /// Whether it is on.
        on: bool,
    },
    /// One of a list.
    Choice {
        /// Its number in the driver's list.
        index: u32,
        /// Its name, as the driver gives it; empty when it gives none.
        name: &'i str,
    },
    /// A length of time.
    Time {
        /// The time.
        time: Nanos<u64>,
    },
}

/// A control and what it is set to.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct ControlValue<'i> {
    /// The driver's number of the control.
    pub id: u32,
    /// What it sets.
    pub kind: ControlKind,
    /// Its name, as the driver gives it.
    pub name: &'i str,
    /// What it is set to.
    pub setting: ControlSetting<'i>,
}

/// What a control can be set to.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum ControlRange<'i> {
    /// Numbers from `min` to `max`.
    Int {
        /// The lowest.
        min: i64,
        /// The highest.
        max: i64,
        /// From one to the next.
        step: u64,
    },
    /// On or off.
    Switch,
    /// One of a list.
    Choice {
        /// What there is to choose.
        items: RefVec<'i, Choice<'i>>,
    },
    /// Times from `min` to `max`.
    Time {
        /// The shortest.
        min: Nanos<u64>,
        /// The longest.
        max: Nanos<u64>,
        /// From one to the next.
        step: Nanos<u64>,
    },
}

/// One entry of a control's list.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Choice<'i> {
    /// Its number in the driver's list.
    pub index: u32,
    /// Its name, as the driver gives it.
    pub name: &'i str,
}

/// A control as the camera offers it: what it is set to, what it takes and whether it can be set now.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Control<'i> {
    /// The control and its setting now.
    pub value: ControlValue<'i>,
    /// What it can be set to.
    pub range: ControlRange<'i>,
    /// What it is set to when the camera starts; `None` when the driver's default lies outside its own range.
    pub default: Option<ControlSetting<'i>>,
    /// Why it cannot be set now; `None` when it can.
    pub locked: Option<ControlLock>,
}

/// Why a control cannot be set now.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ControlLock {
    /// It can only be read.
    ReadOnly,
    /// Another control has it: an exposure while the camera picks it by itself.
    Inactive,
    /// It is fixed while the camera streams.
    Streaming,
}

impl ControlOwned {
    /// Whether the control takes `setting`.
    ///
    /// # Errors
    ///
    /// Why it does not, in words.
    pub fn check(&self, setting: &ControlSettingOwned) -> Result<(), String> {
        if let Some(lock) = self.locked {
            return Err(lock.to_string());
        }
        let on_step = |past: Option<u64>, step: u64| past.is_some_and(|past| past.checked_rem(step).unwrap_or(0) == 0);
        match (&self.range, setting) {
            (ControlRangeOwned::Int { min, max, step }, ControlSettingOwned::Int { value }) => {
                let past = value.checked_sub(*min).and_then(|past| u64::try_from(past).ok());
                if value <= max && on_step(past, *step) {
                    Ok(())
                } else {
                    Err(format!("it takes {min} to {max} in steps of {step}, not {value}"))
                }
            }
            (ControlRangeOwned::Time { min, max, step }, ControlSettingOwned::Time { time }) => {
                if time.get() <= max.get() && on_step(time.get().checked_sub(min.get()), step.get()) {
                    Ok(())
                } else {
                    Err(format!(
                        "it takes {} to {} ns in steps of {} ns, not {} ns",
                        min.get(),
                        max.get(),
                        step.get(),
                        time.get()
                    ))
                }
            }
            (ControlRangeOwned::Switch, ControlSettingOwned::Switch { .. }) => Ok(()),
            (ControlRangeOwned::Choice { items }, ControlSettingOwned::Choice { index, .. }) => {
                if items.iter().any(|item| item.index == *index) {
                    Ok(())
                } else {
                    Err(format!("its list has no entry {index}"))
                }
            }
            _ => Err("it takes another kind of setting".to_owned()),
        }
    }
}

impl fmt::Display for ControlLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReadOnly => "it can only be read",
            Self::Inactive => "another control has it: turn the automatic off first",
            Self::Streaming => "it is fixed while the camera streams",
            Self::Unknown(_) => "it cannot be set now",
        })
    }
}

/// `on`, `50 Hz (1)`, `10 ms`.
impl fmt::Display for ControlSettingOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int { value } => write!(f, "{value}"),
            Self::Switch { on } => f.write_str(if *on { "on" } else { "off" }),
            Self::Choice { index, name } if name.is_empty() => write!(f, "entry {index}"),
            Self::Choice { index, name } => write!(f, "{name} ({index})"),
            Self::Time { time } => {
                let us = time.get() / 1000;
                write!(f, "{}.{:03} ms", us / 1000, us % 1000)
            }
            Self::Unknown(_) => f.write_str("a setting of a newer wire revision"),
        }
    }
}
