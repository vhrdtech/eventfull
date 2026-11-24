//! Where a run's files are: `<root>/<run id>/events/<seq>.wwt` and `<root>/<run id>/<track id>/<seq>.wwt`.

use eventfull_time::push_fmt;
use std::path::{Path, PathBuf};

use eventfull_core::{RunId, TrackId};

/// Name of the folder of a run's event and span tracks.
pub const EVENTS_DIR: &str = "events";

/// The folder of one run: its chains of tape pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDir {
    path: PathBuf,
    id: RunId,
}

impl RunDir {
    /// The folder of run `id` under `root`.
    pub fn new(root: &Path, id: RunId) -> Self {
        Self { path: root.join(run_dir_name(&id)), id }
    }

    /// A run folder at `path`, its id read from its name; None when the name is not a run id.
    pub fn at(path: &Path) -> Option<Self> {
        let id = parse_run_dir_name(path.file_name()?.to_str()?)?;
        Some(Self { path: path.to_path_buf(), id })
    }

    pub fn id(&self) -> RunId {
        self.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The chain of the event and span tracks.
    pub fn events(&self) -> PathBuf {
        self.path.join(EVENTS_DIR)
    }

    /// The chain of series track `track`.
    pub fn series(&self, track: TrackId) -> PathBuf {
        self.path.join(format!("{:016x}", track.0))
    }

    /// The series chains in the folder, by track id: every folder named as [Self::series] names one.
    pub fn series_chains(&self) -> std::io::Result<Vec<(TrackId, PathBuf)>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(&self.path)? {
            let path = e?.path();
            if let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(parse_series_dir_name)
                && path.is_dir()
            {
                out.push((id, path));
            }
        }
        out.sort();
        Ok(out)
    }
}

/// The track id of a series chain's folder name: 16 lowercase hex digits.
pub fn parse_series_dir_name(name: &str) -> Option<TrackId> {
    if name.len() != 16 || !name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    u64::from_str_radix(name, 16).ok().map(TrackId)
}

/// The folder name of a run: its id in hex, the record hash then the nonce (big endian), 48 digits.
pub fn run_dir_name(id: &RunId) -> String {
    let mut s = String::with_capacity(2 * RunId::LEN);
    for b in id.record {
        push_fmt!(s, "{b:02x}");
    }
    push_fmt!(s, "{:016x}", id.nonce);
    s
}

/// The run id of a folder name made by [run_dir_name].
pub fn parse_run_dir_name(name: &str) -> Option<RunId> {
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

/// The piece files of a chain folder, by name (which sorts in chain order); files not named as pieces are left out.
pub fn piece_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_piece_name))
        .collect();
    files.sort();
    Ok(files)
}

/// Open the piece whose final name is `done`, or its partial file: the final name, else the partial, else the final
/// again (renamed between the two). None when neither is there.
pub(crate) fn open_piece<T, E: Missing>(done: &Path, mut open: impl FnMut(&Path) -> Result<T, E>) -> Result<Option<T>, E> {
    let partial = crate::layout::partial_name(done);
    for path in [done, partial.as_path(), done] {
        match open(path) {
            Ok(f) => return Ok(Some(f)),
            Err(e) if e.missing() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// The name a piece is written under until it is finished: `NAME.partial`.
pub(crate) fn partial_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".partial");
    PathBuf::from(name)
}

/// The name of the lock file a piece's writer holds beside it: `NAME.lock`.
pub(crate) fn lock_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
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

/// Whether `name` is a piece file's name as ww_tape's `piece_name` makes it (`00000003.wwt`), finished or not; never
/// the lock file a piece's writer holds beside it (`00000003.wwt.lock`).
pub(crate) fn is_piece_name(name: &str) -> bool {
    piece_seq(name).is_some()
}

/// The seq a piece file `name` is named by: `00000003.wwt` or `00000003.wwt.partial`; None for another name.
pub(crate) fn piece_seq(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".wwt").or_else(|| name.strip_suffix(".wwt.partial"))?;
    (stem.len() == 8 && stem.bytes().all(|b| b.is_ascii_digit())).then(|| stem.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_dir_names_round_trip() {
        let id = RunId { record: [0xab; 16], nonce: 0x0102_0304_0506_0708 };
        let name = run_dir_name(&id);
        assert_eq!(name.len(), 48);
        assert!(name.ends_with("0102030405060708"));
        assert_eq!(parse_run_dir_name(&name), Some(id));
        assert_eq!(parse_run_dir_name(&name.to_uppercase()), None);
        assert_eq!(parse_run_dir_name("events"), None);
        assert_eq!(parse_series_dir_name("00000000000000ab"), Some(TrackId(0xab)));
        assert_eq!(parse_series_dir_name("events"), None);
    }

    #[test]
    fn a_piece_renamed_between_two_opens_is_opened_by_its_final_name() {
        let done = Path::new("00000003.wwt");
        // the final name is not there yet, the partial is gone by the time it is opened
        let mut tried = Vec::new();
        let opened = open_piece(done, |p| {
            tried.push(p.to_path_buf());
            if tried.len() < 3 {
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            } else {
                Ok(p.to_path_buf())
            }
        });
        assert_eq!(opened.expect("opened"), Some(done.to_path_buf()));
        assert_eq!(tried, [done.to_path_buf(), crate::layout::partial_name(done), done.to_path_buf()]);
        let none = open_piece(done, |_| Err::<(), std::io::Error>(std::io::ErrorKind::NotFound.into()));
        assert_eq!(none.expect("no error"), None);
        let denied = open_piece(done, |_| Err::<(), std::io::Error>(std::io::ErrorKind::PermissionDenied.into()));
        assert_eq!(denied.expect_err("not a missing file").kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn piece_names() {
        assert!(is_piece_name(&ww_tape_fs::piece_name(3)));
        assert!(is_piece_name("00000000.wwt.partial"));
        assert!(!is_piece_name("0000000.wwt"));
        assert!(!is_piece_name("notes.txt"));
        let lock = crate::layout::lock_name(Path::new(&ww_tape_fs::piece_name(3)));
        assert!(!is_piece_name(&lock.to_string_lossy()), "a piece's lock file is no piece");
    }
}
