//! What a request must be, checked on both sides, and what a drawing may name by it.

use eventfull_table_api::{
    Breach, InputOwned, KindOwned, NAME_MAX, Region, Stored, Tally, What, at_most, check_inputs, check_settings, require,
};

use crate::{
    ChartInfoOwned, ChartKind, Ground, GroundInfoOwned, Offered, OfferedTable, OnOwned, PANES_MAX, PROPERTIES_MAX, Property,
    PropertyInfoOwned, RequestOwned, TRACKS_MAX, VIEW_MAX, ViewOwned,
};

impl RequestOwned {
    /// Whether it is a request for the chart `info`: the tables and columns it needs, all its settings, and no more tracks
    /// and properties than it asks for. What the settings say is for the module to check.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &ChartInfoOwned) -> Result<(), Breach> {
        check_inputs(&self.tables, &info.inputs)?;
        check_settings(&self.settings, &info.settings)?;
        for table in &self.tables {
            let max = u32::MAX.into();
            require(table.rows <= max, Breach::TooMany { what: What::Row, has: table.rows, max })?;
        }
        let mut tally = Tally::default();
        at_most(What::Track, self.tracks.len(), TRACKS_MAX.min(info.tracks_max.into()))?;
        self.tracks.iter().try_for_each(|name| tally.text(What::Track, name, NAME_MAX))?;
        at_most(What::Property, self.properties.len(), PROPERTIES_MAX.min(info.properties_max.into()))?;
        self.properties.iter().try_for_each(|property| property.check(&mut tally))?;
        require(self.may_set || self.properties.is_empty(), Breach::Unfit(What::Property))?;
        match info.kind {
            ChartKind::Tile => require(self.grounds.is_empty(), Breach::Unfit(What::Ground))?,
            ChartKind::Overlay => {
                require(!self.grounds.is_empty(), Breach::TooFew(What::Ground))?;
                at_most(What::Ground, self.grounds.len(), PANES_MAX)?;
                require(!self.may_set, Breach::Unfit(What::Property))?;
            }
            ChartKind::Unknown(_) => return Err(Breach::Newer(What::Ground)),
        }
        let newer = |ground: &GroundInfoOwned| matches!(ground.on, OnOwned::Unknown(_));
        require(!self.grounds.iter().any(newer), Breach::Newer(What::Ground))?;
        self.view.check()
    }

    /// What a drawing for this request may name, given to `use_it`. `keys` are the app's keys of the things in it.
    ///
    /// The numbers of a table are `F64`, as they go in. Its other columns have no numbers to draw.
    pub fn offer<T>(&self, keys: &Keys, use_it: impl FnOnce(&Offered<'_>) -> T) -> T {
        let columns: Vec<Vec<Option<Stored>>> = self.tables.iter().map(stored).collect();
        let tables = self.tables.iter().zip(&columns).zip(&keys.tables);
        let tables: Vec<_> = tables
            .map(|((table, columns), key)| OfferedTable {
                key: *key,
                rows: u32::try_from(table.rows).unwrap_or(u32::MAX),
                columns,
            })
            .collect();
        let properties = self.properties.iter().zip(&keys.properties);
        let properties: Vec<_> = properties
            .map(|(of, key)| Property { key: *key, unit: &of.unit, min: of.min, max: of.max })
            .collect();
        let grounds: Vec<_> = self.grounds.iter().map(|of| Ground { on: of.on.as_on(), has_colours: of.has_colours }).collect();
        use_it(&Offered {
            tables: &tables,
            tracks: &keys.tracks,
            properties: &properties,
            may_set: self.may_set,
            grounds: &grounds,
        })
    }
}

/// The type of each column's numbers; none for other cells.
fn stored(table: &InputOwned) -> Vec<Option<Stored>> {
    let columns = table.columns.iter();
    columns
        .map(|column| match column.column.kind {
            KindOwned::Number { stored } => Some(stored),
            _ => None,
        })
        .collect()
}

/// The app's keys of what a request names, in the order of its lists. A module never sees them.
///
/// See [Offered] for what a key is of. Two tables of a request never have the same key, also when they are the same table
/// with other columns: a click names a column by its place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    /// Those of the tables.
    pub tables: Vec<u64>,
    /// Those of the tracks.
    pub tracks: Vec<u64>,
    /// Those of the properties.
    pub properties: Vec<u64>,
}

impl Keys {
    /// Each thing's place as its key: for a module, which checks its own drawing.
    pub fn places(request: &RequestOwned) -> Self {
        let places = |len: usize| (0..len as u64).collect();
        Self {
            tables: places(request.tables.len()),
            tracks: places(request.tracks.len()),
            properties: places(request.properties.len()),
        }
    }

    /// Whether there is a key for each thing of `request`, and no key twice in a list.
    ///
    /// # Errors
    ///
    /// There is not.
    pub fn check(&self, request: &RequestOwned) -> Result<(), Breach> {
        let lists = [
            (What::Table, &self.tables, request.tables.len()),
            (What::Track, &self.tracks, request.tracks.len()),
            (What::Property, &self.properties, request.properties.len()),
        ];
        for (what, keys, len) in lists {
            require(keys.len() == len, Breach::Unfit(what))?;
            let mut known = std::collections::BTreeSet::new();
            require(keys.iter().all(|key| known.insert(key)), Breach::Twice(what))?;
        }
        Ok(())
    }
}

impl PropertyInfoOwned {
    fn check(&self, tally: &mut Tally) -> Result<(), Breach> {
        tally.text(What::Property, &self.name, NAME_MAX)?;
        tally.unit(&self.unit)?;
        let is_range = self.min.is_finite() && self.max.is_finite() && self.min <= self.max;
        require(is_range, Breach::Number(What::Property))
    }
}

impl ViewOwned {
    fn check(&self) -> Result<(), Breach> {
        // NaN is not over 0
        let is_size = |v: f32| v > 0.0 && v <= VIEW_MAX;
        require(is_size(self.width) && is_size(self.height), Breach::Number(What::View))?;
        at_most(What::View, self.windows.len(), PANES_MAX)?;
        let mut known = std::collections::BTreeSet::new();
        for window in &self.windows {
            require(known.insert(window.pane), Breach::Twice(What::View))?;
            let is_region = |region: Region| region.from.is_finite() && region.to.is_finite() && region.from < region.to;
            let is_right = [window.x, window.y].into_iter().flatten().all(is_region);
            require(is_right, Breach::Number(What::View))?;
        }
        Ok(())
    }
}
