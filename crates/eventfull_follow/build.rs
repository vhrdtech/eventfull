//! Sets `EVENTFULL_COMMIT`, the commit that `eventfull_follow::COMMIT` names: the one cargo checked out, or empty.

#[path = "build/commit.rs"]
mod commit;

fn main() {
    // a checkout cargo made never changes, and a working tree names no commit: nothing else to watch
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/commit.rs");
    let commit = commit::of_cargo_checkout(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap_or_default();
    println!("cargo:rustc-env=EVENTFULL_COMMIT={commit}");
}
