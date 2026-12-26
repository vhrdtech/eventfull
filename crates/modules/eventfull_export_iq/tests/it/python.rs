//! The files opened by the reader of the SigMF project itself, the Python package `sigmf`.

use std::process::Command;

use super::{gaps, written};

/// Opens the pair, which checks the hash and the schema, and prints what it read.
const READ: &str = "
import sys
import sigmf
f = sigmf.fromfile(sys.argv[1], autoscale=False)
f.validate()
print(f.datatype, f.sample_count, int(f.sample_rate), len(f.get_captures()))
x = f.read_samples()
print(int(x[0].real), int(x[0].imag), int(x[-1].real), int(x[-1].imag))
";

#[test]
#[expect(clippy::print_stderr, reason = "a skipped test says so")]
fn the_sigmf_package_opens_the_pair() {
    let python = std::env::var_os("SIGMF_PYTHON").unwrap_or_else(|| "python3".into());
    let has = Command::new(&python).args(["-c", "import sigmf"]).output();
    if !has.is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: Python has no package `sigmf`. Name one that has it in SIGMF_PYTHON.");
        return;
    }
    let pair = written(&gaps().in_memory());
    assert!(pair.folder.path().is_dir());
    let out = Command::new(&python).args(["-c", READ]).arg(&pair.files[1]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(text.lines().collect::<Vec<_>>(), ["ci16_le 13 1000000 4", "1 -1 13 -13"]);
}
