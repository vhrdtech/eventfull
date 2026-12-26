//! What a path under `data/` holds: which run has the cells of a table or a grid, and what its columns are.
//!
//! These types are saved data on a wire line of their own ([VERSION]). They hold what no track of the run says; a
//! column's number type and a grid's axes are read from its track. What is read here comes from any file: [StoredTable]
//! and [StoredGrid] are checked where they become [Columns] and [Conditions], and nothing is computed on them before.

use std::sync::Arc;

use eventfull_core::{ClockKey, ClockRef, Element, RunId, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::{TypeRefOwned, TypedItemOwned};
use ww_version::WireVersion;

use crate::{Column, ColumnKind, Columns, Condition, ConditionValue, Conditions, DatasetError, Quantity, Role, Unit};

/// The bundle of the types here, made from the source when the crate compiles.
pub mod bundle {
    ww_api::source_bundle!();
}

/// The wire version of the types here.
pub const VERSION: WireVersion = bundle::SOURCE_WIRE.expect("Cargo.toml states a wire version");

/// The name of [Dataset] in its bundle.
const DATASET: &str = "Dataset";

/// The most bytes of a note.
pub const NOTE_BYTES_MAX: usize = 16 << 10;

/// The value at a path under `data/`.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Dataset<'i> {
    /// Rows and columns.
    Table(StoredTable<'i>),
    /// Cells along axes.
    Grid(StoredGrid<'i>),
}

/// A table whose rows are the ticks of a clock that counts places, from 0, in one run.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredTable<'i> {
    pub run: RunId,
    /// The rows it has once it is whole; none while it is written, and for one whose writer went.
    pub rows: Option<u64>,
    /// From the left.
    pub columns: RefVec<'i, StoredColumn<'i>>,
    pub conditions: RefVec<'i, StoredCondition<'i>>,
    /// A remark, at most [NOTE_BYTES_MAX] bytes.
    pub note: &'i str,
    /// What its columns may hold, a column at most once.
    #[default = Default::default()]
    #[since = "w1.1"]
    pub limits: RefVec<'i, StoredLimit<'i>>,
}

/// What a column of numbers may hold, in its unit. A value at an end is inside.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredLimit<'i> {
    /// The column's name.
    pub column: &'i str,
    /// The least allowed; none for no lower end.
    pub lower: Option<f64>,
    /// The most allowed; none for no upper end.
    pub upper: Option<f64>,
}

/// One column.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredColumn<'i> {
    pub name: &'i str,
    /// The track of the run with its cells: a series for numbers, events for every other kind.
    pub track: TrackId,
    pub kind: StoredKind<'i>,
    /// Its symbol, empty for none.
    pub unit: &'i str,
    pub role: StoredRole<'i>,
}

/// What a column's cells are.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum StoredKind<'i> {
    /// Numbers of the type the track stores.
    Number,
    /// Nanoseconds since 1970 in UTC.
    Date,
    /// Ticks of this clock.
    Time(ClockRef),
    Text,
    /// Places in this list.
    Choice(RefVec<'i, &'i str>),
}

/// What a column is for.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum StoredRole<'i> {
    Independent,
    Measured,
    /// How far the column of this name may be off.
    ErrorOf(&'i str),
    Label,
}

/// A named value that holds for the whole of it.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredCondition<'i> {
    pub name: &'i str,
    pub value: StoredConditionValue<'i>,
}

/// What a condition says.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum StoredConditionValue<'i> {
    Number(StoredNumber<'i>),
    Text(&'i str),
}

/// A number in a unit.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredNumber<'i> {
    /// Finite.
    pub value: f64,
    /// Its symbol, empty for none.
    pub unit: &'i str,
}

/// A grid: each quantity a grid track of one time step, at tick 0 of a clock that counts places. The axes are the
/// tracks', the same for each.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct StoredGrid<'i> {
    pub run: RunId,
    pub quantities: RefVec<'i, StoredQuantity<'i>>,
    pub conditions: RefVec<'i, StoredCondition<'i>>,
    /// A remark, at most [NOTE_BYTES_MAX] bytes.
    pub note: &'i str,
}

