//! Every shot renders to the same bytes twice, and to the pixels committed in `shots/`. After an intended change:
//! `just book-shots`, then commit the PNG files and the manifest.

use std::path::{Path, PathBuf};

use eventfull_book_shots::manifest::ww_tape_commit;
use eventfull_book_shots::render::{DIFFERENT_PIXELS_MAX, THEMES, different_pixels, file_name, png, render};
use eventfull_book_shots::shots::SHOTS;

use crate::tapes;

/// A shot's PNG file may be this large: the book loads every one.
const SHOT_BYTES_MAX: usize = 200_000;

fn committed() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shots")
}

#[test]
fn a_shot_renders_alike_twice() {
    for shot in SHOTS {
        for (suffix, theme) in THEMES {
            let a = png(&render(tapes(), shot, theme).expect("a render")).expect("a PNG");
            let b = png(&render(tapes(), shot, theme).expect("a render")).expect("a PNG");
            assert!(a == b, "{}: two renders differ", file_name(&shot, suffix));
            assert!(a.len() <= SHOT_BYTES_MAX, "{}: {} bytes", file_name(&shot, suffix), a.len());
        }
    }
}

#[test]
fn committed_shots_match_a_fresh_render() {
    for shot in SHOTS {
        for (suffix, theme) in THEMES {
            let name = file_name(&shot, suffix);
            let fresh = render(tapes(), shot, theme).expect("a render");
            let path = committed().join(&name);
            let old = image::open(&path)
                .unwrap_or_else(|e| panic!("{}: {e}; run `just book-shots`", path.display()))
                .to_rgba8();
            let n = different_pixels(&fresh, &old);
            assert!(
                n <= DIFFERENT_PIXELS_MAX,
                "{name}: {n} pixels differ from the committed shot; run `just book-shots`"
            );
        }
    }
}

#[test]
fn the_manifest_names_the_ww_tape_commit_built() {
    let text = std::fs::read_to_string(committed().join("manifest.toml")).expect("shots/manifest.toml");
    let want = format!("ww_tape = \"{}\"", ww_tape_commit().expect("a ww_tape commit"));
    assert!(
        text.lines().any(|l| l == want),
        "the manifest is not of this Cargo.lock's ww_tape: run `just book-shots`"
    );
    for shot in SHOTS {
        for (suffix, _) in THEMES {
            assert!(
                text.contains(&format!("\"{}\"", file_name(&shot, suffix))),
                "the manifest lists {}",
                file_name(&shot, suffix)
            );
        }
    }
}
