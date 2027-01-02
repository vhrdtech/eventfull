//! What an application does with a [Store], in a crate that leaves the compiler's `recursion_limit` at its default.
//!
//! The compiler proves that a store is `Send` and `Sync` in the crate that needs it, through every private field, and
//! rustdoc does so for each public type that holds one. A proof nested too deep fails here (E0275), not in an application.

use std::sync::Arc;
use std::thread::JoinHandle;

use eventfull_store::{RunOpener, RunWriter, Store, StoreError, Timeline};

/// An application's state with its store in it.
pub struct App {
    /// The project it shows
    pub store: Arc<Store>,
}

/// What an application holds of its store beside it.
pub struct Handles {
    /// The run it records
    pub run: RunWriter,
    /// Opens runs beside the thread that draws
    pub opener: RunOpener,
    /// What it draws
    pub timeline: Arc<Timeline>,
}

const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send_sync::<Store>();
    assert_send_sync::<App>();
    assert_send_sync::<Handles>();
};

/// Close `store` on a thread of its own.
pub fn close_beside(store: Store) -> JoinHandle<Result<(), StoreError>> {
    std::thread::spawn(move || store.close())
}
