//! The memory of a program held from outside, where the system has no limit for it (macOS): its size is looked at a few
//! times a second, and whoever started it ends one past the limit.
//!
//! The system's own programs tell the size: asking the kernel takes `unsafe`. `ps` tells what lies in memory, and
//! `footprint` also what the system compressed or swapped out. The larger of the two counts; where one tells nothing,
//! the other one. Between two looks a program can grow past the limit, by what it fills in that time. A program that it
//! started has a size of its own, which nobody looks at.

use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use exact_units::Bytes;

/// How often the size is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// `footprint` is asked at every so many looks: it takes longer than `ps`, and the system compresses little at a time.
const FOOTPRINT_EVERY: usize = 5;
/// The line of `footprint` with the size.
const FOOTPRINT: &str = "phys_footprint:";

/// Looks at the memory of a program until `over` closes. `true`: it has more than `max` and must be ended. So must one that
/// runs and whose size nobody tells: a program without a limit does not go on.
///
/// `program` gives the process id, and `None` once the program ended.
pub fn grows_past(max: Bytes<u64>, program: impl Fn() -> Option<u32>, over: &Receiver<()>) -> bool {
    let mut look = 0_usize;
    grows_past_by(max, program, over, |program| {
        let compressed = if look.is_multiple_of(FOOTPRINT_EVERY) {
            footprint(program)
        } else {
            None
        };
        look = look.wrapping_add(1);
        resident(program).max(compressed)
    })
}

/// [grows_past], where `size` tells the size; `None` when nobody does.
fn grows_past_by(
    max: Bytes<u64>,
    program: impl Fn() -> Option<u32>,
    over: &Receiver<()>,
    mut size: impl FnMut(u32) -> Option<Bytes<u64>>,
) -> bool {
    while over.recv_timeout(LOOK_EVERY) == Err(RecvTimeoutError::Timeout) {
        let Some(id) = program() else {
            return false;
        };
        match size(id) {
            Some(size) if size > max => return true,
            Some(_) => {}
            // one that ended by itself during the look has no size
            None => return program().is_some(),
        }
    }
    false
}

/// What of `program` lies in memory; `None` when `ps` does not say.
fn resident(program: u32) -> Option<Bytes<u64>> {
    let told = said("/bin/ps", &["-o", "rss=", "-p", &program.to_string()])?;
    let kib = told.trim().parse::<u64>().ok()?;
    kib.checked_mul(1_024).map(Bytes::new)
}

/// What the system counts as the memory of `program`, compressed and swapped out as well; `None` when `footprint` does
/// not say.
fn footprint(program: u32) -> Option<Bytes<u64>> {
    let told = said("/usr/bin/footprint", &["-f", "bytes", "-p", &program.to_string()])?;
    footprint_of(&told)
}

/// The size in what `footprint` wrote: a whole number with its unit, bytes without one.
fn footprint_of(told: &str) -> Option<Bytes<u64>> {
    let size = told.lines().find_map(|line| line.trim().strip_prefix(FOOTPRINT))?;
    let mut words = size.split_whitespace();
    let number = words.next()?.parse::<u64>().ok()?;
    let unit: u64 = match words.next() {
        None | Some("B" | "bytes") => 1,
        Some("KB") => 1 << 10,
        Some("MB") => 1 << 20,
        Some("GB") => 1 << 30,
        Some(_) => return None,
    };
    number.checked_mul(unit).map(Bytes::new)
}

/// What the system's program `path` writes when run with `args`.
fn said(path: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(path);
    command.args(args).env_clear().stdin(Stdio::null()).stderr(Stdio::null());
    String::from_utf8(command.output().ok()?.stdout).ok()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc::channel;

    use super::*;

    const MAX: Bytes<u64> = Bytes::new(1 << 20);

    #[test]
    fn a_program_past_its_size_is_told() {
        let (_goes_on, over) = channel();
        let looks = Cell::new(0);
        let past = grows_past_by(
            MAX,
            || Some(7),
            &over,
            |id| {
                assert_eq!(id, 7);
                looks.set(looks.get() + 1);
                Some(Bytes::new(if looks.get() < 3 { MAX.get() } else { MAX.get() + 1 }))
            },
        );
        assert!(past);
        assert_eq!(looks.get(), 3, "as much as the limit is within it");
    }

    #[test]
    fn nobody_looks_any_more_once_it_is_over() {
        let (goes_on, over) = channel();
        let mut goes_on = Some(goes_on);
        let past = grows_past_by(
            MAX,
            || Some(7),
            &over,
            |_| {
                assert!(goes_on.take().is_some(), "one look");
                Some(MAX)
            },
        );
        assert!(!past);
        assert!(!grows_past_by(MAX, || None, &channel().1, |_| None), "it is over at once");
    }

    #[test]
    fn a_program_that_ended_during_the_look_is_not_past_its_size() {
        let (_goes_on, over) = channel();
        let runs = Cell::new(true);
        let ended = grows_past_by(
            MAX,
            || runs.get().then_some(7),
            &over,
            |_| {
                runs.set(false);
                None
            },
        );
        assert!(!ended, "it ended by itself");
        assert!(!grows_past_by(MAX, || None, &over, |_| panic!("no look")), "it ended before");
        assert!(grows_past_by(MAX, || Some(7), &over, |_| None), "one that runs and has no size does not go on");
    }

    #[test]
    fn the_footprint_is_read_with_its_unit() {
        let told = |size: &str| {
            format!("cat [77]: 64-bit    Footprint: 2 MB\n\nAuxiliary data:\n    phys_footprint: {size}\n    phys_footprint_peak: 9 GB\n")
        };
        for (size, bytes) in [
            ("2154496 B", 2_154_496),
            ("2104 KB", 2_154_496),
            ("3 MB", 3 << 20),
            ("1 GB", 1 << 30),
            ("7", 7),
        ] {
            assert_eq!(footprint_of(&told(size)), Some(Bytes::new(bytes)), "{size}");
        }
        for unread in ["much", "3 XB", "18446744073709551615 KB"] {
            assert_eq!(footprint_of(&told(unread)), None, "{unread}");
        }
        assert_eq!(footprint_of("no process of that number"), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_system_tells_the_size_of_a_program() {
        for size in [resident(std::process::id()), footprint(std::process::id())] {
            let size = size.expect("the system tells it");
            assert!((100_000..10_000_000_000).contains(&size.get()), "{size:?}");
        }
    }
}
