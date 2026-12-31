//! The module level every contract mounts.

use std::sync::OnceLock;

use eventfull_module_api::{GrantedOwned, Module, PermissionKindOwned, ReportOwned, ShapeOwned};
use wire_weaver::{
    CallContext,
    call::{Error, ItemStream},
};

use crate::long::{LongCalls, LongWork};

/// Answers for the module with its shape. A module's type holds one and hands it out as the contract's module level.
///
/// It also has what the person [granted](Self::grants), and runs [long work](Self::long) beside the link.
#[derive(Debug)]
pub struct Described {
    shape: ShapeOwned,
    /// What the host said the person granted, once.
    granted: OnceLock<GrantedOwned>,
    long: LongCalls,
}

impl Described {
    /// A module that says `shape` about itself.
    pub fn new(shape: ShapeOwned) -> Self {
        Self { shape, granted: OnceLock::new(), long: LongCalls::new() }
    }

    /// What it says.
    pub const fn shape(&self) -> &ShapeOwned {
        &self.shape
    }

    /// What the person granted, each kind as the shape asks for it. Nothing before the host said it, which it does once, before any
    /// call of the contract.
    ///
    /// A module is not started without the permissions its shape requires. For each other one, look here before the work that needs
    /// it, and do without: the system refuses what was not granted, whatever the module does.
    ///
    /// ```
    /// use eventfull_module::Described;
    /// use eventfull_module_api::PermissionKindOwned;
    ///
    /// /// Whether rows may wait in a file. Else they stay in memory, and fewer are taken at once.
    /// fn may_write(module: &Described) -> bool {
    ///     module.grants().iter().any(|kind| matches!(kind, PermissionKindOwned::TemporaryFiles(_)))
    /// }
    /// ```
    pub fn grants(&self) -> &[PermissionKindOwned] {
        self.granted.get().map_or(&[], |granted| &granted.permissions)
    }

    /// Runs the `work` of a long call on a thread of its own and gives its result.
    ///
    /// Meanwhile the module's link goes on: other calls are answered, and a cancel arrives.
    ///
    /// ```no_run
    /// # use eventfull_module::Described;
    /// # use eventfull_module_api::ReportOwned;
    /// # use std::sync::Arc;
    /// # async fn call(module: &Described, rows: Arc<Vec<u64>>) -> u64 {
    /// module
    ///     .long(move |work| {
    ///         let mut sum = 0_u64;
    ///         for (n, part) in rows.chunks(10_000).enumerate() {
    ///             if work.is_cancelled() {
    ///                 break;
    ///             }
    ///             sum = part.iter().fold(sum, |sum, row| sum.wrapping_add(*row));
    ///             work.report(ReportOwned { text: format!("Part {n}"), done: None });
    ///         }
    ///         sum
    ///     })
    ///     .await
    /// # }
    /// ```
    ///
    /// - **Reports** come from the work itself, with [LongWork::report], and never from a timer beside it. The app ends a module that
    ///   reports nothing for the contract's limit of a call. A timer would go on while the work is stuck, and only say what the app
    ///   knows anyway: that the process is there.
    /// - **Cancel.** This future dropped, [LongWork::is_cancelled] says so. That is all: the work returns by itself, soon.
    /// - **One at a time.** A second long call waits until the first one's work has returned, a cancelled one's too. So work that never
    ///   asks [LongWork::is_cancelled] holds up the next call, and the app ends the module.
    /// - **A panic** in the work ends the module, as [run](crate::run) says of a panic in a call, also after a cancel and when a
    ///   task of your own made the call.
    /// - **The end.** When the app closes the input, the program ends without a wait for the work. A file is written beside and renamed
    ///   when it is whole.
    ///
    /// The work borrows nothing: what it shares with the module is in an `Arc`.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on, or when the work panics.
    pub async fn long<T: Send + 'static>(&self, work: impl FnOnce(&LongWork) -> T + Send + 'static) -> T {
        self.long.run(work).await
    }

    /// Tells the host what a call does now that waits more than it computes, and so needs no [thread of its own](Self::long).
    ///
    /// The kit sends the newest report, 20 a second at most, to those who listen. A report nobody listens to is lost. Any thread may
    /// call it. The kit can't tell which call it is of, so end with no report in the last 50 ms before the answer: it could show at the
    /// next call. [LongWork::report] has no such limit.
    pub fn report(&self, report: ReportOwned) {
        self.long.report(report);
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
        Ok(self.long.reports())
    }

    async fn settled(&self, _cx: &CallContext) -> Result<(), Error> {
        self.long.settled().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use eventfull_module_api::NeedsOwned;
    use futures_lite::future::block_on;
    use wire_weaver::call::ErrorKind;

    use super::*;

    #[test]
    fn the_grants_are_told_once() {
        block_on(async {
            let module = Described::new(ShapeOwned {
                module: "tech.vhrd.test".into(),
                label: "Test".into(),
                version: "1.0.0".into(),
                licence: "MIT".into(),
                serves: vec![],
                groups: vec![],
                needs: NeedsOwned::default(),
                entries: vec![],
            });
            let cx = CallContext::local();
            assert!(module.grants().is_empty(), "before the host said it");
            let gpu = GrantedOwned { permissions: vec![PermissionKindOwned::Gpu] };
            module.granted(&cx, gpu).await.expect("the first time");
            let network = GrantedOwned { permissions: vec![PermissionKindOwned::Network] };
            let error = module.granted(&cx, network).await.expect_err("the second time");
            assert_eq!(error.kind(), ErrorKind::Denied);
            assert_eq!(module.grants(), [PermissionKindOwned::Gpu], "the first ones stay");
        });
    }
}
