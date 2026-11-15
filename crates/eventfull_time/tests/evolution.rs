//! The wire_weaver evolution check of the wire forms (feature `shrink_wrap`): passes on w0, the design line.

#[test]
fn evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR")).require_current(true).assert();
}
