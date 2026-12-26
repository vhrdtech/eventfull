//! How a wait is timed.

use std::pin::Pin;
use std::time::Duration;

/// A wait, over once its time has passed.
pub type Wait = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Times the waits. A closure that gives a future is one, such as `tokio::time::sleep`.
pub trait Timer: Send + Sync + 'static {
    /// A wait of `time` from now on.
    fn after(&self, time: Duration) -> Wait;
}

impl<F, W> Timer for F
where
    F: Fn(Duration) -> W + Send + Sync + 'static,
    W: Future<Output = ()> + Send + 'static,
{
    fn after(&self, time: Duration) -> Wait {
        Box::pin(self(time))
    }
}
