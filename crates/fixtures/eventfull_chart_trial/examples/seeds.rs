//! Writes the first seeds of the fuzz target into the folder that is given: each honest drawing, whole and as raw
//! bytes, and some that are refused.

use std::error::Error;
use std::path::PathBuf;

use eventfull_chart_trial::{all_marks, ladder, list, overlay, pack, smith, supply};
use shrink_wrap::prelude::*;

fn main() -> Result<(), Box<dyn Error>> {
    let folder = PathBuf::from(std::env::args_os().nth(1).ok_or("which folder?")?);
    let honest = [
        ("smith", smith()),
        ("ladder", ladder()),
        ("pack", pack()),
        ("all-marks", all_marks()),
        ("overlay", overlay()),
    ];
    for (at, (name, sent)) in honest.iter().enumerate() {
        let messages = sent.messages().expect("a drawing has a wire form");
        let whole = messages.first().ok_or("no drawing")?;
        let half = whole.get(..whole.len() / 2).ok_or("no half")?;
        std::fs::write(folder.join(format!("honest-{name}")), [at as u8 | 8, 0])?;
        std::fs::write(folder.join(format!("raw-{name}")), [&[5 | 8, 0], whole.as_slice()].concat())?;
        std::fs::write(folder.join(format!("refused-cut-{name}")), [&[5 | 8, 0], half].concat())?;
        if let Some(block) = messages.get(1) {
            std::fs::write(folder.join(format!("block-{name}")), [&[6, 0], block.as_slice()].concat())?;
        }
    }
    // bit 3: a click may set a property, which this one does
    std::fs::write(folder.join("honest-supply"), [7 | 8, 0])?;
    let supply = supply().messages().expect("a drawing has a wire form");
    let whole = supply.first().ok_or("no drawing")?;
    std::fs::write(folder.join("raw-supply"), [&[5 | 8, 0], whole.as_slice()].concat())?;
    std::fs::write(folder.join("refused-may-not-set"), [7, 0])?;
    let list = list().to_ww_bytes_owned()?;
    std::fs::write(folder.join("list-two"), [&[16, 0], list.as_slice()].concat())?;
    std::fs::write(folder.join("refused-list-empty"), [16, 0, 0])?;
    // number 2 of each column is infinite, then too large
    std::fs::write(folder.join("refused-infinite"), [2 | 8, 2 << 3 | 1])?;
    std::fs::write(folder.join("refused-too-large"), [2 | 8, 2 << 3 | 4])?;
    std::fs::write(folder.join("refused-empty"), [5, 0])?;
    Ok(())
}