/// What the cells of one track of a grid say.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct StoredQuantity<'i> {
    pub name: &'i str,
    /// Its symbol, empty for none.
    pub unit: &'i str,
    pub track: TrackId,
}

impl DatasetOwned {
    /// The type its value at a path names.
    pub fn type_ref() -> TypeRefOwned {
        TypeRefOwned {
            bundle: bundle::SOURCE_API_HASH.to_vec(),
            krate: ww_version::FullVersionOwned::new(env!("CARGO_PKG_NAME").into(), crate_version()),
            path: DATASET.to_owned(),
            wire: Some(VERSION),
        }
    }

    /// It as the typed value of a path.
    pub fn to_item(&self) -> Result<TypedItemOwned, DatasetError> {
        let value = self
            .to_ww_bytes_owned()
            .map_err(|e| DatasetError::Damaged(format!("its description is not written: {e:?}")))?;
        Ok(TypedItemOwned { ty: Self::type_ref(), value })
    }

    /// The dataset that `item`, the typed value of a path, describes. Refused: a value of another type, or of a wire
    /// line this build does not read.
    pub fn from_item(item: &TypedItemOwned) -> Result<Self, DatasetError> {
        if item.ty.krate.crate_id != env!("CARGO_PKG_NAME") || item.ty.path != DATASET {
            return Err(DatasetError::Damaged("the value at its path describes no table and no grid".to_owned()));
        }
        if !item
            .ty
            .wire
            .is_some_and(|w| w.same_line(&VERSION) && VERSION.revision.0.checked_sub(w.revision.0).is_some())
        {
            return Err(newer());
        }
        Self::from_ww_bytes_owned(&item.value).map_err(|e| DatasetError::Damaged(format!("its description does not read: {e:?}")))
    }

    /// The run that has its cells; none for a shape a newer version wrote.
    pub fn run(&self) -> Option<RunId> {
        match self {
            Self::Table(t) => Some(t.run),
            Self::Grid(g) => Some(g.run),
            Self::Unknown(_) => None,
        }
    }
}

impl StoredTableOwned {
    /// The table of `columns` in `run`, its cells on `tracks`, one for each column in order.
    pub fn new(run: RunId, columns: &Columns, tracks: &[TrackId], conditions: &Conditions) -> Result<Self, DatasetError> {
        if tracks.len() != columns.len() {
            return Err(DatasetError::Damaged(format!("{} tracks for {} columns", tracks.len(), columns.len())));
        }
        let stored = columns.iter().zip(tracks).map(|(column, track)| StoredColumnOwned {
            name: column.name.clone(),
            track: *track,
            kind: match &column.kind {
                ColumnKind::Number { .. } => StoredKindOwned::Number,
                ColumnKind::Date => StoredKindOwned::Date,
                ColumnKind::Time(clock) => StoredKindOwned::Time(ClockRef::from(*clock)),
                ColumnKind::Text => StoredKindOwned::Text,
                ColumnKind::Choice(choices) => StoredKindOwned::Choice(choices.iter().map(|c| c.to_string()).collect()),
            },
            unit: column.unit.symbol().to_owned(),
            role: match &column.role {
                Role::Independent => StoredRoleOwned::Independent,
                Role::Measured => StoredRoleOwned::Measured,
                Role::ErrorOf(of) => StoredRoleOwned::ErrorOf(of.clone()),
                Role::Label => StoredRoleOwned::Label,
            },
        });
        Ok(Self {
            run,
            rows: None,
            columns: stored.collect(),
            conditions: stored_conditions(conditions),
            note: String::new(),
            limits: Vec::new(),
        })
    }

