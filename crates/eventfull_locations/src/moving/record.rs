//! The move file: what a move that has not ended says about the project it moved.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use exact_units::Bytes;
use exact_units::origins::UnixNanos;
use sha2::Digest;

use super::files::{files_of, in_dir, modified, same_file, sync_dir};
use crate::{App, Error, LocationId, MoveError};

/// Most of a move file read.
const MOVE_FILE_SIZE_MAX: Bytes<u64> = Bytes::new(16 * 1024 * 1024);

/// The SHA-256 of a file's bytes, written as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    /// The hash of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }

    /// The hash written as 64 hex digits; none for any other text.
    pub fn parse(hex: &str) -> Option<Self> {
        let hex = hex.as_bytes();
        if hex.len() != 64 {
            return None;
        }
        let mut bytes = [0u8; 32];
        let (pairs, _) = hex.as_chunks::<2>();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            let digit = |d: u8| char::from(d).to_digit(16).and_then(|d| u8::try_from(d).ok());
            *byte = (digit(*high)? << 4) | digit(*low)?;
        }
        Some(Self(bytes))
    }
}

impl core::fmt::Display for Sha256 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl core::fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Sha256({self})")
    }
}

/// A writer that hashes what passes through it and counts the bytes.
pub(crate) struct Hasher<W> {
    inner: W,
    hasher: sha2::Sha256,
    size: u64,
}

impl<W: Write> Hasher<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self { inner, hasher: sha2::Sha256::new(), size: 0 }
    }

    /// The writer, the hash and the size of everything written.
    pub(crate) fn finish(self) -> (W, Sha256, Bytes<u64>) {
        (self.inner, Sha256(self.hasher.finalize().into()), Bytes::new(self.size))
    }
}

impl<W: Write> Write for Hasher<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        let written = buf.get(..n).ok_or_else(|| io::Error::other("a write reported more bytes than it was given"))?;
        self.hasher.update(written);
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A file of a moved project, as the move file names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedFile {
    /// Its path in the project, parts joined by `/`: in the project's folder, or beside the project file.
    pub path: String,
    /// Its size; the move file names it `size_bytes`.
    pub size: Bytes<u64>,
    /// When the source was last written; the move file names it `mtime_ns`.
    pub modified: UnixNanos<i64>,
    /// The SHA-256 of its bytes; none for a file renamed or linked, which keeps the source's bytes.
    pub sha256: Option<Sha256>,
}

impl MovedFile {
    /// The file a move file's table names; none when the table is not one.
    fn parse(table: &toml_edit::Table) -> Option<Self> {
        let sha256 = match table.get("sha256") {
            Some(hex) => Some(Sha256::parse(hex.as_str()?)?),
            None => None,
        };
        Some(Self {
            path: table.get("path")?.as_str()?.to_owned(),
            size: Bytes::new(u64::try_from(table.get("size_bytes")?.as_integer()?).ok()?),
            modified: UnixNanos::from_raw(table.get("mtime_ns")?.as_integer()?),
            sha256,
        })
    }
}

/// How a move placed its copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placing {
    /// Its files were copied, each read back and compared.
    Copied,
    /// Its files are hard links to the source's: Zyablik 0.9.2 moved so on one file system. The move file names it
    /// `linked = true`.
    Linked,
    /// The project was renamed into place, on one file system. The move file names it `renamed = true`.
    Renamed,
}

/// What a move file says: where the project came from and what it held.
///
/// ```toml
/// # A move of ... (the app's move head)
/// broadcast = "alice-77942181ced3"  # the project's name
/// from = "0f8e…"                    # the location it came from
/// linked = false
/// renamed = true                    # renamed into place; absent: copied
/// shape = "file"                    # a project file with its folder; absent: a folder
/// file = "take.wwt"                 # a folder's project file; absent: `<broadcast>.wwt`
/// source = "sub/alice.wwt"          # its path in `from`; absent: the copy's path
/// copy = true                       # a copy from another library; absent: a move
///
/// [[files]]
/// path = "alice.wwt"
/// size_bytes = 7
/// mtime_ns = 1766102400000000000
/// sha256 = "…"                      # copied files only
/// ```
///
/// Zyablik 0.9.2 wrote the keys `broadcast`, `from`, `linked`, `copy` and `files`; its move files read unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRecord {
    /// The project's name: its folder's name, or its project file's name without `.wwt`. The move file names it
    /// `broadcast`, as Zyablik first wrote it.
    pub name: String,
    /// The location the project came from.
    pub from: LocationId,
    /// How the copy was placed.
    pub placing: Placing,
    /// Whether the project is a project file with its folder beside it, rather than a folder.
    pub file_shape: bool,
    /// A folder's project file, its path there with parts joined by `/`; none for `<name>.wwt`.
    pub file: Option<String>,
    /// The source's path in the location it came from, parts joined by `/`; none for the copy's own path.
    pub source: Option<String>,
    /// Whether it is a copy from another library, whose source stays where it is.
    pub copy: bool,
    /// The source's files.
    pub files: Vec<MovedFile>,
}

