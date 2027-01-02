//! The most of everything that one side takes from the other.

use exact_units::units::Item;
use exact_units::{Bytes, Count, Fixed};

/// A message: 1 MiB. Each part of an answer is cut to fit.
pub const MESSAGE_MAX: Bytes<u32> = Fixed::new(1 << 20);
/// What a home sends before the window says that it took some: 4 MiB, a tenth of a second at 300 Mbit/s.
pub const ON_THE_WAY_MAX: Bytes<u32> = Fixed::new(4 << 20);
/// Messages that came before one they follow, kept until it comes. More of them, and the link is broken.
pub const AHEAD_MAX: usize = 64;

/// The contracts that a [Hello](crate::Hello) names.
pub const CONTRACTS_MAX: usize = 8;
/// The name of a contract, in bytes.
pub const NAME_MAX: usize = 64;
/// The views of one window, each with its own asks.
pub const VIEWS_MAX: usize = 8;
/// The asks of one view.
pub const ASKS_MAX: usize = 1024;
/// The asks of one window that are not answered yet, in bytes of their messages. An ask past it is refused.
pub const ASKS_BYTES_MAX: usize = 8 << 20;

/// The lanes that one ask names.
pub const LANES_MAX: usize = 1024;
/// The projects that one ask keeps apart.
pub const APART_MAX: usize = 64;
/// The clocks that one ask names.
pub const CLOCKS_MAX: usize = 1024;
/// The ranges of one ask, on all its clocks together.
pub const RANGES_MAX: usize = 1024;
/// The runs that one ask names.
pub const RUNS_MAX: usize = 1024;
/// The type definitions that one ask names.
pub const BUNDLES_MAX: usize = 256;
/// The hash of a type definition, in bytes.
pub const HASH_MAX: usize = 64;

/// The rows that one answer gives of a list. Past them it is cut, and another ask goes on after its last row.
pub const ROWS_MAX: Count<Item, u32> = Fixed::new(64 << 10);
/// The items that one answer gives of all its lanes.
pub const ITEMS_MAX: Count<Item, u32> = Fixed::new(64 << 10);
/// The rows or items of one page.
pub const PAGE_ROWS_MAX: usize = 4096;
/// The first bytes of an item that a lane needs for its text, when an ask does not say otherwise.
pub const HEAD_BYTES: Bytes<u32> = Fixed::new(256);
/// The lanes that one row of a run names. What is left out is counted.
pub const SHOWS_MAX: usize = 1024;
/// One row, one item or one type definition as it travels: three quarters of a message. A larger one is told by its size.
pub const ROW_BYTES_MAX: Bytes<u32> = Fixed::new(768 << 10);

/// The tracks, or the runs, that one [News](crate::News) names. More of them, and it says that any may have moved.
pub const MOVED_MAX: usize = 1024;

/// A question as text, in bytes.
pub const QUESTION_MAX: usize = 64 << 10;
/// The answer to an ask or to a question, in bytes of all its parts. The answer to an ask is cut there.
pub const ANSWER_MAX: usize = 16 << 20;
/// Questions of one window that are not answered yet.
pub const QUESTIONS_MAX: usize = 2;
/// What a window sends in one call, in bytes.
pub const CALL_MAX: usize = 256 << 10;
/// What a call answers, in bytes.
pub const CALLED_MAX: usize = 256 << 10;
/// Calls of one window that are not answered yet.
pub const CALLS_MAX: usize = 64;
