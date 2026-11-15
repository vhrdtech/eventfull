//! The crate's wire_weaver bundle, made from its source as `ww api save` reads it, embedded with its ApiHash: a
//! writer puts both into a file's describe, and `TypeRef`s to this crate's types name the hash. Not saved anywhere:
//! on the design line (w0) there is no snapshot to take it from. P2401#15nov-1233 makes this one wire_weaver call.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let bundle = wire_weaver_core::load_crate(&dir).unwrap_or_else(|e| panic!("walking eventfull_core's source: {e:#}"));
    let bytes = ww_self::snapshot::encode(&bundle).unwrap_or_else(|e| panic!("encoding eventfull_core's bundle: {e:#}"));
    let hash = ww_self::signature::api_hash(&bytes);
    let out = PathBuf::from(env::var("OUT_DIR").expect("set by cargo"));
    fs::write(out.join("bundle.bin"), &bytes).expect("writing bundle.bin");
    fs::write(out.join("api_hash.rs"), format!("{hash:?}")).expect("writing api_hash.rs");
}
