//! The module level every contract mounts.

use eventfull_module_api::{Module, ShapeOwned};
use wire_weaver::{CallContext, call::Error};

/// Answers for the module with its shape. A module's type holds one and hands it out as the contract's module level.
#[derive(Debug, Clone, PartialEq)]
pub struct Described {
    shape: ShapeOwned,
}

impl Described {
    /// A module that says `shape` about itself.
    pub const fn new(shape: ShapeOwned) -> Self {
        Self { shape }
    }

    /// What it says.
    pub const fn shape(&self) -> &ShapeOwned {
        &self.shape
    }
}

impl Module for Described {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the shape is at hand"
    )]
    async fn shape(&self, _cx: &CallContext) -> Result<ShapeOwned, Error> {
        Ok(self.shape.clone())
    }
}
