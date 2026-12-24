//! A module as its two files tell it: the program and the shape file beside it.

use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use eventfull_module_api::{SHAPE_FILE_SUFFIX, SHAPE_MAX, Shape, ShapeError, ShapeOwned};
use exact_units::Bytes;
use sha2::{Digest, Sha256};
use shrink_wrap::DeserializeShrinkWrapOwned;

/// The largest program a host hashes. Without a limit, one file made of holes would keep a host busy for hours.
pub(crate) const PROGRAM_MAX: Bytes<u64> = Bytes::new(1 << 30);

/// The bytes of a program hashed at once.
const PIECE_LEN: usize = 64 << 10;

/// The hex digits of a hash as text.
const HASH_TEXT_LEN: usize = 64;

/// A program, its shape and the hash of both files. Read without starting the program.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModuleFile {
    /// The program.
    pub program: PathBuf,
    /// What it says about itself, within every limit.
    pub shape: ShapeOwned,
    /// The program and its shape file together.
    pub hash: ModuleHash,
}

/// The SHA-256 of a program and its shape file together: either one changed is another module.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleHash([u8; 32]);

impl ModuleHash {
    /// The hash of a shape file's bytes and of what `program` still gives, at most [PROGRAM_MAX].
    ///
    /// The shape's length goes first and the program's last, so bytes moved from one file to the other give another
    /// hash.
    fn of(shape: &[u8], mut program: impl Read) -> io::Result<Self> {
        let mut hasher = Sha256::new();
        hasher.update((shape.len() as u64).to_le_bytes());
        hasher.update(shape);
        let mut piece = vec![0; PIECE_LEN];
        let mut len = 0u64;
        loop {
            let read = match program.read(&mut piece) {
                Ok(0) => break,
                Ok(read) => read,
                Err(cause) if cause.kind() == io::ErrorKind::Interrupted => continue,
                Err(cause) => return Err(cause),
            };
            let bytes = piece.get(..read).ok_or_else(|| io::Error::other("a read gave more bytes than were asked for"))?;
            hasher.update(bytes);
            len = len.saturating_add(read as u64);
            program_len(len)?;
        }
        hasher.update(len.to_le_bytes());
        Ok(Self(hasher.finalize().into()))
    }

    /// The hash [Display](fmt::Display) wrote: 64 lower-case hex digits. `None` for any other text.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if text.len() != HASH_TEXT_LEN {
            return None;
        }
        let (pairs, _) = text.as_bytes().as_chunks::<2>();
        let mut hash = [0; 32];
        for (byte, [high, low]) in hash.iter_mut().zip(pairs) {
            *byte = (hex_digit(*high)? << 4) | hex_digit(*low)?;
        }
        Some(Self(hash))
    }
}

/// The value of a lower-case hex digit.
const fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// Refuses a program longer than [PROGRAM_MAX].
fn program_len(len: u64) -> io::Result<()> {
    if Bytes::new(len) > PROGRAM_MAX {
        Err(io::Error::new(io::ErrorKind::FileTooLarge, "a module's program may have at most 1 GiB"))
    } else {
        Ok(())
    }
}

impl fmt::Display for ModuleHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ModuleHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModuleHash({self})")
    }
}

/// Reads the shape file of `program` and hashes both files. Never starts the program.
///
/// Each file is opened once, and its kind, length and bytes come from that open file. Only plain files are read: a
/// link, a pipe or a device is refused without waiting for it. The files can still change afterwards, so
/// [start](crate::start) reads a copy that only the host can write. It reads the whole program, up to 1 GiB, so it does
/// not belong on the thread of a window.
///
/// On Windows a file whose bytes are not in place is refused too, such as a deduplicated one or one a cloud drive has
/// not fetched. No test covers this.
///
/// # Errors
///
/// No shape file, one that is too long or not a shape, or a file that can't be read.
pub fn read_module(program: &Path) -> Result<ModuleFile, ModuleFileError> {
    let file = shape_file_of(program);
    let bytes = match read_shape_file(&file) {
        Ok(bytes) => bytes,
        Err(cause) if cause.kind() == io::ErrorKind::NotFound => return Err(ModuleFileError::NoShape { program: program.to_owned() }),
        Err(cause) => return Err(ModuleFileError::Io { file, cause }),
    };
    if bytes.len() > SHAPE_MAX {
        return Err(ModuleFileError::TooLong { file });
    }
    let shape = match checked(&bytes) {
        Ok(shape) => shape,
        Err(cause) => return Err(ModuleFileError::Shape { file, cause }),
    };
    match hash_program(&bytes, program) {
        Ok(hash) => Ok(ModuleFile { program: program.to_owned(), shape, hash }),
        Err(cause) => Err(ModuleFileError::Io { file: program.to_owned(), cause }),
    }
}

/// The path of the shape file of `program`: its whole name with [SHAPE_FILE_SUFFIX] after it.
pub(crate) fn shape_file_of(program: &Path) -> PathBuf {
    let mut name = OsString::from(program);
    name.push(SHAPE_FILE_SUFFIX);
    PathBuf::from(name)
}

