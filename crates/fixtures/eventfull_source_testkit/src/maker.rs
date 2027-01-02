//! How the tests make the source they check.

use std::sync::Arc;

use eventfull_marks_api::{At, CallId, May};
use eventfull_source::{CallGot, ViewSource};
use eventfull_store::Store;

/// Makes the source under test.
pub trait Maker {
    /// What it makes.
    type Rig: Rig;

    /// A source over `store` whose window may do what `may` says.
    fn make(&self, store: &Arc<Store>, may: May) -> Self::Rig;
}

/// A source, and the application beside the project.
pub trait Rig {
    /// The source.
    type Source: ViewSource;

    /// The source.
    fn source(&self) -> &Self::Source;

    /// Takes the source, for [Laid](eventfull_source::Laid) over it. The rig drives it on.
    fn shared(&self) -> Arc<Self::Source>;

    /// Lets everything under way arrive, and runs the questions.
    fn settle(&self);

    /// As [settle](Self::settle), but no question is worked on.
    fn settle_without_work(&self);

    /// The version now, as the window counts.
    fn at(&self) -> At;

    /// The next call that reached the application.
    fn call_came(&self) -> Option<(CallId, Vec<u8>)>;

    /// The application ends a call.
    fn end_call(&self, id: CallId, end: CallGot);
}
