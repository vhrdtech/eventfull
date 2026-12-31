//! A camera and a control by what a person types.

use std::fmt;

use eventfull_camera_in::{ControlOwned, ControlRangeOwned, ControlSettingOwned, ListedOwned};
use exact_units::Nanos;

/// Why what was typed names nothing, or too much.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChooseError {
    /// Nothing of this kind has the name; what there is.
    None {
        /// What was looked for.
        what: &'static str,
        /// What was typed.
        typed: String,
        /// The names there are.
        have: Vec<String>,
    },
    /// More than one has it.
    Several {
        /// What was looked for.
        what: &'static str,
        /// What was typed.
        typed: String,
        /// The names that fit.
        have: Vec<String>,
    },
    /// The control takes no such setting.
    Setting {
        /// What was typed.
        typed: String,
        /// What it takes.
        takes: String,
    },
}

impl fmt::Display for ChooseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None { what, have, .. } if have.is_empty() => write!(f, "there is no {what}"),
            Self::None { what, typed, have } => write!(f, "no {what} is called {typed:?}; there is: {}", have.join(", ")),
            Self::Several { what, typed, have } => write!(f, "{typed:?} fits more than one {what}: {}", have.join(", ")),
            Self::Setting { typed, takes } => write!(f, "{typed:?} is no setting of it: it takes {takes}"),
        }
    }
}

impl std::error::Error for ChooseError {}

/// The one of `all` that `typed` names: by its id, or by text its name holds in any case. Without `typed`, the only one.
fn one<'a, T>(what: &'static str, all: &'a [T], typed: Option<&str>, names: impl Fn(&T) -> (String, String)) -> Result<&'a T, ChooseError> {
    let shown = |found: &[&T]| found.iter().map(|one| names(one)).map(|(id, name)| format!("{name} ({id})")).collect();
    let text = typed.unwrap_or_default();
    if let Some(exact) = all.iter().find(|one| typed == Some(names(one).0.as_str())) {
        return Ok(exact);
    }
    let fits = |one: &&T| names(one).1.to_lowercase().contains(&text.to_lowercase());
    match all.iter().filter(fits).collect::<Vec<_>>().as_slice() {
        [] => Err(ChooseError::None {
            what,
            typed: text.to_owned(),
            have: shown(&all.iter().collect::<Vec<_>>()),
        }),
        [one] => Ok(one),
        several => Err(ChooseError::Several { what, typed: text.to_owned(), have: shown(several) }),
    }
}

/// The camera `typed` names.
///
/// # Errors
///
/// None or several fit.
pub fn camera<'a>(cameras: &'a [ListedOwned], typed: Option<&str>) -> Result<&'a ListedOwned, ChooseError> {
    one("camera", cameras, typed, |listed| (listed.camera.id.clone(), listed.camera.name.clone()))
}

/// The control `typed` names.
///
/// # Errors
///
/// None or several fit.
pub fn control<'a>(controls: &'a [ControlOwned], typed: &str) -> Result<&'a ControlOwned, ChooseError> {
    one("control", controls, Some(typed), |control| {
        (format!("{:#010x}", control.value.id), control.value.name.clone())
    })
}

/// What `typed` sets `control` to: `on`, a number, an entry by its number or name, a time in milliseconds.
///
/// # Errors
///
/// It is no setting of the control's kind.
pub fn setting(control: &ControlOwned, typed: &str) -> Result<ControlSettingOwned, ChooseError> {
    let (found, takes) = match &control.range {
        ControlRangeOwned::Int { min, max, .. } => {
            (typed.parse().ok().map(|value| ControlSettingOwned::Int { value }), format!("{min} to {max}"))
        }
        ControlRangeOwned::Switch => {
            let on = match typed {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            };
            (on.map(|on| ControlSettingOwned::Switch { on }), "on or off".to_owned())
        }
        ControlRangeOwned::Choice { items } => {
            let found = items.iter().find(|item| item.index.to_string() == typed || item.name.eq_ignore_ascii_case(typed));
            let takes: Vec<_> = items.iter().map(|item| format!("{} ({})", item.name, item.index)).collect();
            (
                found.map(|item| ControlSettingOwned::Choice { index: item.index, name: item.name.clone() }),
                takes.join(", "),
            )
        }
        ControlRangeOwned::Time { min, max, .. } => {
            let ms = typed.trim_end_matches("ms").trim().parse::<f64>().ok().filter(|ms| (0.0..1e9).contains(ms));
            let time = |ms: f64| ControlSettingOwned::Time { time: Nanos::new((ms * 1e6).round() as u64) };
            (ms.map(time), format!("{} to {} ms", min.get() as f64 / 1e6, max.get() as f64 / 1e6))
        }
        ControlRangeOwned::Unknown(_) => (None, "settings of a newer version".to_owned()),
    };
    found.ok_or_else(|| ChooseError::Setting { typed: typed.to_owned(), takes })
}
