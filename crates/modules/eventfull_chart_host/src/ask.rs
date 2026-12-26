//! What an app asks a picture of.

use std::sync::Arc;

use eventfull_chart_api::{ChartInfoOwned, GroundInfoOwned, Keys, PropertyInfoOwned, RequestOwned, Tables};
use eventfull_chart_draw::Grounds;
use eventfull_table_api::{CellsOwned, ValuesOwned};
use ve_chart as ve;

use crate::{Failure, Rights};

/// The rows of a table that goes to a module: a list of cells per column, as the request names them. They never change:
/// other rows are another ask.
pub type Rows = Arc<Vec<CellsOwned>>;

/// One picture to draw: the request, the rows, and the app's keys of what the picture may name.
#[derive(Debug, Clone)]
pub struct Ask {
    request: RequestOwned,
    keys: Keys,
    tables: Vec<Rows>,
    /// What clicks may set once a person allows it, with the keys. The request has it only then.
    properties: (Vec<PropertyInfoOwned>, Vec<u64>),
    /// The app's chart, for an overlay.
    under: Option<Arc<ve::Chart>>,
}

impl Ask {
    /// For `request`, with the rows of its `tables`. `keys` are the app's keys of its tables, tracks and properties. A key
    /// is never given to another thing, see [Offered](eventfull_chart_api::Offered).
    ///
    /// No click may set a property, and the module hears of none, until [allow](Self::allow) says so. The grounds come from
    /// [over](Self::over). What the request says of the right and the grounds is not taken.
    pub fn new(mut request: RequestOwned, mut keys: Keys, tables: Vec<Rows>) -> Self {
        let properties = (std::mem::take(&mut request.properties), std::mem::take(&mut keys.properties));
        let request = RequestOwned { may_set: false, grounds: Vec::new(), ..request };
        Self { request, keys, tables, properties, under: None }
    }

    /// For an overlay: layers over `chart`, which the app draws.
    #[must_use]
    pub fn over(mut self, chart: Arc<ve::Chart>) -> Self {
        let grounds = Grounds::of(&chart);
        let grounds = grounds
            .list()
            .iter()
            .map(|ground| GroundInfoOwned { on: ground.on.to_on(), has_colours: ground.has_colours });
        self.request.grounds = grounds.collect();
        self.under = Some(chart);
        self.allow(Rights::default())
    }

    /// The same with these rights. With both of them the module is told of the properties. Over a chart of the app no click
    /// sets anything. A [Tile](crate::Tile) puts its own rights here.
    #[must_use]
    pub fn allow(mut self, rights: Rights) -> Self {
        self.request.may_set = rights.may_set() && self.under.is_none();
        (self.request.properties, self.keys.properties) = if self.request.may_set {
            self.properties.clone()
        } else {
            Default::default()
        };
        self
    }

    /// What the module is asked.
    pub const fn request(&self) -> &RequestOwned {
        &self.request
    }

    /// The app's keys of what the request names.
    pub const fn keys(&self) -> &Keys {
        &self.keys
    }

    pub(crate) const fn under(&self) -> Option<&Arc<ve::Chart>> {
        self.under.as_ref()
    }

    pub(crate) fn tables(&self) -> &[Rows] {
        &self.tables
    }

    /// Whether the chart `info` takes it.
    pub(crate) fn check(&self, info: &ChartInfoOwned) -> Result<(), Failure> {
        self.request.check(info).map_err(Failure::request)?;
        self.keys.check(&self.request).map_err(Failure::request)?;
        if self.tables.len() == self.request.tables.len() {
            Ok(())
        } else {
            Err(Failure::request("there are not the rows of as many tables as it names"))
        }
    }
}

/// The numbers of the tables, as they went to the module.
impl Tables for Ask {
    fn column(&self, table: u64, column: u16) -> Option<ValuesOwned> {
        let at = self.keys.tables.iter().position(|key| *key == table)?;
        let cells = self.tables.get(at)?.get(usize::from(column))?;
        cells.as_numbers().is_some().then(|| cells.values.clone())
    }
}
