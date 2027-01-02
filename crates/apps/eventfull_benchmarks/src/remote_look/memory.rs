//! The resident set of this process, which is the window's memory when the project was written by another one.

use std::fs;

/// Start the peak anew at what is resident now; where the system refuses, the peak stays the process's.
pub(super) fn reset_peak() {
    // a refusal leaves the peak of the whole process, which the first step of a run shows alike
    if fs::write("/proc/self/clear_refs", "5").is_err() {}
}

/// What is resident now and what was at most since the last [reset_peak], in MB; zeros where the system does not say.
pub(super) fn now_and_peak() -> (f64, f64) {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kib = |name: &str| {
        let line = status.lines().find_map(|l| l.strip_prefix(name));
        line.and_then(|l| l.split_whitespace().next()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
    };
    let mb = |kib: u64| (kib * 1024) as f64 / 1e6;
    (mb(kib("VmRSS:")), mb(kib("VmHWM:")))
}
