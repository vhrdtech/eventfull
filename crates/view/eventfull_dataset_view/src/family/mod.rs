//! Tables with the same columns and other conditions, and the difference of two (DATA-5).
//!
//! ```
//! # fn main() -> Result<(), eventfull_dataset_view::ViewError> {
//! use eventfull_dataset::{MemoryTable, TableSource};
//! use eventfull_dataset_view::{Candidate, Difference, Family, Method};
//!
//! let (cold, hot) = (MemoryTable::load_sweep(-20.0), MemoryTable::load_sweep(85.0));
//! let of = |name, table: &'static str, t: &MemoryTable| (name, table, t.columns().clone(), t.conditions().clone());
//! let held = [of("hot", "data/hot", &hot), of("cold", "data/cold", &cold)];
//! let candidates: Vec<_> =
//!     held.iter().map(|(name, _, columns, conditions)| Candidate { name, columns, conditions }).collect();
//! let families = Family::of(&candidates);
//! assert_eq!(families[0].by, ["temperature"]);
//! let legends: Vec<_> = families[0].members.iter().map(|m| m.legend.as_str()).collect();
//! assert_eq!(legends, ["-20 °C", "85 °C"]);
//!
//! let more = Difference::of(&hot, &cold, "loss", Method::Linear)?;
//! assert_eq!(more.table.columns().iter().map(|c| c.title()).collect::<Vec<_>>(), ["load current (A)", "loss, difference (W)"]);
//! # Ok(())
//! # }
//! ```

use std::cmp::Ordering;
use std::fmt;
use std::ops::ControlFlow;

use eventfull_dataset::{
    Column, ColumnIndex, Columns, ConditionValue, Conditions, HeldTable, Role, RowCount, TableSource, Unit, Values, scan,
};

use crate::ViewError;

/// A table that may be of a family: what a list knows of it without its rows.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    /// Its name, for a legend where the conditions set nothing apart.
    pub name: &'a str,
    /// Its columns.
    pub columns: &'a Columns,
    /// Its conditions.
    pub conditions: &'a Conditions,
}

/// One table of a family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Which of the candidates it is, 0 the first given.
    pub candidate: usize,
    /// What sets it apart: `85 °C`; `85 °C, 3.3 V` where two conditions do. Its name where nothing does.
    pub legend: String,
}

/// Tables with the same columns, set apart by their conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Family {
    /// The names of the conditions that differ, in the first member's order: `temperature`. Two or more mean that a
    /// comparison is of more than one thing, which the page says. None where the members differ in no condition.
    pub by: Vec<String>,
    /// The tables, at least two, by the first condition that differs: numbers rising, then texts.
    pub members: Vec<Member>,
}

impl Family {
    /// The families among `candidates`, in the order of their first member. A table without another of its columns is
    /// in none, and no table is in two.
    ///
    /// The same columns are the same names in the same order, of the same kind, with units that go together.
    pub fn of(candidates: &[Candidate<'_>]) -> Vec<Self> {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (at, candidate) in candidates.iter().enumerate() {
            let like = |group: &&mut Vec<usize>| {
                let first = group.first().and_then(|first| candidates.get(*first));
                first.is_some_and(|first| alike(first.columns, candidate.columns))
            };
            match groups.iter_mut().find(like) {
                Some(group) => group.push(at),
                None => groups.push(vec![at]),
            }
        }
        groups
            .iter()
            .filter(|group| group.len() > 1)
            .map(|group| Self::from_group(candidates, group))
            .collect()
    }

    /// What a menu offers: `by temperature`, `by temperature and supply`; `by name` where no condition differs.
    pub fn title(&self) -> String {
        match self.by.as_slice() {
            [] => "by name".to_owned(),
            [one] => format!("by {one}"),
            [first @ .., last] => format!("by {} and {last}", first.join(", ")),
        }
    }

    /// The family of the candidates at `group`, all with the same columns.
    fn from_group(candidates: &[Candidate<'_>], group: &[usize]) -> Self {
        let members: Vec<_> = group.iter().filter_map(|at| Some((*at, candidates.get(*at)?))).collect();
        let mut by: Vec<String> = Vec::new();
        for name in members.iter().flat_map(|(_, c)| c.conditions.iter().map(|condition| &condition.name)) {
            if !by.contains(name) && differs(&members, name) {
                by.push(name.clone());
            }
        }
        let mut members = members;
        members.sort_by(|(_, a), (_, b)| {
            by.iter()
                .map(|name| compare(a.conditions.get(name), b.conditions.get(name)))
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal)
        });
        let legend = |c: &Candidate<'_>| {
            let says = by
                .iter()
                .map(|name| c.conditions.get(name).map_or_else(|| format!("no {name}"), ToString::to_string));
            let says: Vec<_> = says.collect();
            if says.is_empty() { c.name.to_owned() } else { says.join(", ") }
        };
        let members = members.iter().map(|(candidate, c)| Member { candidate: *candidate, legend: legend(c) }).collect();
        Self { by, members }
    }
}

/// Whether two tables have the same columns.
fn alike(a: &Columns, b: &Columns) -> bool {
    let same = |a: &Column, b: &Column| {
        let kinds = std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind);
        a.name == b.name && kinds && a.unit.factor_to(&b.unit).is_some()
    };
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