/// The bytes of a shape file, at most one more than a shape may have.
fn read_shape_file(file: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_plain(file)?.take(SHAPE_MAX as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The shape in `bytes`, checked before anything of it is copied.
fn checked(bytes: &[u8]) -> Result<ShapeOwned, ShapeError> {
    Shape::read(bytes)?;
    Ok(ShapeOwned::from_ww_bytes_owned(bytes)?)
}

/// The hash of `shape` and the program at `program`.
fn hash_program(shape: &[u8], program: &Path) -> io::Result<ModuleHash> {
    let program = open_plain(program)?;
    program_len(program.metadata()?.len())?;
    ModuleHash::of(shape, program)
}

/// Opens a plain file to read. Refuses a link, a folder, a pipe and a device, and never waits for the other end of a pipe.
pub(crate) fn open_plain(path: &Path) -> io::Result<File> {
    let file = open_no_link(path)?;
    let about = file.metadata()?;
    let kind = about.file_type();
    if kind.is_symlink() {
        Err(link_refused())
    } else if is_elsewhere(&about) {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "its bytes are kept elsewhere, by a cloud drive or by deduplication: put a full copy in its place",
        ))
    } else if kind.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "it is not a plain file"))
    }
}

/// Whether the open file only stands for bytes kept elsewhere: read as it was opened, it would not give them.
#[cfg(windows)]
fn is_elsewhere(about: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    /// `FILE_ATTRIBUTE_REPARSE_POINT`.
    const REPARSE_POINT: u32 = 0x400;

    about.file_attributes() & REPARSE_POINT != 0
}

/// Whether the open file only stands for bytes kept elsewhere. Here the system gives the bytes themselves.
#[cfg(not(windows))]
const fn is_elsewhere(_about: &Metadata) -> bool {
    false
}

/// What is said of a link in the place of a module's file or folder.
pub(crate) fn link_refused() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "it is a link, whose target can change: put a copy in its place")
}

/// Opens `path` without following a link at its end and without waiting.
#[cfg(unix)]
fn open_no_link(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    use rustix::fs::OFlags;
    use rustix::io::Errno;

    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    match OpenOptions::new().read(true).custom_flags(flags.bits().cast_signed()).open(path) {
        Err(cause) if Errno::from_io_error(&cause) == Some(Errno::LOOP) => Err(link_refused()),
        opened => opened,
    }
}

/// Opens `path`; a link at its end is opened itself, not its target.
#[cfg(windows)]
fn open_no_link(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    /// `FILE_FLAG_OPEN_REPARSE_POINT` of `CreateFileW`.
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path)
}

/// Opens `path`. No system of this kind has modules on disk.
#[cfg(not(any(unix, windows)))]
fn open_no_link(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

/// Why a program is not a module the host can use.
#[derive(Debug)]
#[non_exhaustive]
pub enum ModuleFileError {
    /// No shape file is beside the program. It is never started to find out.
    NoShape {
        /// The program.
        program: PathBuf,
    },
    /// The shape file is longer than a shape may be.
    TooLong {
        /// The shape file.
        file: PathBuf,
    },
    /// The shape file does not hold a shape the host takes.
    Shape {
        /// The shape file.
        file: PathBuf,
        /// What is wrong with it.
        cause: ShapeError,
    },
    /// The program, its shape file or a folder of modules could not be read, or is not what it should be.
    Io {
        /// Which file or folder.
        file: PathBuf,
        /// What the system said.
        cause: io::Error,
    },
}

impl fmt::Display for ModuleFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoShape { program } => write!(f, "{} has no shape file beside it", program.display()),
            Self::TooLong { file } => write!(f, "the shape file {} is too long", file.display()),
            Self::Shape { file, .. } => write!(f, "the shape file {} is refused", file.display()),
            Self::Io { file, .. } => write!(f, "{} can't be read", file.display()),
        }
    }
}

impl std::error::Error for ModuleFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoShape { .. } | Self::TooLong { .. } => None,
            Self::Shape { cause, .. } => Some(cause),
            Self::Io { cause, .. } => Some(cause),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{ModuleHash, PIECE_LEN};

    #[test]
    fn bytes_moved_between_the_two_files_give_another_hash() {
        let bytes = [0u8; 24];
        let hashes: BTreeSet<_> = (0..=bytes.len())
            .map(|at| {
                let (shape, program) = bytes.split_at(at);
                ModuleHash::of(shape, program).expect("a hash")
            })
            .collect();
        assert_eq!(hashes.len(), bytes.len() + 1, "each split has a hash of its own");
    }

    #[test]
    fn every_piece_of_a_long_program_counts() {
        let program = vec![7u8; 2 * PIECE_LEN + 1];
        let hash = ModuleHash::of(b"shape", program.as_slice()).expect("a hash");
        for at in [0, PIECE_LEN - 1, PIECE_LEN, 2 * PIECE_LEN] {
            let mut other = program.clone();
            *other.get_mut(at).expect("a byte of the program") = 8;
            assert_ne!(ModuleHash::of(b"shape", other.as_slice()).expect("a hash"), hash, "byte {at}");
        }
    }

    #[test]
    fn a_hash_reads_back_from_its_text_and_from_no_other() {
        let hash = ModuleHash::of(b"shape", b"program".as_slice()).expect("a hash");
        let text = hash.to_string();
        assert_eq!(ModuleHash::parse(&text), Some(hash));
        assert_eq!(ModuleHash::parse(&"A".repeat(64)), None, "upper case");
        let (_, short) = text.split_at(1);
        assert_eq!(ModuleHash::parse(&format!("+{short}")), None, "a sign");
        assert_eq!(ModuleHash::parse(short), None, "too short");
        assert_eq!(ModuleHash::parse(&format!("{text}0")), None, "too long");
        assert_eq!(ModuleHash::parse(&"é".repeat(32)), None, "no hex digits");
    }
}
