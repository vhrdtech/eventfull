//! `eventfull-evolution`: the wire_weaver evolution check of eventfull's saved data, and the save of its snapshots at a
//! release.
//!
//! The types of eventfull_time, eventfull_core, eventfull_view and eventfull_audio_in outlive the build that wrote them
//! (project and stream files, layouts), so they are on a stable wire line (w1 or later) and change only as wire_weaver's evolution rules
//! allow. `check` compares each crate's source with the newest snapshot in its `api_snapshots/` that is not newer than
//! its version, and fails on a change its wire version is not bumped for. The crate version is the release's:
//! sessions never move it. `save`, which `just release-files` runs after the release's version bump, writes the snapshot of
//! each crate's new version and refuses a version not bumped enough.
//!
//! eventfull_core's `own_snapshot!()` needs the current version's snapshot to compile, so right after a version bump
//! nothing that depends on it builds. This binary depends on no eventfull crate and builds either way.
//!
//! Its item in `FEATURES.md`: `CORE-135`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wire_weaver_evolution::{Check, Outcome, unreasoned_message};

/// The usage, for `--help` and a call without its arguments.
const USAGE: &str = "Usage: eventfull-evolution check|save CRATE_DIR...

check  compare each crate with its newest snapshot not newer than its version; fail on a change its wire version
       is not bumped for, and on a crate not on a stable wire line (w1 or later)
save   write the snapshot of each crate's current version, after the release bumped it; refuse a version not bumped
       enough, then check

Name a crate after the crates whose types it names. `just lint` runs check and `just release-files` runs save, each over
the justfile's `saved_crates`.";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let dirs: Vec<PathBuf> = args.map(PathBuf::from).collect();
    let run = match (mode.as_ref().and_then(|m| m.to_str()), dirs.is_empty()) {
        (Some("-h" | "--help"), _) => Ok(USAGE.to_owned()),
        (Some("check"), false) => each(&dirs, check),
        (Some("save"), false) => each(&dirs, |dir| Ok(format!("{}\n{}", save(dir)?, check(dir)?))),
        _ => Err(format!("{}\n\n{USAGE}", called_with(mode.as_ref()))),
    };
    match run {
        Ok(report) => {
            #[expect(clippy::print_stdout, reason = "the binary's one report")]
            {
                println!("{report}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            #[expect(clippy::print_stderr, reason = "the binary's one error")]
            {
                eprintln!("eventfull-evolution: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

/// What is wrong with the call's first argument `mode`.
fn called_with(mode: Option<&OsString>) -> String {
    match mode {
        None => "no mode given".to_owned(),
        Some(m) if m == "check" || m == "save" => "no crate directory given".to_owned(),
        Some(m) => format!("unknown mode {}", m.to_string_lossy()),
    }
}

/// `step` for each of `dirs` in order, their reports one after the other; the first failure ends it.
fn each(dirs: &[PathBuf], step: impl Fn(&Path) -> Result<String, String>) -> Result<String, String> {
    let mut report = String::new();
    for dir in dirs {
        let done = step(dir).map_err(|e| format!("{}:\n{e}", dir.display()))?;
        writeln!(report, "{}:\n{done}", dir.display()).expect("a String takes every write");
    }
    Ok(report.trim_end().to_owned())
}

/// The check of the crate at `dir`: its report, or why it fails.
fn check(dir: &Path) -> Result<String, String> {
    let outcome = Check::new(dir).strict(true).run()?;
    if let Some(message) = unreasoned_message(outcome.unreasoned()) {
        return Err(format!("{outcome}\n{message}"));
    }
    let Outcome::Compared(compared) = &outcome else {
        // no snapshot to compare with, which strict refuses; or several API roots, which saved data never has
        return match outcome.verdict() {
            Ok(_) => Err(format!("{outcome}\na crate of saved data has one API root")),
            Err(e) => Err(format!("{outcome}\n{e}")),
        };
    };
    let report = &compared.report;
    if report.new_wire.is_none_or(|wire| wire.is_design_line()) {
        return Err(format!(
            "{outcome}\na crate of saved data is on a stable wire line: `wire = \"w1.0\"` or later in \
             [package.metadata.wire_weaver]"
        ));
    }
    report.check_wire().map_err(|e| {
        format!(
            "{outcome}\n{e}\nBump the wire version in [package.metadata.wire_weaver] and a `VERSION` that names it, and \
             mark what is new with `#[since]`; the crate version is the release's (wire_weaver docs/evolution/versions.md)."
        )
    })?;
    Ok(format!("{outcome}\nwire version bumped enough; the crate version is the release's"))
}

/// Saves the snapshot of the current version of the crate at `dir`: what was written, or why not.
fn save(dir: &Path) -> Result<String, String> {
    let saved = Check::new(dir).save(false)?;
    let mut report = String::new();
    for s in &saved {
        writeln!(report, "{s}").expect("a String takes every write");
        for warning in &s.warnings {
            writeln!(report, "warning: {warning}").expect("a String takes every write");
        }
    }
    Ok(report.trim_end().to_owned())
}
