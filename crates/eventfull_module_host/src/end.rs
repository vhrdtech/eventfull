//! A running module: a time limit on each call, and its end with everything it started.

use std::fmt;
use std::process::ExitStatus;
use std::time::Duration;

/// The bytes of standard error kept of a module, the last ones.
pub const SAID_MAX: usize = 64 << 10;

/// A started module. Dropped without [end](Self::end), it is killed with everything it started.
#[derive(Debug)]
pub struct Running {
    // TODO(MOD-4): the process, its group or job, its standard error, its working folder
    /// How long it may take to end by itself.
    exit_max: Duration,
}

impl Running {
    /// Waits for `call`, named `name` in messages, at most `limit`.
    ///
    /// # Errors
    ///
    /// The module took longer or ended meanwhile. Then it is killed, and this gives how. Nothing can be called after.
    pub async fn call<T>(&mut self, name: &'static str, limit: Duration, call: impl Future<Output = T>) -> Result<T, Box<Ended>> {
        // TODO(MOD-4): races the call with its limit and with the end of the process
        let _ = (name, limit);
        Ok(call.await)
    }

    /// Ends the module: closes its input, waits for as long as its contract gives, then kills what is left of it and
    /// of the programs it started. A contract's safe stop is a [call](Self::call) the contract's host makes before.
    #[expect(clippy::unused_async, clippy::unused_async_trait_impl, reason = "MOD-4 writes it")]
    pub async fn end(self) -> Ended {
        // TODO(MOD-4): the whole of it
        let _ = self.exit_max;
        Ended { reason: EndReason::Asked, status: None, said: String::new() }
    }

    /// What the module wrote to standard error so far, at most the last [SAID_MAX] bytes, without control characters.
    pub fn said(&self) -> String {
        // TODO(MOD-4): the kept bytes as text
        String::new()
    }
}

/// How a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ended {
    /// Why.
    pub reason: EndReason,
    /// What the system says of the process. `None`: it could not be asked.
    pub status: Option<ExitStatus>,
    /// What it wrote to standard error, as [Running::said].
    pub said: String,
}

/// Why a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndReason {
    /// The host asked, and it ended by itself in time.
    Asked,
    /// The host asked, and it had to be killed.
    Killed,
    /// A call took longer than its limit.
    OutOfTime {
        /// The call.
        call: &'static str,
        /// Its limit.
        limit: Duration,
    },
    /// It ended while the host still needed it: a crash, or a limit of the system.
    ByItself,
    /// It answered with another shape than the person allowed.
    OtherShape,
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.reason {
            EndReason::Asked => f.write_str("the module ended"),
            EndReason::Killed => f.write_str("the module did not end by itself and was killed"),
            EndReason::OutOfTime { call, limit } => {
                write!(f, "the module did not answer {call} within {} ms and was ended", limit.as_millis())
            }
            EndReason::ByItself => match self.status {
                Some(status) => write!(f, "the module ended by itself: {status}"),
                None => f.write_str("the module ended by itself"),
            },
            EndReason::OtherShape => f.write_str("the module says something else about itself than its shape file, and was ended"),
        }
    }
}

impl std::error::Error for Ended {}
