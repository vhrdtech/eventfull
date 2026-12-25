//! Named values that hold for a whole table or grid.

use std::fmt;

use crate::model::check_name;
use crate::{COLUMNS_MAX, DatasetError, Unit};

/// How far two numbers may be apart, as a share of the larger, and still be one value: 3.3 V is 3300 mV.
const SAME: f64 = 1e-12;

/// What a condition says.
#[derive(Debug, Clone, PartialEq)]
pub enum ConditionValue {
    /// A number in a unit: `85 °C`.
    Number {
        /// The number, finite.
        value: f64,
        /// Its unit, or none.
        unit: Unit,
    },
    /// A text: `B3`.
    Text(String),
}

impl ConditionValue {
    /// Whether both say the same: `3.3 V` and `3300 mV` do, `25 °C` and the text `25 °C` do not.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Number { value: a, unit: from }, Self::Number { value: b, unit: to }) => {
                from.factor_to(to).is_some_and(|by| (a * by - b).abs() <= SAME * b.abs())
            }
            _ => false,
        }
    }
}

/// As a legend writes it: `85 °C`, `B3`.
impl fmt::Display for ConditionValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number { value, unit } if unit.is_none() => write!(f, "{value}"),
            Self::Number { value, unit } => write!(f, "{value} {unit}"),
            Self::Text(text) => f.write_str(text),
        }
    }
}

/// One condition: `temperature = 85 °C`.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    /// Its name, unlike every other's of the table: `temperature`.
    pub name: String,
    /// What it says.
    pub value: ConditionValue,
}

impl Condition {
    /// A number in `unit`, `""` for none: `Condition::number("supply", 3.3, "V")`.
    pub fn number(name: &str, value: f64, unit: &str) -> Self {
        Self {
            name: name.to_owned(),
            value: ConditionValue::Number { value, unit: Unit::from(unit) },
        }
    }

    /// A text: `Condition::text("board", "B3")`.
    pub fn text(name: &str, value: &str) -> Self {
        Self {
            name: name.to_owned(),
            value: ConditionValue::Text(value.to_owned()),
        }
    }
}

/// The conditions of a table or a grid, in the order they were given; often none.
///
/// ```
/// use eventfull_dataset::{Condition, Conditions};
///
/// let at = Conditions::new(vec![Condition::text("board", "B3"), Condition::number("temperature", 85.0, "°C")]).unwrap();
/// assert_eq!(at.get("temperature").unwrap().to_string(), "85 °C");
/// assert!(at.get("supply").is_none());
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conditions(Vec<Condition>);

impl Conditions {
    /// The conditions given. Refused: a name that can't be a column's or is there twice, a number that is not finite,
    /// more than [COLUMNS_MAX].
    pub fn new(conditions: Vec<Condition>) -> Result<Self, DatasetError> {
        if conditions.len() > COLUMNS_MAX {
            return Err(DatasetError::TooWide { has: conditions.len(), max: COLUMNS_MAX });
        }
        let mut names = std::collections::BTreeSet::new();
        for condition in &conditions {
            check_name(&condition.name)?;
            if !names.insert(condition.name.as_str()) {
                return Err(DatasetError::Twice(condition.name.clone()));
            }
            if matches!(condition.value, ConditionValue::Number { value, .. } if !value.is_finite()) {
                return Err(DatasetError::Text { text: condition.name.clone(), why: "its number is not finite" });
            }
        }
        Ok(Self(conditions))
    }

    /// What the condition named `name` says; None where there is none.
    pub fn get(&self, name: &str) -> Option<&ConditionValue> {
        self.0.iter().find(|c| c.name == name).map(|c| &c.value)
    }

    /// The conditions in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Condition> {
        self.0.iter()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// These with `condition` added, in place of one of its name.
    pub fn with(&self, condition: Condition) -> Result<Self, DatasetError> {
        let mut all = self.0.clone();
        match all.iter_mut().find(|c| c.name == condition.name) {
            Some(held) => *held = condition,
            None => all.push(condition),
        }
        Self::new(all)
    }
}

impl<'a> IntoIterator for &'a Conditions {
    type Item = &'a Condition;
    type IntoIter = std::slice::Iter<'a, Condition>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
