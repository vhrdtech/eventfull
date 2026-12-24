//! What the hostile module does wrong before it serves.
//!
//! A module gets no argument and no environment, and the host runs a private copy of the program file alone. So the mode is in
//! that file: its last bytes, after the end of the program. Linux and Windows ignore them. On a Mac with Apple silicon they break
//! the program's signature, so these tests are only built there.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// What stands before the mode's name.
const BEFORE: &str = "\nmodule_hostile mode=";
/// What stands after it, at the very end of the file.
const AFTER: &str = "\n";
/// The most bytes a mode takes at the end of the file.
const TAIL_MAX: u64 = 64;

/// What `module_hostile` does before it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Ends at once, with a text on standard error.
    Exit,
    /// Never answers.
    Silent,
    /// Writes random bytes to its output.
    Garbage,
    /// Answers the preamble, then says that a message of 4 GiB comes.
    Long,
    /// Serves, and says something else about itself than its shape file.
    OtherShape,
    /// Serves, and writes to standard error without end.
    Flood,
    /// Writes `started.txt` in its working folder, then serves.
    Started,
}

impl Mode {
    /// Every mode.
    pub const ALL: [Self; 7] = [
        Self::Exit,
        Self::Silent,
        Self::Garbage,
        Self::Long,
        Self::OtherShape,
        Self::Flood,
        Self::Started,
    ];

    /// Its name in the file.
    const fn name(self) -> &'static str {
        match self {
            Self::Exit => "exit",
            Self::Silent => "silent",
            Self::Garbage => "garbage",
            Self::Long => "long",
            Self::OtherShape => "other-shape",
            Self::Flood => "flood",
            Self::Started => "started",
        }
    }

    /// Puts the mode at the end of `program`, a copy of `module_hostile` that does not run yet.
    ///
    /// # Errors
    ///
    /// The file can't be written.
    pub fn append(self, program: &Path) -> io::Result<()> {
        let mut file = OpenOptions::new().append(true).open(program)?;
        file.write_all(format!("{BEFORE}{}{AFTER}", self.name()).as_bytes())
    }

    /// The mode at the end of `program`. `None`: it has none, so it serves like an honest module.
    ///
    /// # Errors
    ///
    /// The file can't be read.
    pub fn of(program: &Path) -> io::Result<Option<Self>> {
        let mut file = File::open(program)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(TAIL_MAX)))?;
        let mut tail = vec![];
        file.take(TAIL_MAX).read_to_end(&mut tail)?;
        Ok(Self::ALL
            .into_iter()
            .find(|mode| tail.ends_with(format!("{BEFORE}{}{AFTER}", mode.name()).as_bytes())))
    }
}
