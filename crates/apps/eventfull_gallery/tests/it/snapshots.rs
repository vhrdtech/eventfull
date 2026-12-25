//! Every page as a kittest snapshot, light theme, time across, the default text size: what the window shows when a
//! page is opened, below the switches (they name the build). The Live page writes on the host's clock and is left out.

use std::time::Duration;

use egui_kittest::kittest::Queryable;
use egui_kittest::{SnapshotOptions, try_image_snapshot_options};
use eventfull_gallery::{Settings, entries};

use crate::gallery;

/// Pixels left out under the switches' last row: the top panel's margin and its edge.
const SWITCHES_GAP_PX: u32 = 6;
/// How long one wait for a page's background layout may take.
const SETTLE: Duration = Duration::from_secs(30);
/// Frames a page may take to settle.
const SETTLE_FRAMES_MAX: usize = 200;
/// Pages whose picture changes from run to run.
const MOVING: [&str; 1] = ["Live"];

/// The snapshot's file name for page `name`: lower case, words joined by `_`.
fn file_name(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    format!("page_{}", words.join("_"))
}

/// Frames until the page shown has its background layout drawn.
fn settle(h: &mut crate::panel::H) {
    for _ in 0..SETTLE_FRAMES_MAX {
        if h.state().settle(SETTLE) {
            h.run_steps(2);
            return;
        }
        h.step();
    }
    panic!("the page settles within {SETTLE_FRAMES_MAX} frames");
}

#[test]
fn every_page_as_a_snapshot() {
    let mut failed = Vec::new();
    for entry in entries().into_iter().filter(|e| !MOVING.contains(&e.element)) {
        let mut h = gallery(Settings { page: entry.name.to_owned(), ..Settings::default() });
        h.run_steps(6);
        settle(&mut h);
        let name = file_name(entry.name);
        let switches = h.get_by_label("Self-performance").rect().bottom();
        let image = h.render().expect("render with wgpu (llvmpipe)");
        let top = (switches * h.ctx.pixels_per_point()).ceil() as u32 + SWITCHES_GAP_PX;
        let below = image::imageops::crop_imm(&image, 0, top, image.width(), image.height().saturating_sub(top)).to_image();
        if let Err(e) = try_image_snapshot_options(&below, &name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(80)) {
            failed.push(format!("{name}: {e}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn snapshot_names_are_unique() {
    let mut names: Vec<String> = entries().iter().map(|e| file_name(e.name)).collect();
    let n = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), n);
}
