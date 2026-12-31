//! What the messages of a pipeline hold at most. Lengths are in bytes.

/// The inputs of a pipeline, and its outputs.
pub const PORTS_MAX: usize = 64;
/// The kinds of track one input takes.
pub const TAKES_MAX: usize = 64;
/// The tracks that go into one job.
pub const TRACKS_IN_MAX: usize = 1024;
/// The tracks that come out of one job, those that appear while it runs among them.
pub const TRACKS_OUT_MAX: usize = 1024;
/// The notes of a plan.
pub const NOTES_MAX: usize = 64;
/// What the app opens for one source.
pub const OPENS_MAX: usize = 8;
/// The clocks of a source.
pub const CLOCKS_MAX: usize = 64;
/// The options of one opener, such as a capture filter.
pub const OPEN_OPTIONS_MAX: usize = 64 << 10;
/// The bytes of one [Opened::Bytes](crate::Opened::Bytes): with its head it fits the credit many times.
pub const OPENED_BYTES_MAX: usize = 64 << 10;
/// The name of a field in a settings group.
pub const FIELD_MAX: usize = 128;
