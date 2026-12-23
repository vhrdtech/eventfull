//! The commit of a checkout that cargo made for a git dependency.

use std::path::Path;
use std::process::Command;

/// The commit, 40 hex digits, of the checkout that holds the crate in `crate_dir`.
///
/// None unless cargo made the checkout (it leaves the file `.cargo-ok` at the root) and git names its commit: files
/// of a working tree may be no commit's, and a copy without git has none.
pub fn of_cargo_checkout(crate_dir: &Path) -> Option<String> {
    let root = crate_dir.ancestors().find(|dir| dir.join(".git").exists())?;
    if !root.join(".cargo-ok").is_file() {
        return None;
    }
    // a build started by a git hook has the hook's repository in its environment
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .ok()?;
    let commit = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then_some(commit)
}