    /// Its columns, checked as [Columns::new] checks them, each number stored as `element` gives for its track and each
    /// clock under the name `clock` gives it in memory. Refused as well: two columns of one track.
    pub fn columns(
        &self,
        mut element: impl FnMut(TrackId) -> Result<Element, DatasetError>,
        mut clock: impl FnMut(ClockRef) -> Result<ClockKey, DatasetError>,
    ) -> Result<Columns, DatasetError> {
        let mut tracks = std::collections::BTreeSet::new();
        let columns = self.columns.iter().map(|c| {
            if !tracks.insert(c.track) {
                return Err(DatasetError::Damaged(format!("two columns have the cells of {:?}", c.name)));
            }
            let kind = match &c.kind {
                StoredKindOwned::Number => ColumnKind::Number { stored: element(c.track)? },
                StoredKindOwned::Date => ColumnKind::Date,
                StoredKindOwned::Time(on) => ColumnKind::Time(clock(*on)?),
                StoredKindOwned::Text => ColumnKind::Text,
                StoredKindOwned::Choice(choices) => ColumnKind::Choice(choices.iter().map(|c| Arc::from(c.as_str())).collect()),
                StoredKindOwned::Unknown(_) => return Err(newer()),
            };
            let role = match &c.role {
                StoredRoleOwned::Independent => Role::Independent,
                // a role only picks the first plot, so one of a newer version costs no column
                StoredRoleOwned::Measured | StoredRoleOwned::Unknown(_) => Role::Measured,
                StoredRoleOwned::ErrorOf(of) => Role::ErrorOf(of.clone()),
                StoredRoleOwned::Label => Role::Label,
            };
            Ok(Column {
                name: c.name.clone(),
                kind,
                unit: Unit::from(c.unit.as_str()),
                role,
            })
        });
        Columns::new(columns.collect::<Result<_, _>>()?)
    }

    /// Its conditions, checked as [Conditions::new] checks them.
    pub fn conditions(&self) -> Result<Conditions, DatasetError> {
        read_conditions(&self.conditions)
    }
}

impl StoredGridOwned {
    /// The grid in `run` of each quantity with its track.
    pub fn new(run: RunId, quantities: &[(Quantity, TrackId)], conditions: &Conditions) -> Self {
        let quantities = quantities.iter().map(|(q, track)| StoredQuantityOwned {
            name: q.name.clone(),
            unit: q.unit.symbol().to_owned(),
            track: *track,
        });
        Self {
            run,
            quantities: quantities.collect(),
            conditions: stored_conditions(conditions),
            note: String::new(),
        }
    }

    /// Its conditions, checked as [Conditions::new] checks them.
    pub fn conditions(&self) -> Result<Conditions, DatasetError> {
        read_conditions(&self.conditions)
    }
}

fn stored_conditions(conditions: &Conditions) -> Vec<StoredConditionOwned> {
    let stored = conditions.iter().map(|c| StoredConditionOwned {
        name: c.name.clone(),
        value: match &c.value {
            ConditionValue::Number { value, unit } => {
                StoredConditionValueOwned::Number(StoredNumberOwned { value: *value, unit: unit.symbol().to_owned() })
            }
            ConditionValue::Text(text) => StoredConditionValueOwned::Text(text.clone()),
        },
    });
    stored.collect()
}

fn read_conditions(stored: &[StoredConditionOwned]) -> Result<Conditions, DatasetError> {
    let conditions = stored.iter().map(|c| match &c.value {
        StoredConditionValueOwned::Number(n) => Ok(Condition::number(&c.name, n.value, &n.unit)),
        StoredConditionValueOwned::Text(text) => Ok(Condition::text(&c.name, text)),
        StoredConditionValueOwned::Unknown(_) => Err(newer()),
    });
    Conditions::new(conditions.collect::<Result<_, _>>()?)
}

/// The error of a value only a newer version reads.
fn newer() -> DatasetError {
    DatasetError::Damaged("a newer version wrote it".to_owned())
}

/// This crate's version, as cargo gives it.
fn crate_version() -> ww_version::VersionOwned {
    let part = |s: &str| s.parse::<u32>().expect("cargo gives a version in numbers");
    ww_version::VersionOwned::new(
        part(env!("CARGO_PKG_VERSION_MAJOR")),
        part(env!("CARGO_PKG_VERSION_MINOR")),
        part(env!("CARGO_PKG_VERSION_PATCH")),
    )
}
