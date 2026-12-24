//! What a producer's record says of its settings and its build (CORE-216).

use std::path::Path;
use std::process::Command;

use eventfull_core::RunId;
use eventfull_follow::ProducerCrate;
use eventfull_store::RunOptions;
use ww_tape::{Element, ElementDesc};
use ww_version::WireVersion;

use crate::commit::of_cargo_checkout;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn a_record_names_the_settings_type_and_the_commit() {
    let krate = ProducerCrate {
        krate: eventfull_follow::crate_version("maker", ["1", "2", "3"]),
        bundle: ([7; 8], b"bundle"),
        wire: Some(WireVersion::new(1, 0)),
        git_sha: COMMIT,
    };
    let input = crate::stereo(1, ElementDesc::of(Element::I16));
    let mut options = RunOptions::deterministic();
    let input_run = RunId { record: [1; 16], nonce: 0 };
    let mut record = || eventfull_follow::record("maker", &krate, &5_u32, (input_run, &input), None, &mut options).expect("a record");
    let (first, again) = (record(), record());

    assert_eq!(first, again, "the same run");
    assert_eq!(first.producer.git_sha, COMMIT);
    let ty = first.settings.expect("settings").ty;
    assert_eq!((ty.bundle, ty.krate, ty.wire), (vec![7; 8], krate.krate.clone(), krate.wire));
    assert_eq!(options.bundles, [(vec![7; 8], b"bundle".to_vec())], "given to the run once");
}

/// Runs git in `dir` with nothing of the person's configuration; what it prints.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("text").trim().to_owned()
}

#[test]
fn only_a_checkout_of_cargo_names_its_commit() {
    let root = tempfile::tempdir().expect("scratch");
    let krate = root.path().join("crates/maker");
    std::fs::create_dir_all(&krate).expect("made");
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["commit", "-q", "--allow-empty", "-m", "one"]);
    assert_eq!(of_cargo_checkout(&krate), None, "a working tree may differ from its commit");

    std::fs::write(root.path().join(".cargo-ok"), "").expect("written");
    assert_eq!(of_cargo_checkout(&krate), Some(git(root.path(), &["rev-parse", "HEAD"])));

    std::fs::remove_dir_all(root.path().join(".git")).expect("removed");
    std::fs::create_dir(root.path().join(".git")).expect("made");
    assert_eq!(of_cargo_checkout(&krate), None, "a repository git does not read");
}
