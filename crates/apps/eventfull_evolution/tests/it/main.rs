//! `eventfull-evolution` driven as `just lint` and `just release-files` run it, over small crates of saved data written for
//! each test under the target directory, where the walker finds the workspace's lock file.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A crate of one saved type under the target directory.
struct SavedCrate {
    dir: PathBuf,
}

impl SavedCrate {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("eventfull_evolution")
            .join(format!("{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("a crate of an earlier run goes");
        }
        std::fs::create_dir_all(dir.join("src")).expect("the target directory takes a crate");
        Self { dir }
    }

    /// Writes the crate at `version` and `wire` with the fields `fields` of its one type.
    fn write(&self, version: &str, wire: &str, fields: &str) -> &Self {
        let manifest = format!(
            "[package]\nname = \"saved_api\"\nversion = \"{version}\"\nedition = \"2024\"\npublish = false\n\n\
             [package.metadata.wire_weaver]\nwire = \"{wire}\"\n"
        );
        std::fs::write(self.dir.join("Cargo.toml"), manifest).expect("the manifest writes");
        let lib = format!(
            "//! A saved record.\nuse ww_api::prelude::*;\n\n/// A record.\n#[derive_shrink_wrap]\npub struct Record {{\n{fields}\n}}\n"
        );
        std::fs::write(self.dir.join("src/lib.rs"), lib).expect("the source writes");
        self
    }

    fn run(&self, mode: &str) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_eventfull-evolution"));
        for (key, _) in std::env::vars_os() {
            if key.to_str().is_some_and(|k| k.starts_with("CARGO_") && k != "CARGO_HOME") {
                command.env_remove(key);
            }
        }
        command.arg(mode).arg(&self.dir).output().expect("the binary runs")
    }

    fn snapshot(&self, version: &str) -> PathBuf {
        self.dir.join("api_snapshots").join(format!("saved_api_{}.ron", version.replace('.', "_")))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const FIRST: &str = "    /// When.\n    pub at_s: i64,";
const ADDED: &str =
    "    /// When.\n    pub at_s: i64,\n    /// How many.\n    #[default = 0]\n    #[since = \"w1.1\"]\n    pub count: u32,";

#[test]
fn an_addition_needs_a_wire_bump_and_no_crate_bump() {
    let c = SavedCrate::new("addition");
    c.write("0.1.0", "w1.0", FIRST);
    let saved = c.run("save");
    assert!(saved.status.success(), "{saved:?}");
    assert!(c.snapshot("0.1.0").is_file());

    c.write("0.1.0", "w1.0", &ADDED.replace("    #[since = \"w1.1\"]\n", ""));
    let refused = c.run("check");
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(text(&refused.stderr).contains("w1.1 or later"), "{}", text(&refused.stderr));

    c.write("0.1.0", "w1.1", ADDED);
    let checked = c.run("check");
    assert!(checked.status.success(), "the crate version stays for the release: {checked:?}");
    assert!(text(&checked.stdout).contains("the crate version is the release's"), "{checked:?}");
}

#[test]
fn a_break_needs_a_new_wire_line() {
    let c = SavedCrate::new("break");
    c.write("0.1.0", "w1.0", FIRST);
    assert!(c.run("save").status.success());
    c.write("0.1.0", "w1.1", "    /// When.\n    pub at_s: i32,");
    let refused = c.run("check");
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(text(&refused.stderr).contains("w2.0 or later"), "{}", text(&refused.stderr));
}

#[test]
fn the_release_saves_the_snapshot_of_its_version() {
    let c = SavedCrate::new("release");
    c.write("0.1.0", "w1.0", FIRST);
    assert!(c.run("save").status.success());
    c.write("0.2.0", "w1.1", ADDED);
    let saved = c.run("save");
    assert!(saved.status.success(), "{saved:?}");
    assert!(c.snapshot("0.2.0").is_file());
    assert!(c.snapshot("0.1.0").is_file(), "a released snapshot stays");
    assert!(c.run("check").status.success());
}

#[test]
fn a_crate_on_the_design_line_or_without_a_snapshot_is_refused() {
    let c = SavedCrate::new("design");
    c.write("0.1.0", "w1.0", FIRST);
    let none = c.run("check");
    assert_eq!(none.status.code(), Some(1), "{none:?}");
    assert!(text(&none.stderr).contains("no snapshot"), "{}", text(&none.stderr));

    c.write("0.1.0", "w0.0", FIRST);
    for mode in ["save", "check"] {
        let design = c.run(mode);
        assert_eq!(design.status.code(), Some(1), "{mode}: {design:?}");
        assert!(text(&design.stderr).contains("stable wire line"), "{mode}: {}", text(&design.stderr));
    }
    assert!(c.snapshot("0.1.0").is_file(), "the save writes the snapshot before its check refuses");
}

#[test]
fn a_call_without_its_arguments_shows_the_usage() {
    let bin = env!("CARGO_BIN_EXE_eventfull-evolution");
    let none = Command::new(bin).output().unwrap();
    assert_eq!(none.status.code(), Some(1));
    assert!(
        text(&none.stderr).contains("no mode given\n\nUsage: eventfull-evolution check|save CRATE_DIR..."),
        "{none:?}"
    );
    let no_dir = Command::new(bin).arg("check").output().unwrap();
    assert!(text(&no_dir.stderr).contains("no crate directory given"), "{no_dir:?}");
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(text(&help.stdout).starts_with("Usage: eventfull-evolution"), "{help:?}");
}

/// Each crate of saved data in the workspace holds the snapshot of the workspace's version: eventfull_core embeds its
/// own to compile, so a release's tagged tree builds as a git dependency only with them (`just release-files`).
#[test]
fn each_crate_of_saved_data_holds_the_snapshot_of_its_version() {
    let layers = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let version = env!("CARGO_PKG_VERSION").replace('.', "_");
    let mut saved = Vec::new();
    let crates = std::fs::read_dir(&layers)
        .expect("the workspace's layers list")
        .map(|layer| layer.expect("a layer's entry reads").path())
        .filter(|layer| layer.is_dir())
        .flat_map(|layer| std::fs::read_dir(layer).expect("a layer's crates list"));
    for entry in crates {
        let dir = entry.expect("a crate's entry reads").path();
        let Some(name) = dir.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        if !dir.join("api_snapshots").is_dir() {
            continue;
        }
        let snapshot = dir.join("api_snapshots").join(format!("{name}_{version}.ron"));
        assert!(
            snapshot.is_file(),
            "{} is missing: `just release-files` saves it after the version bump",
            snapshot.display()
        );
        saved.push(name);
    }
    saved.sort();
    assert_eq!(
        saved,
        [
            "eventfull_audio_in",
            "eventfull_bursts",
            "eventfull_camera_in",
            "eventfull_core",
            "eventfull_dataset",
            "eventfull_edges",
            "eventfull_field",
            "eventfull_filter",
            "eventfull_histogram",
            "eventfull_look",
            "eventfull_orientation",
            "eventfull_rate",
            "eventfull_series_op",
            "eventfull_spectrogram",
            "eventfull_time",
            "eventfull_view",
        ],
        "the justfile's saved_crates"
    );
}
