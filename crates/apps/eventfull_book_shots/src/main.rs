//! `eventfull-book-shots [DIR]`: render every shot into DIR (default `crates/apps/eventfull_book_shots/shots`) with its
//! manifest. Run it through `just book-shots`, which lists llvmpipe.
#![expect(clippy::print_stdout, reason = "the binary names each file it writes and its bytes")]

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_book_shots::drive::Tapes;
use eventfull_book_shots::manifest;
use eventfull_book_shots::render::{THEMES, file_name, png, render};
use eventfull_book_shots::shots::SHOTS;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("crates/apps/eventfull_book_shots/shots"), PathBuf::from);
    std::fs::create_dir_all(&dir)?;
    let tapes = Arc::new(Tapes::record().map_err(|e| format!("the recordings: {e:?}"))?);
    let mut files = Vec::new();
    for shot in SHOTS {
        for (suffix, theme) in THEMES {
            let bytes = png(&render(&tapes, shot, theme).map_err(|e| format!("{}: {e:?}", shot.name))?).map_err(|e| format!("{e:?}"))?;
            let name = file_name(&shot, suffix);
            println!("{name}: {} bytes", bytes.len());
            std::fs::write(dir.join(&name), &bytes)?;
            files.push((name, bytes.len()));
        }
    }
    std::fs::write(dir.join("manifest.toml"), manifest::text(&files)?)?;
    Ok(())
}