impl MoveRecord {
    /// The move file of `app` at `path`; none when there is none.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] for a file that does not read, [`MoveError::MoveFile`] for one that is no move file.
    pub fn read(path: &Path) -> Result<Option<Self>, Error> {
        let mut text = String::new();
        match File::open(path).and_then(|f| f.take(MOVE_FILE_SIZE_MAX.get()).read_to_string(&mut text)) {
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(None),
            Err(source) => return Err(Error::Io { path: path.to_owned(), source }),
        }
        Self::parse(&text)
            .map(Some)
            .map_err(|why| MoveError::MoveFile { path: path.to_owned(), why }.into())
    }

    /// The record the text `text` holds; keys it does not know are passed over.
    fn parse(text: &str) -> Result<Self, String> {
        let doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
        let text_of = |key: &str| doc.get(key).and_then(|v| v.as_str()).ok_or_else(|| format!("no text `{key}`"));
        let flag = |key: &str| match doc.get(key) {
            Some(v) => v.as_bool().ok_or_else(|| format!("`{key}` is not true or false")),
            None => Ok(false),
        };
        let name = text_of("broadcast")?.to_owned();
        let from = LocationId::parse(text_of("from")?).ok_or("`from` is not 32 hex digits")?;
        let linked = doc.get("linked").and_then(|v| v.as_bool()).ok_or("`linked` is not true or false")?;
        let placing = match (linked, flag("renamed")?) {
            (false, false) => Placing::Copied,
            (true, false) => Placing::Linked,
            (false, true) => Placing::Renamed,
            (true, true) => return Err("both `linked` and `renamed`".to_owned()),
        };
        let file_shape = match doc.get("shape") {
            None => false,
            Some(shape) => match shape.as_str() {
                Some("folder") => false,
                Some("file") => true,
                _ => return Err("`shape` is neither `folder` nor `file`".to_owned()),
            },
        };
        let text_or_none = |key: &str| match doc.get(key) {
            Some(v) => v.as_str().map(|v| Some(v.to_owned())).ok_or_else(|| format!("`{key}` is no text")),
            None => Ok(None),
        };
        let (source, file) = (text_or_none("source")?, text_or_none("file")?);
        let files = match doc.get("files") {
            Some(list) => list
                .as_array_of_tables()
                .and_then(|tables| tables.iter().map(MovedFile::parse).collect::<Option<_>>())
                .ok_or("`files` is not a list of files with `path`, `size_bytes` and `mtime_ns`")?,
            None => Vec::new(),
        };
        Ok(Self {
            name,
            from,
            placing,
            file_shape,
            file,
            source,
            copy: flag("copy")?,
            files,
        })
    }

    /// The record as its file holds it, under `app`'s move head.
    pub(crate) fn to_text(&self, app: &App) -> Result<String, Error> {
        let mut doc = toml_edit::DocumentMut::new();
        doc.insert("broadcast", toml_edit::value(self.name.as_str()));
        doc.insert("from", toml_edit::value(self.from.to_string()));
        doc.insert("linked", toml_edit::value(self.placing == Placing::Linked));
        if self.placing == Placing::Renamed {
            doc.insert("renamed", toml_edit::value(true));
        }
        if self.file_shape {
            doc.insert("shape", toml_edit::value("file"));
        }
        if let Some(file) = &self.file {
            doc.insert("file", toml_edit::value(file.as_str()));
        }
        if let Some(source) = &self.source {
            doc.insert("source", toml_edit::value(source.as_str()));
        }
        if self.copy {
            doc.insert("copy", toml_edit::value(true));
        }
        let mut files = toml_edit::ArrayOfTables::new();
        for file in &self.files {
            let size = i64::try_from(file.size.get()).map_err(|e| Error::Io {
                path: PathBuf::from(&file.path),
                source: io::Error::new(io::ErrorKind::InvalidData, e),
            })?;
            let mut table = toml_edit::Table::new();
            table.insert("path", toml_edit::value(file.path.as_str()));
            table.insert("size_bytes", toml_edit::value(size));
            table.insert("mtime_ns", toml_edit::value(file.modified.raw()));
            if let Some(sha256) = file.sha256 {
                table.insert("sha256", toml_edit::value(sha256.to_string()));
            }
            files.push(table);
        }
        if !files.is_empty() {
            doc.insert("files", toml_edit::Item::ArrayOfTables(files));
        }
        Ok(format!("# {}\n{doc}", app.move_head))
    }

