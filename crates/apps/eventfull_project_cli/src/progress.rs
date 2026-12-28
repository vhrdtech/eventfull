//! How far a long command is, on stderr: a line kept up to date on a terminal, else a line a step.

use std::io::{IsTerminal as _, Write as _};
use std::time::{Duration, Instant};

/// The line is written this often on a terminal.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

pub(crate) struct Progress {
    live: bool,
    told: Option<Instant>,
}

impl Progress {
    pub(crate) fn new() -> Self {
        Self { live: std::io::stderr().is_terminal(), told: None }
    }

    /// Whether a line is kept up to date.
    pub(crate) const fn is_live(&self) -> bool {
        self.live
    }

    /// Shows `text` on a terminal, unless something was shown a moment ago.
    pub(crate) fn often(&mut self, text: impl FnOnce() -> String) {
        if self.live && self.told.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
            self.now(&text());
        }
    }

    /// Shows `text`.
    pub(crate) fn now(&mut self, text: &str) {
        self.told = Some(Instant::now());
        // progress that can't be shown stops nothing
        let mut err = std::io::stderr().lock();
        let _shown = if self.live {
            write!(err, "\r\x1b[K{text}").and_then(|()| err.flush())
        } else {
            writeln!(err, "{text}")
        };
    }

    /// Clears the line.
    pub(crate) fn done(&self) {
        if self.live {
            let _shown = write!(std::io::stderr().lock(), "\r\x1b[K");
        }
    }
}
