//! The wire_weaver evolution check of the saved layout: on w0, the design line, it fails when the source changed since the
//! last save (`just api-save`).

#[test]
fn evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR")).require_current(true).assert();
}

/// [eventfull_view::VERSION] is the wire version the manifest declares; [eventfull_view::BUNDLE] is the source's
/// bundle with every definition in-line, and [eventfull_view::API_HASH] its hash.
#[test]
fn version_and_bundle_follow_the_source() {
    let walked = wire_weaver_core::load_crate(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("walks");
    assert_eq!(walked.wire, Some(eventfull_view::VERSION));
    let bundle = ww_self::snapshot::decode(eventfull_view::BUNDLE).expect("decodes");
    assert_eq!(bundle.ext_crates, walked.ext_crates);
    assert_eq!(bundle.root.docs, walked.root.docs);
    let skipped = bundle.types.iter().filter(|t| !matches!(t, ww_self::TypeLocationOwned::InLine { .. })).count();
    assert_eq!(skipped, 0, "every definition in-line");
    assert_eq!(ww_self::signature::api_hash(eventfull_view::BUNDLE), eventfull_view::API_HASH);
}

/// The bundle is a pure function of the source: two walks give the same bytes, and nothing of the machine is in them.
#[test]
fn bundle_is_reproducible() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let walk = || ww_self::snapshot::encode(&wire_weaver_core::load_crate(dir).expect("walks")).expect("encodes");
    assert_eq!(walk(), walk());
    let text = String::from_utf8_lossy(eventfull_view::BUNDLE);
    for leak in [env!("CARGO_MANIFEST_DIR"), "/home/", "/mnt/", "/tmp/", ".cargo"] {
        assert!(!text.contains(leak), "the bundle names {leak}");
    }
}
