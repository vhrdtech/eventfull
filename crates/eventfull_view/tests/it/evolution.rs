//! The wire_weaver evolution check of the saved layout: passes on w0, the design line, and keeps no snapshot.

#[test]
fn evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR")).require_current(true).assert();
}
