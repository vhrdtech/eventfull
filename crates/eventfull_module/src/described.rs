//! The module level every contract mounts.

use std::sync::OnceLock;

use eventfull_module_api::{GrantedOwned, Module, PermissionKindOwned, ReportOwned, ShapeOwned};
use futures_lite::stream;
use tokio::sync::watch;
use wire_weaver::{
    CallContext,
    call::{Error, ItemStream},
};

/// Answers for the module with its shape. A module's type holds one and hands it out as the contract's module level.
#[derive(Debug)]
pub struct Described {
    shape: ShapeOwned,
    /// What the host said the person granted, once.
    granted: OnceLock<GrantedOwned>,
    /// The last report: a slow host misses those between.
    reports: watch::Sender<ReportOwned>,
}

impl Described {
    /// A module that says `shape` about itself.
    pub fn new(shape: ShapeOwned) -> Self {
        Self {
            shape,
            granted: OnceLock::new(),
            reports: watch::Sender::new(ReportOwned::default()),
        }
    }

    /// What it says.
    pub const fn shape(&self) -> &ShapeOwned {
        &self.shape
    }

    /// What the person granted, each kind as the shape asks for it. Nothing before the host said it.
    pub fn grants(&self) -> &[PermissionKindOwned] {
        self.granted.get().map_or(&[], |granted| &granted.permissions)
    }

    /// Tells the host what a long call does now. Any thread may call it.
    pub fn report(&self, report: ReportOwned) {
        self.reports.send_replace(report);
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and these answers are at hand"
)]
impl Module for Described {
    async fn shape(&self, _cx: &CallContext) -> Result<ShapeOwned, Error> {
        Ok(self.shape.clone())
    }

    async fn granted(&self, _cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        self.granted.set(granted).map_err(|_twice| Error::denied("the permissions were told before"))
    }

    async fn progress(&self, _cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        let reports = self.reports.subscribe();
        Ok(Box::pin(stream::unfold(reports, |mut reports| async move {
            reports.changed().await.ok()?;
            let report = reports.borrow_and_update().clone();
            Some((Ok(report), reports))
        })))
    }
}
