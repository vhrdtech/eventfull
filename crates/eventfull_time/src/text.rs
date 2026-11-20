//! Formatted text appended to a `String` in place, with no copy and no `Result` to handle.

use alloc::string::String;
use core::fmt::{Arguments, Write as _};

/// Appends formatted text to a string in place: the method behind [push_fmt!](crate::push_fmt).
pub trait PushArgs {
    /// Appends `args`, formatted.
    fn push_args(&mut self, args: Arguments<'_>);
}

impl PushArgs for String {
    fn push_args(&mut self, args: Arguments<'_>) {
        self.write_fmt(args).expect("a String's fmt::Write never returns an error");
    }
}

/// Appends formatted text to a `String` or a `&mut String`, as `write!` does, without its `Result`.
///
/// ```
/// let mut s = String::from("x = ");
/// eventfull_time::push_fmt!(s, "{}", 42);
/// assert_eq!(s, "x = 42");
/// ```
#[macro_export]
macro_rules! push_fmt {
    ($s:expr, $($arg:tt)*) => {{
        use $crate::PushArgs as _;
        $s.push_args(::core::format_args!($($arg)*))
    }};
}
