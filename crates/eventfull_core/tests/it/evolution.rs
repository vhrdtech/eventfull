//! The wire_weaver evolution check (docs/evolution/checker_tool.md in wire_weaver): on w0, the design line, it fails
//! when the source changed since the last save; from w1.0 on, on a change the crate and wire versions are not bumped for.
//! `just api-save` saves the snapshot, through eventfull_api_save: this test cannot compile without it.

#[test]
fn evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR")).require_current(true).assert();
}

/// [eventfull_core::VERSION] is the wire version the manifest declares; [eventfull_core::SNAPSHOT_BUNDLE] is the
/// bundle a walk of the source gives, as saved, with this crate's definitions in-line and eventfull_time's named by
/// crate and version; [eventfull_core::SNAPSHOT_API_HASH] is its hash.
#[test]
fn version_and_bundle_follow_the_source() {
    let walked = wire_weaver_core::load_crate(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("walks");
    assert_eq!(walked.wire, Some(eventfull_core::VERSION));
    let bundle = ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE).expect("decodes");
    assert_eq!(bundle.ext_crates, walked.ext_crates);
    assert_eq!(bundle.root.docs, walked.root.docs);
    assert_eq!(
        ww_self::snapshot::encode(&walked).expect("encodes"),
        eventfull_core::SNAPSHOT_BUNDLE,
        "the saved snapshot is the source's"
    );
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
