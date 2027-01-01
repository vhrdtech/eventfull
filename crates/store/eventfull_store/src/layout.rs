//! Where a project's files are: the project file `<name>.wwt`, and beside it the folder `<name>.files/`.
//!
//! The folder holds the stream file of each track with a chain of its own (a high-rate series, a bulk events track),
//! `<run id>-<track id>.wwt`, and `refs/`: the copies of the projects it references ([ref_file]). A track whose pieces may go
//! one by one (CORE-277) has a folder there in place of that file, `<run id>-<track id>/`, a file per piece in it. A track has
//! one of the two, never both (`stream_place.rs`).

use eventfull_time::push_fmt;
use std::path::{Path, PathBuf};

use eventfull_core::{ProjectId, RunId, TrackId};

/// The folder beside project file `project` for its other files: `<name>.files`.
pub fn files_dir(project: &Path) -> PathBuf {
    let mut name = project.file_stem().unwrap_or_default().to_os_string();
    name.push(".files");
    project.with_file_name(name)
}

/// The folder of the copies of referenced projects in a project's folder `files`: `refs`.
pub fn refs_dir(files: &Path) -> PathBuf {
    files.join("refs")
}

/// The copy of referenced project `project` in a project's folder `files` ([Store::self_contain](crate::Store::self_contain)):
/// `refs/<project id in hex>.wwt`, its own folder `refs/<project id in hex>.files` beside it.
pub fn ref_file(files: &Path, project: ProjectId) -> PathBuf {
    let mut name = String::with_capacity(2 * project.0.len() + 4);
    for b in project.0 {
        push_fmt!(name, "{b:02x}");
    }
    name.push_str(".wwt");
    refs_dir(files).join(name)
}

/// The project file an unsaved run `run` is saved into, in a project's folder `files`
/// ([Store::save_run](crate::Store::save_run)): `<run id in hex>.run.wwt`.
pub fn saved_run_file(files: &Path, run: RunId) -> PathBuf {
    let mut name = run_name(&run);
    name.push_str(".run.wwt");
    files.join(name)
}

/// The hidden name beside project file `project` that [Store::compact](crate::Store::compact) writes its copy under
/// before renaming it over the project file: `.<name>.compact`. The next open removes one a kill left.
pub fn compact_part(project: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(project.file_name().unwrap_or_default());
    name.push(".compact");
    project.with_file_name(name)
}

/// The stream file of track `track` of run `run`, in a project's folder `files`.
pub fn stream_file(files: &Path, run: RunId, track: TrackId) -> PathBuf {
    let mut name = run_name(&run);
    push_fmt!(name, "-{:016x}.wwt", track.0);
    files.join(name)
}

/// The folder of the piece files of track `track` of run `run`, in a project's folder `files`.
pub fn stream_folder(files: &Path, run: RunId, track: TrackId) -> PathBuf {
    let mut name = run_name(&run);
    push_fmt!(name, "-{:016x}", track.0);
    files.join(name)
}

/// The run and track that the name `name` of a folder of piece files ([stream_folder]) names; None for another name.
pub fn parse_stream_folder(name: &str) -> Option<(RunId, TrackId)> {
    parse_stem(name)
}

/// The run and track a stream file's name `name` ([stream_file]) names; None for another name.
pub fn parse_stream_file(name: &str) -> Option<(RunId, TrackId)> {
    parse_stem(name.strip_suffix(".wwt")?)
}

/// The run and track of a name `<run id>-<track id>`.
fn parse_stem(name: &str) -> Option<(RunId, TrackId)> {
    let (run, rest) = name.split_at_checked(2 * RunId::LEN)?;
    let track = rest.strip_prefix('-')?;
    if track.len() != 16 || !track.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    Some((parse_run_name(run)?, TrackId(u64::from_str_radix(track, 16).ok()?)))
}

/// A run's id in hex, the record hash then the nonce (big endian), 48 digits: how its files are named.
pub fn run_name(id: &RunId) -> String {
    let mut s = String::with_capacity(2 * RunId::LEN);
    for b in id.record {
        push_fmt!(s, "{b:02x}");
    }
    push_fmt!(s, "{:016x}", id.nonce);
    s
}

/// The run id of a name made by [run_name].
pub fn parse_run_name(name: &str) -> Option<RunId> {
    if name.len() != 2 * RunId::LEN || !name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let (record_hex, nonce_hex) = name.split_at(32);
    let mut record = [0u8; 16];
    for (i, b) in record.iter_mut().enumerate() {
        *b = u8::from_str_radix(record_hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    let nonce = u64::from_str_radix(nonce_hex, 16).ok()?;
    Some(RunId { record, nonce })
}

/// Open the file at `path`; None when it isn't there.
pub(crate) fn open_piece<T, E: Missing>(path: &Path, open: impl FnOnce(&Path) -> Result<T, E>) -> Result<Option<T>, E> {
    match open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.missing() => Ok(None),
        Err(e) => Err(e),
    }
}

/// An open's error that can say the file isn't there.
pub(crate) trait Missing {
    /// Whether the open failed because no file has the name.
    fn missing(&self) -> bool;
}

impl Missing for std::io::Error {
    fn missing(&self) -> bool {
        self.kind() == std::io::ErrorKind::NotFound
    }
}

impl Missing for ww_tape_fs::FsError {
    fn missing(&self) -> bool {
        matches!(self, Self::Io { error, .. } if error.kind() == std::io::ErrorKind::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_names_round_trip() {
        let id = RunId { record: [0xab; 16], nonce: 0x0102_0304_0506_0708 };
        let name = run_name(&id);
        assert_eq!(name.len(), 48);
        assert!(name.ends_with("0102030405060708"));
        assert_eq!(parse_run_name(&name), Some(id));
        assert_eq!(parse_run_name(&name.to_uppercase()), None);
        assert_eq!(parse_run_name("events"), None);
    }

    #[test]
    fn a_stream_file_is_named_by_run_and_track() {
        let files = files_dir(Path::new("/p/capture.wwt"));
        assert_eq!(files, Path::new("/p/capture.files"));
        let id = RunId { record: [0; 16], nonce: 1 };
        let path = stream_file(&files, id, TrackId(0xab));
        let name = path.file_name().and_then(|n| n.to_str()).expect("a name");
        assert_eq!(name, format!("{}-00000000000000ab.wwt", run_name(&id)));
        assert_eq!(parse_stream_file(name), Some((id, TrackId(0xab))));
        assert_eq!(parse_stream_folder(name), None);
        let folder = stream_folder(&files, id, TrackId(0xab));
        assert_eq!(folder, path.with_extension(""));
        let name = folder.file_name().and_then(|n| n.to_str()).expect("a name");
        assert_eq!((parse_stream_folder(name), parse_stream_file(name)), (Some((id, TrackId(0xab))), None));
    }

    #[test]
    fn a_file_not_there_opens_as_none() {
        let path = Path::new("p.wwt");
        assert_eq!(
            open_piece(path, |p| Ok::<_, std::io::Error>(p.to_path_buf())).expect("opened"),
            Some(path.to_path_buf())
        );
        let none = open_piece(path, |_| Err::<(), std::io::Error>(std::io::ErrorKind::NotFound.into()));
        assert_eq!(none.expect("no error"), None);
        let denied = open_piece(path, |_| Err::<(), std::io::Error>(std::io::ErrorKind::PermissionDenied.into()));
        assert_eq!(denied.expect_err("not a missing file").kind(), std::io::ErrorKind::PermissionDenied);
    }
}
