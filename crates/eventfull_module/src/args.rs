//! What a module's program is asked to do.

use std::ffi::OsString;
use std::fmt;

/// What a module's program does, from its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// No argument: serve the contract on standard input and output until the app closes them.
    Serve,
    /// `--shape`: write the shape file beside the program and end. On Linux a link to the program is followed first.
    WriteShape,
    /// `--check-shape`: end with a failure when the shape file beside the program is missing or out of date.
    CheckShape,
}

impl Command {
    /// The command of `args`, the program's arguments without its name.
    ///
    /// # Errors
    ///
    /// An argument that is not one of the above, or more than one.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, ArgsError> {
        let mut args = args.into_iter();
        let Some(first) = args.next() else {
            return Ok(Self::Serve);
        };
        if let Some(second) = args.next() {
            return Err(ArgsError { arg: second });
        }
        match first.to_str() {
            Some("--shape") => Ok(Self::WriteShape),
            Some("--check-shape") => Ok(Self::CheckShape),
            _ => Err(ArgsError { arg: first }),
        }
    }
}

/// An argument no module has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgsError {
    /// The argument.
    pub arg: OsString,
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unexpected argument {:?}: a module takes none, --shape or --check-shape", self.arg)
    }
}

impl std::error::Error for ArgsError {}
