//! A format an export is written in.

use std::io::{Seek, Write};

use crate::{ExportError, Head, Loss, Options, Rows};

/// Where a format writes: a file, or a buffer.
pub trait Output: Write + Seek + Send {}

impl<T: Write + Seek + Send> Output for T {}

/// The options a format uses; a window shows the others off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per option of Options")]
pub struct Uses {
    /// [Options::separator].
    pub separator: bool,
    /// [Options::decimal].
    pub decimal: bool,
    /// [Options::line_end].
    pub line_end: bool,
    /// [Options::units].
    pub units: bool,
    /// [Options::time].
    pub time: bool,
    /// [Options::decimals].
    pub decimals: bool,
    /// [Options::provenance].
    pub provenance: bool,
}

impl Uses {
    /// No option, as a format of samples: they are written as recorded.
    pub const NONE: Self = Self {
        separator: false,
        decimal: false,
        line_end: false,
        units: false,
        time: false,
        decimals: false,
        provenance: false,
    };
}

/// What a format is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatInfo {
    /// Its name in commands, such as `csv`.
    pub id: &'static str,
    /// Its name for a person, such as `CSV`.
    pub label: &'static str,
    /// What it is good for, a sentence.
    pub about: &'static str,
    /// The extension of its files, without the dot.
    pub extension: &'static str,
    /// The options it uses.
    pub uses: Uses,
}

/// A format a table is written in.
pub trait Format: Send + Sync {
    /// What it is.
    fn info(&self) -> &'static FormatInfo;

    /// What it will not hold exactly of a table under `head`, written as `options` say.
    fn losses(&self, head: &Head, options: &Options) -> Vec<Loss>;

    /// Writes `head` to `out`, ready for the rows.
    ///
    /// # Errors
    ///
    /// Whatever `out` refuses, and a table the format cannot hold.
    fn begin<'a>(&self, head: &'a Head, options: Options, out: Box<dyn Output + 'a>) -> Result<Box<dyn TableWriter + 'a>, ExportError>;
}

/// A table being written.
pub trait TableWriter {
    /// Writes the next rows.
    ///
    /// # Errors
    ///
    /// Whatever the output refuses, and more rows than the format holds.
    fn rows(&mut self, rows: &Rows) -> Result<(), ExportError>;

    /// Writes what ends the file.
    ///
    /// # Errors
    ///
    /// Whatever the output refuses.
    fn finish(self: Box<Self>) -> Result<(), ExportError>;
}
