//! What a module says about its charts.

use eventfull_module_api::Shape;
#[cfg(feature = "std")]
use eventfull_table_api::InputInfoOwned;
use eventfull_table_api::entry::{self, Entry, EntryPart, ensure};
use eventfull_table_api::{EntriesError, InputInfo, is_text};
use shrink_wrap::prelude::*;

use crate::{CONTRACT, PROPERTIES_MAX, TRACKS_MAX};

/// The charts of a module, as its shape carries them. [Charts::of] reads and checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Charts<'i> {
    /// Each chart once, 1 to [ENTRIES_MAX](eventfull_table_api::ENTRIES_MAX).
    pub charts: RefVec<'i, ChartInfo<'i>>,
}

/// One chart: what an app shows of it, and what it draws from.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ChartInfo<'i> {
    /// Its id, unique in the module: `ladder`.
    pub id: &'i str,
    /// Its name in a menu.
    pub label: &'i str,
    /// What it shows and when it misleads, as a sentence or two.
    pub about: &'i str,
    /// The group of the menu it is in: `Protocols`. Charts of several modules with the same text are together.
    pub menu: &'i str,
    /// The ids of the settings groups it reads. The shape describes them.
    pub settings: RefVec<'i, &'i str>,
    /// Whether it is a picture of its own or lies on one of the app.
    pub kind: ChartKind,
    /// The tables it draws from. None at all where the settings say everything.
    pub inputs: RefVec<'i, InputInfo<'i>>,
    /// How many tracks of the timeline its clicks may show, which a person picks. 0: it is told of none.
    pub tracks_max: u16,
    /// How many properties of devices its clicks may set, which a person picks. 0: it is told of none. An overlay has
    /// none.
    pub properties_max: u16,
}

/// Whether a chart is a picture of its own.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum ChartKind {
    /// A picture in a tile of its own: it sends [Drawn::Chart](crate::Drawn::Chart).
    Tile,
    /// Layers over a chart that the app draws: it sends [Drawn::Overlay](crate::Drawn::Overlay).
    Overlay,
}

impl<'i> Charts<'i> {
    /// The charts a module's checked shape names, checked too. Every settings group they name is in the shape.
    ///
    /// # Errors
    ///
    /// The module serves no charts, or the first thing that is wrong with them.
    pub fn of(shape: &Shape<'i>) -> Result<Self, EntriesError> {
        let charts = Self::read(entry::about(shape, &CONTRACT)?)?;
        for (at, chart) in charts.charts.iter().enumerate() {
            chart?.entry().check_groups(at, shape)?;
        }
        Ok(charts)
    }

    /// The charts in `bytes`, checked: every entry decodes, counts and lengths are within the limits, names have their
    /// forms and texts are safe to show.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, EntriesError> {
        entry::check_size(bytes, 1)?;
        let charts = Charts::from_ww_bytes(bytes)?;
        entry::check_size(bytes, charts.charts.len())?;
        for (at, chart) in charts.charts.iter().enumerate() {
            let chart = chart?;
            chart.check(at)?;
            for earlier in charts.charts.iter().take(at) {
                if earlier?.id == chart.id {
                    return Err(EntriesError::Twice { at });
                }
            }
        }
        Ok(charts)
    }
}

impl<'i> ChartInfo<'i> {
    const fn entry(&self) -> Entry<'_, 'i> {
        Entry {
            id: self.id,
            label: self.label,
            about: self.about,
            settings: &self.settings,
        }
    }

    fn check(&self, at: usize) -> Result<(), EntriesError> {
        self.entry().check(at)?;
        ensure(is_text(self.menu, eventfull_module_api::LABEL_MAX), at, EntryPart::Menu)?;
        entry::check_inputs(&self.inputs, at)?;
        let may_have_properties = match self.kind {
            ChartKind::Tile => true,
            ChartKind::Overlay => self.properties_max == 0,
            ChartKind::Unknown(_) => false,
        };
        let is_right =
            may_have_properties && usize::from(self.tracks_max) <= TRACKS_MAX && usize::from(self.properties_max) <= PROPERTIES_MAX;
        ensure(is_right, at, EntryPart::Offered)
    }
}