    /// Writes the record to the move file `path`, in a folder that exists, and syncs it and the folder.
    pub(crate) fn write(&self, app: &App, path: &Path) -> Result<(), Error> {
        let io_error = |source| Error::Io { path: path.to_owned(), source };
        let mut file = File::create(path).map_err(io_error)?;
        file.write_all(self.to_text(app)?.as_bytes()).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        path.parent().map_or(Ok(()), sync_dir)
    }

    /// Whether the source `source` holds nothing the copy `copy` lacks: each of its files is one the record names, of
    /// the size and last written when the record says, or for links the copy's file itself. A source whose removal
    /// stopped halfway holds fewer files and still matches. Removing a source that matches loses nothing. `tops` names
    /// a project file and its folder in both, or none for folders; `skip` is the move file's path, left out.
    ///
    /// # Errors
    ///
    /// The errors of reading the folders.
    pub(crate) fn matches(&self, (source, copy): (&Path, &Path), tops: Option<&[String; 2]>, skip: &str) -> Result<bool, Error> {
        let recorded: BTreeMap<&str, &MovedFile> = self.files.iter().map(|f| (f.path.as_str(), f)).collect();
        for (path, size) in files_of(source, tops, skip)? {
            let Some(file) = recorded.get(path.as_str()) else {
                return Ok(false);
            };
            if file.size != size {
                return Ok(false);
            }
            let (here, there) = (in_dir(source, &path), in_dir(copy, &path));
            let same = if self.placing == Placing::Linked {
                same_file(&here, &there)?
            } else {
                file.modified == modified(&here)?
            };
            if !same {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Membership;

    const ZYABLIK: App = App {
        marker: ".zyablik-library.toml",
        head: "A location of a Zyablik library. Zyablik writes into this folder only while this file is in it.",
        membership: Membership::BaseLibrary,
        move_file: ".zyablik-move.toml",
        move_head: "A move of this project between locations of a Zyablik library has not ended. Zyablik removes this file when it ends.",
    };

    /// A move file Zyablik 0.9.2 wrote is written back to the same bytes.
    #[test]
    fn zyablik_move_files_are_written_back_byte_for_byte() {
        for text in [
            include_str!("../../tests/it/fixtures/zyablik-0.9.2/moves/linked.toml"),
            include_str!("../../tests/it/fixtures/zyablik-0.9.2/moves/copied.toml"),
        ] {
            assert_eq!(MoveRecord::parse(text).unwrap().to_text(&ZYABLIK).unwrap(), text);
        }
    }

    #[test]
    fn a_record_reads_back_as_written() {
        let record = MoveRecord {
            name: "take 1".to_owned(),
            from: LocationId::new_random(),
            placing: Placing::Renamed,
            file_shape: true,
            file: Some("in/take.wwt".to_owned()),
            source: Some("sub/take 1.wwt".to_owned()),
            copy: true,
            files: vec![MovedFile {
                path: "take 1.wwt".to_owned(),
                size: Bytes::new(7),
                modified: UnixNanos::from_raw(-3),
                sha256: Some(Sha256::of(b"project")),
            }],
        };
        assert_eq!(MoveRecord::parse(&record.to_text(&ZYABLIK).unwrap()), Ok(record));
    }

    #[test]
    fn a_file_that_is_no_move_file_says_why() {
        let id = "0".repeat(32);
        for (text, why) in [
            ("broadcast = ".to_owned(), ""),
            (format!("from = \"{id}\"\nlinked = false\n"), "no text `broadcast`"),
            ("broadcast = \"a\"\nfrom = \"0f\"\nlinked = false\n".to_owned(), "`from` is not 32 hex digits"),
            (format!("broadcast = \"a\"\nfrom = \"{id}\"\n"), "`linked`"),
            (format!("broadcast = \"a\"\nfrom = \"{id}\"\nlinked = true\nrenamed = true\n"), "both"),
            (format!("broadcast = \"a\"\nfrom = \"{id}\"\nlinked = false\nshape = \"disk\"\n"), "`shape`"),
            (format!("broadcast = \"a\"\nfrom = \"{id}\"\nlinked = false\nfiles = 3\n"), "`files`"),
        ] {
            let refused = MoveRecord::parse(&text).unwrap_err();
            assert!(refused.contains(why), "{text:?}: {refused}");
        }
    }

    #[test]
    fn a_hash_reads_back_from_its_text_and_nothing_else_reads() {
        let hash = Sha256::of(b"project");
        assert_eq!(Sha256::parse(&hash.to_string()), Some(hash));
        assert_eq!(Sha256::parse(&"g".repeat(64)), None);
        assert_eq!(Sha256::parse("00"), None);
        let mut hasher = Hasher::new(Vec::new());
        hasher.write_all(b"pro").unwrap();
        hasher.write_all(b"ject").unwrap();
        let (written, found, size) = hasher.finish();
        assert_eq!((written.as_slice(), found, size.get()), (b"project".as_slice(), hash, 7));
    }
}
