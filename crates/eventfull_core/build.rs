//! The crate's wire_weaver bundle, made from its source as `ww api save` reads it, embedded with its ApiHash: a
//! writer puts both into a file's describe, and `TypeRef`s to this crate's types name the hash. Not saved anywhere:
//! on the design line (w0) there is no snapshot to take it from. P2401#15nov-1233 makes this one wire_weaver call.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    // the versions of the crates the bundle names come from the workspace's lock file
    println!("cargo:rerun-if-changed={}", dir.join("../../Cargo.lock").display());
    let mut bundle = wire_weaver_core::load_crate(&dir).unwrap_or_else(|e| panic!("walking eventfull_core's source: {e:#}"));
    // Definitions of other crates are skipped in a bundle, named by crate and version. eventfull_time has no
    // snapshot a reader could take its types from, so they go in-line; computing their signatures needs the
    // definitions they use (exact_units, ww_version), which are walked from source the same way.
    let deps: Vec<_> = bundle.ext_crates.iter().skip(1).map(|v| v.crate_id.clone()).collect();
    let mut walked = Vec::new();
    for name in deps {
        let dep_dir = wire_weaver_core::dependency_dir(&dir, &name).unwrap_or_else(|e| panic!("finding {name}: {e:#}"));
        println!("cargo:rerun-if-changed={}", dep_dir.join("src").display());
        walked.push(wire_weaver_core::load_crate(&dep_dir).unwrap_or_else(|e| panic!("walking {name}'s source: {e:#}")));
    }
    let resolve = |v: &ww_version::FullVersionOwned| walked.iter().find(|b| b.ext_crates.first() == Some(v));
    for left in ww_self::inline::inline_skipped(&mut bundle, &resolve) {
        let of_time = left.crate_version.as_ref().is_some_and(|v| v.crate_id == "eventfull_time");
        assert!(!of_time, "eventfull_time definition left skipped: {left}");
    }
    let bytes = ww_self::snapshot::encode(&bundle).unwrap_or_else(|e| panic!("encoding eventfull_core's bundle: {e:#}"));
    let hash = ww_self::signature::api_hash(&bytes);
    let out = PathBuf::from(env::var("OUT_DIR").expect("set by cargo"));
    fs::write(out.join("bundle.bin"), &bytes).expect("writing bundle.bin");
    fs::write(out.join("api_hash.rs"), format!("{hash:?}")).expect("writing api_hash.rs");
}
