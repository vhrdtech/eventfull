//! `shots/manifest.toml`: the ww_tape commit the shots were recorded from and each file's bytes.
//!
//! The commit comes from the workspace's Cargo.lock as built. ww_tape's copy recipe adds the eventfull commit it
//! copied the shots from as one more top-level key, so every key here stays top level.

/// The workspace's lock file as built.
const LOCK: &str = include_str!("../../../../Cargo.lock");

/// Why the manifest could not be written.
#[derive(Debug)]
pub enum ManifestError {
    /// Cargo.lock names no git commit for example_drive.
    NoCommit,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cargo.lock names no git commit for example_drive")
    }
}

impl std::error::Error for ManifestError {}

/// The ww_tape commit Cargo.lock takes example_drive from.
///
/// # Errors
/// The lock names no git source with a commit for it.
pub fn ww_tape_commit() -> Result<&'static str, ManifestError> {
    let package = LOCK
        .split("[[package]]")
        .find(|p| p.contains("\nname = \"example_drive\"\n"))
        .ok_or(ManifestError::NoCommit)?;
    let source = package.lines().find_map(|l| l.strip_prefix("source = \"git+")).ok_or(ManifestError::NoCommit)?;
    source.split_once('#').map(|(_, sha)| sha.trim_end_matches('"')).ok_or(ManifestError::NoCommit)
}

/// The manifest of `files`, each a file name with its bytes, in order.
///
/// # Errors
/// [ww_tape_commit] failed.
pub fn text(files: &[(String, usize)]) -> Result<String, ManifestError> {
    let bytes: Vec<String> = files.iter().map(|(name, n)| format!("\"{name}\" = {n}")).collect();
    Ok(format!(
        "# The ww_tape book's data figures, rendered by eventfull_book_shots (`just book-shots` writes this file).\n\
         # ww_tape: the commit whose example_drive recorded the drive's hour.\n\
         ww_tape = \"{}\"\n\
         bytes = {{ {} }}\n",
        ww_tape_commit()?,
        bytes.join(", ")
    ))
}
