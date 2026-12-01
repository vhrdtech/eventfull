//! The crate's wire version and the bundle it embeds. `just lint` checks its evolution against `api_snapshots/`
//! (`eventfull_evolution`); `just api-save` saves the snapshot of a new version, which this crate needs to compile.

/// [eventfull_core::VERSION] is the wire version the manifest declares; [eventfull_core::SNAPSHOT_BUNDLE] is the
/// saved snapshot's bundle of this crate at its version, with its definitions in-line and eventfull_time's named by
/// crate and version; [eventfull_core::SNAPSHOT_API_HASH] is its hash. Between two releases the source may have gained
/// what the next snapshot saves, so the bundle is not compared with the source.
#[test]
fn version_and_saved_bundle() {
    let walked = wire_weaver_core::load_crate(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("walks");
    assert_eq!(walked.wire, Some(eventfull_core::VERSION));
    let bundle = ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE).expect("decodes");
    assert_eq!(bundle.ext_crates.first(), walked.ext_crates.first(), "this crate at its version");
    let mut of_time = 0;
    for t in &bundle.types {
        match t {
            ww_self::TypeLocationOwned::InLine { .. } => {}
            ww_self::TypeLocationOwned::SkippedFullVersion { crate_idx, type_name, .. } => {
                let krate = bundle.crate_version(crate_idx.0).expect("a crate of the bundle");
                assert_ne!(krate.crate_id, "eventfull_core", "{type_name}: this crate's own definitions are in-line");
                of_time += usize::from(krate.crate_id == "eventfull_time");
            }
        }
    }
    assert!(of_time > 0, "eventfull_time's types are named, not copied in");
    assert_eq!(ww_self::signature::api_hash(eventfull_core::SNAPSHOT_BUNDLE), eventfull_core::SNAPSHOT_API_HASH);
}

/// The bundle is a pure function of the source: two walks give the same bytes, and nothing of the machine is in them.
#[test]
fn bundle_is_reproducible() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let walk = || ww_self::snapshot::encode(&wire_weaver_core::load_crate(dir).expect("walks")).expect("encodes");
    assert_eq!(walk(), walk());
    let text = String::from_utf8_lossy(eventfull_core::SNAPSHOT_BUNDLE);
    for leak in [env!("CARGO_MANIFEST_DIR"), "/home/", "/mnt/", "/tmp/", ".cargo"] {
        assert!(!text.contains(leak), "the bundle names {leak}");
    }
}

/// A file of format `w L.R` is read by a build of line `L` from revision `R` on, never by another line: no reader of an
/// older shape is written. This build writes [eventfull_core::VERSION].
#[test]
fn a_file_format_is_read_by_its_line_from_its_revision_on() {
    use eventfull_core::{FileFormat, WireVersion};
    let file = |line, revision| FileFormat { wire: WireVersion::new(line, revision) };
    let reader = WireVersion::new;
    assert!(file(1, 0).read_by(reader(1, 0)));
    assert!(file(1, 0).read_by(reader(1, 2)), "an older revision");
    assert!(!file(1, 3).read_by(reader(1, 2)), "a newer revision");
    assert!(!file(2, 0).read_by(reader(1, 2)), "a newer line");
    assert!(!file(1, 0).read_by(reader(2, 0)), "an older line");
    assert!(!file(0, 0).read_by(reader(1, 0)), "the design line");
    assert_eq!(FileFormat::CURRENT.wire, eventfull_core::VERSION);
}
