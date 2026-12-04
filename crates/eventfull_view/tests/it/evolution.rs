//! The saved layout's wire version and bundle. `just lint` checks its evolution against `api_snapshots/`
//! (`eventfull_evolution`).

/// [eventfull_view::VERSION] is the wire version the manifest declares; [eventfull_view::SOURCE_BUNDLE] is the
/// source's bundle with every definition in-line, and [eventfull_view::SOURCE_API_HASH] its hash.
#[test]
fn version_and_bundle_follow_the_source() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let walked = wire_weaver_core::load_crate(dir).expect("walks");
    assert_eq!(walked.wire, Some(eventfull_view::VERSION));
    let inlined = wire_weaver_core::load_crate_inlined(dir, None).expect("walks");
    let inlined = ww_self::snapshot::encode(&inlined).expect("encodes");
    assert_eq!(eventfull_view::SOURCE_BUNDLE, inlined.as_slice(), "the source's bundle, not the saved snapshot's");
    let bundle = ww_self::snapshot::decode(eventfull_view::SOURCE_BUNDLE).expect("decodes");
    assert_eq!(bundle.ext_crates, walked.ext_crates);
    assert_eq!(bundle.root.docs, walked.root.docs);
    let skipped = bundle.types.iter().filter(|t| !matches!(t, ww_self::TypeLocationOwned::InLine { .. })).count();
    assert_eq!(skipped, 0, "every definition in-line");
    assert_eq!(ww_self::signature::api_hash(eventfull_view::SOURCE_BUNDLE), eventfull_view::SOURCE_API_HASH);
}

/// The bundle is a pure function of the source: two walks give the same bytes, and nothing of the machine is in them.
#[test]
fn bundle_is_reproducible() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let walk = || ww_self::snapshot::encode(&wire_weaver_core::load_crate(dir).expect("walks")).expect("encodes");
    assert_eq!(walk(), walk());
    let text = String::from_utf8_lossy(eventfull_view::SOURCE_BUNDLE);
    for leak in [env!("CARGO_MANIFEST_DIR"), "/home/", "/mnt/", "/tmp/", ".cargo"] {
        assert!(!text.contains(leak), "the bundle names {leak}");
    }
}
