//! Settings of the honest modules.

use eventfull_step_module::Group;
use shrink_wrap::prelude::*;

/// Settings of the step that multiplies.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct ScaleSettings {
    /// What each number is multiplied with.
    pub factor: f64,
}

impl Default for ScaleSettings {
    fn default() -> Self {
        Self { factor: 2.0 }
    }
}

impl Group for ScaleSettings {
    const ID: &'static str = "tech.vhrd.trial-steps.scale";
    const LABEL: &'static str = "Scale";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::ScaleSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        if self.factor.is_finite() {
            Ok(())
        } else {
            Err(("factor", "The factor is not a number.".to_owned()))
        }
    }
}

/// Settings of the reader of counts.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct CountsSettings {
    /// Which byte of a count comes first.
    pub order: Order,
}

/// Settings of the reader of takes. They change how it works, never what comes out.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct TakesSettings {
    /// The samples it reads and writes at once.
    pub batch: u32,
}

impl Default for TakesSettings {
    fn default() -> Self {
        Self { batch: 4096 }
    }
}

impl Group for TakesSettings {
    const ID: &'static str = "tech.vhrd.trial-takes.work";
    const LABEL: &'static str = "Work";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::TakesSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        if self.batch > 0 {
            Ok(())
        } else {
            Err(("batch", "A batch has at least one sample.".to_owned()))
        }
    }
}

/// Which byte of a number comes first.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum Order {
    /// The lowest.
    #[default]
    LowFirst,
    /// The highest.
    HighFirst,
}

impl Group for CountsSettings {
    const ID: &'static str = "tech.vhrd.trial-readers.counts";
    const LABEL: &'static str = "Counts";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::CountsSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        match self.order {
            Order::Unknown(_) => Err(("order", "This version does not know the choice.".to_owned())),
            Order::LowFirst | Order::HighFirst => Ok(()),
        }
    }
}
