//! The guide to modules shows these examples. That its blocks are their code is a test of `eventfull_example_reader`, which
//! compares every marked block of the guide with its file.

const GUIDE: &str = include_str!("../../../../../docs/modules.md");

/// The blocks of the guide with the marker `kind: file`, for a file of this crate.
fn blocks(kind: &str, file: &str) -> usize {
    let marker = format!("<!-- {kind}: crates/fixtures/eventfull_example_pipeline/{file} -->\n```rust\n");
    GUIDE.matches(&marker).count()
}

#[test]
fn the_guide_shows_the_example_pipelines() {
    assert!(blocks("whole", "src/bursts.rs") > 0, "the first pipeline is shown in full");
    for file in [
        "src/lib.rs",
        "src/level.rs",
        "src/names.rs",
        "src/bin/example_pipeline.rs",
        "src/bin/pipeline_relay.rs",
    ] {
        assert!(blocks("from", file) > 0, "{file} is not shown");
    }
    for file in ["tests/it/main.rs", "tests/it/bursts.rs"] {
        assert!(blocks("from", file) > 0, "{file} is not shown");
    }
}