/// Whether the condition `name` says something else in one of `members` than in another, or is not in all.
fn differs(members: &[(usize, &Candidate<'_>)], name: &str) -> bool {
    let first = members.first().and_then(|(_, c)| c.conditions.get(name));
    members.iter().any(|(_, c)| match (first, c.conditions.get(name)) {
        (Some(a), Some(b)) => !a.same(b),
        (a, b) => a.is_some() != b.is_some(),
    })
}

/// Numbers of one kind rise, then come texts, then what is not there.
fn compare(a: Option<&ConditionValue>, b: Option<&ConditionValue>) -> Ordering {
    let rank = |v: Option<&ConditionValue>| match v {
        Some(ConditionValue::Number { .. }) => 0,
        Some(ConditionValue::Text(_)) => 1,
        None => 2,
    };
    match (a, b) {
        (Some(ConditionValue::Number { value: a, unit: from }), Some(ConditionValue::Number { value: b, unit: to })) => {
            (a * from.factor_to(to).unwrap_or(1.0)).total_cmp(b)
        }
        (Some(ConditionValue::Text(a)), Some(ConditionValue::Text(b))) => a.cmp(b),
        _ => rank(a).cmp(&rank(b)),
    }
}

/// How the reference is read between two of its rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    /// On the straight line between the two rows around.
    #[default]
    Linear,
}

/// The method's name, for a head or a legend: `linear between rows`.
impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linear => f.write_str("linear between rows"),
        }
    }
}

/// How far a column of one table is from the same column of another.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    /// A table of two columns: the one that was set, and `loss, difference`, the table's value less the reference's. A
    /// row per row of the table, in its order and with its conditions; missing where either has no value.
    pub table: HeldTable,
    /// How the reference was read between its rows.
    pub method: Method,
    /// The rows of the table that lie beyond the reference's first or last: they are missing, never guessed.
    pub beyond: RowCount,
}

impl Difference {
    /// The column named `column` of `table`, less that of `reference`, along the column of numbers that was set in both.
    /// The result is in the table's units. It reads both and may wait for a disk.
    ///
    /// The rows of the reference may be in any order. Where several are at the same value, such as at a step, the line
    /// comes in to the first of them and goes on from the last, along rising values; at the value itself it is at the
    /// first. A reference that was taken from the greatest value down is read from its end, so it gives the same.
    ///
    /// An error where a table lacks one of the columns, where units do
    /// not go together, and where nothing was set to compare along.
    pub fn of(table: &dyn TableSource, reference: &dyn TableSource, column: &str, method: Method) -> Result<Self, ViewError> {
        let columns = table.columns();
        let along = columns.get(columns.independent().ok_or(ViewError::NoIndependent)?)?;
        let compared = columns.get(columns.find_number(column)?)?;
        let own = read_pairs(table, &along.name, column, (&along.unit, &compared.unit))?;
        let mut other = read_pairs(reference, &along.name, column, (&along.unit, &compared.unit))?;
        other.retain(|(x, y)| x.is_finite() && !y.is_nan());
        // rows at the same value stay in their order along rising values
        if other.first().zip(other.last()).is_some_and(|(first, last)| first.0 > last.0) {
            other.reverse();
        }
        other.sort_by(|a, b| a.0.total_cmp(&b.0));
        let ends = other.first().map(|p| p.0).zip(other.last().map(|p| p.0));
        let mut beyond = 0;
        let mut differences = Vec::with_capacity(own.len());
        for (x, y) in &own {
            if !x.is_nan() && !ends.is_some_and(|(lo, hi)| lo <= *x && *x <= hi) {
                beyond += 1;
            }
            let Method::Linear = method;
            differences.push(between(&other, *x).map_or(f64::NAN, |at| y - at));
        }
        let made = vec![
            Column { role: Role::Independent, ..along.clone() },
            Column {
                unit: compared.unit.clone(),
                ..Column::number(&format!("{column}, difference"), "")
            },
        ];
        let cells = vec![Values::Numbers(own.iter().map(|(x, _)| *x).collect()), Values::Numbers(differences)];
        let table = HeldTable::new(Columns::new(made)?, table.conditions().clone(), cells)?;
        Ok(Self { table, method, beyond: RowCount::new(beyond) })
    }
}

/// Two columns of `source` as pairs of numbers in `units`.
fn read_pairs(source: &dyn TableSource, x: &str, y: &str, units: (&Unit, &Unit)) -> Result<Vec<(f64, f64)>, ViewError> {
    let columns = source.columns();
    let find = |name: &str, unit: &Unit| -> Result<(ColumnIndex, f64), ViewError> {
        let at = columns.find_number(name)?;
        let own = &columns.get(at)?.unit;
        let refused = || ViewError::Units {
            column: name.to_owned(),
            unit: own.to_string(),
            with: unit.to_string(),
        };
        Ok((at, own.factor_to(unit).ok_or_else(refused)?))
    };
    let ((x, x_by), (y, y_by)) = (find(x, units.0)?, find(y, units.1)?);
    let mut pairs = Vec::new();
    scan(source, &[x, y], source.all_rows(), |page| {
        if let (Some(xs), Some(ys)) = (page.numbers(x), page.numbers(y)) {
            pairs.extend(xs.iter().zip(ys).map(|(x, y)| (x * x_by, y * y_by)));
        }
        ControlFlow::Continue(())
    })?;
    Ok(pairs)
}

/// The value at `x` on the line through `points`, which rise in x; None beyond their ends.
fn between(points: &[(f64, f64)], x: f64) -> Option<f64> {
    let after = points.partition_point(|p| p.0 < x);
    let next = points.get(after)?;
    if next.0 == x {
        return Some(next.1);
    }
    let last = points.get(after.checked_sub(1)?)?;
    Some(last.1 + (next.1 - last.1) * ((x - last.0) / (next.0 - last.0)))
}
