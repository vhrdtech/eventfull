//! The most a message of the contract may hold. Both sides check it. Lengths of texts are in bytes.

/// The formats of one module.
pub const FORMATS_MAX: usize = 64;
/// The extensions a format names.
pub const EXTENSIONS_MAX: usize = 8;
/// An extension or the suffix of a file's name.
pub const NAME_PART_MAX: usize = 64;
/// A format's sentence about itself.
pub const FORMAT_ABOUT_MAX: usize = 300;
/// A media type.
pub const MEDIA_TYPE_MAX: usize = 128;
/// The facts of an export, and of each of its tracks.
pub const FACTS_MAX: usize = 256;
/// The tracks of one export.
pub const TRACKS_MAX: usize = 1024;
/// The parts of runs that the samples of one track come from.
pub const INPUTS_MAX: usize = 1024;
/// The calls of `give` that may wait at once in one export.
pub const GIVES_MAX: u32 = 2;
/// The bytes of all pieces an honest module gives in one answer to `give`. More is allowed, up to [STEP_BYTES_MAX].
///
/// Two answers of this size under way carry more than larger ones do.
pub const GIVE_BYTES: usize = 512 << 10;
/// The columns of a table, and the channels, buses or signals of a track.
pub const COLUMNS_MAX: usize = 1024;
/// The files one export makes.
pub const FILES_MAX: usize = 16;
/// The losses one answer names.
pub const LOSSES_MAX: usize = 4096;
/// The sentence of a loss or of an error.
pub const SENTENCE_MAX: usize = 1000;
/// The data of one block, counted as `DataOwned::size` does.
pub const BLOCK_BYTES_MAX: usize = 1 << 20;
/// The bytes of all pieces of one step.
pub const STEP_BYTES_MAX: usize = 1 << 20;
