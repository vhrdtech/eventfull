//! What a reader holds beside the limits every table has.

use core::time::Duration;

/// The first bytes of a file a host shows to every reader.
pub const HEAD_BYTES_MAX: usize = 64 << 10;
/// The name of a file.
pub const FILE_NAME_MAX: usize = 255;
/// The file extensions of one reader.
pub const EXTENSIONS_MAX: usize = 32;
/// A file extension.
pub const EXTENSION_MAX: usize = 32;
/// The byte patterns one reader knows files by.
pub const SIGNATURES_MAX: usize = 32;
/// The bytes of one such pattern.
pub const SIGNATURE_BYTES_MAX: usize = 64;
/// The bytes a module asks for at once.
pub const ASK_BYTES_MAX: u32 = 1 << 20;
/// How often a module may read a whole file, all it asks for counted together.
pub const PASSES_MAX: u64 = 16;
/// What it may ask for besides, so that a small file can be read in small pieces.
pub const ASKED_FREE_MAX: u64 = 16 << 20;
/// What the smallest question counts for.
pub const ASK_COST_MIN: u64 = 4 << 10;
/// The axes of a grid.
pub const AXES_MAX: usize = 31;
/// The places of all listed axes of one message.
pub const PLACES_MAX: usize = 64 << 10;
/// The recordings of one file.
pub const RECORDINGS_MAX: usize = 256;
/// The bytes of one text of a bank of digital signals: the name of a signal or a scope, its kind, the name of a value.
pub const SIGNAL_TEXT_MAX: usize = 1024;
/// The bytes of the value that tells programs of a recording.
pub const ABOUT_BYTES_MAX: usize = 64 << 10;
/// How many frames ahead of those taken a module may wait for. The feed's window holds no more, as each has a byte.
pub const ROOM_FRAMES_MAX: u64 = eventfull_feed_api::OUTPUT_WINDOW.value as u64;
/// How long a host waits for the next frame of a module that waits for it to take more.
pub const FRAME_WAIT_MAX: Duration = Duration::from_secs(10);
/// What a reader names as left out in one message.
pub const LEFT_OUT_MAX: usize = 1024;
