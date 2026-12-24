//! A module as its two files tell it: the program and the shape file beside it.

use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use eventfull_module_api::{SHAPE_FILE_SUFFIX, SHAPE_MAX, Shape, ShapeError, ShapeOwned, misleads};
use exact_units::Bytes;
use sha2::{Digest, Sha256};
use shrink_wrap::DeserializeShrinkWrapOwned;

/// The largest program a host hashes. Without a limit, one file made of holes would keep a host busy for hours.
pub(crate) const PROGRAM_MAX: Bytes<u64> = Bytes::new(1 << 30);

/// The bytes of all programs hashed to list the modules once.
const PROGRAMS_LEN_MAX: Bytes<u64> = Bytes::new(4 << 30);

/// The bytes of all shape files read to list the modules once. The list keeps what they say in memory.
const SHAPES_LEN_MAX: Bytes<u64> = Bytes::new(64 << 20);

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
    /// The hash of a shape file's bytes and of what `program` still gives, which must be `expected` bytes: a program
    /// that grows is not followed.
    ///
    /// The shape's length goes first and the program's last, so bytes moved from one file to the other give another
    /// hash.
    fn of(shape: &[u8], mut program: impl Read, expected: u64) -> io::Result<Self> {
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
            if len > expected {
                break;
            }
        }
        if len != expected {
            return Err(io::Error::other("its length changed while it was read"));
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

/// What may still be read. Once a file does not fit, nothing after it is read.
#[derive(Debug)]
pub(crate) struct ReadRoom {
    /// Of programs.
    programs: Bytes<u64>,
    /// Of shape files.
    shapes: Bytes<u64>,
    /// Whether a file did not fit.
    full: bool,
}

impl ReadRoom {
    /// The room to list all modules once.
    pub(crate) const fn of_all() -> Self {
        Self { programs: PROGRAMS_LEN_MAX, shapes: SHAPES_LEN_MAX, full: false }
    }

    /// The room for one module, however large it may be.
    const fn of_one() -> Self {
        Self {
            programs: PROGRAM_MAX,
            shapes: Bytes::new(SHAPE_MAX as u64),
            full: false,
        }
    }

    /// Takes room for a program of `len` bytes. Whether it fits.
    fn take_program(&mut self, len: u64) -> bool {
        Self::take(&mut self.programs, &mut self.full, len)
    }

    /// Takes room for a shape file of `len` bytes. Whether it fits.
    fn take_shape(&mut self, len: u64) -> bool {
        Self::take(&mut self.shapes, &mut self.full, len)
    }

    fn take(room: &mut Bytes<u64>, full: &mut bool, len: u64) -> bool {
        match room.get().checked_sub(len) {
            Some(left) if !*full => *room = Bytes::new(left),
            _ => *full = true,
        }
        !*full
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
/// not fetched. The tests cover links, which are refused by the same attribute.
///
/// # Errors
///
/// No shape file, one that is too long or not a shape, a file that can't be read, or a program whose length changes
/// while it is read.
pub fn read_module(program: &Path) -> Result<ModuleFile, ModuleFileError> {
    read_within(program, &mut ReadRoom::of_one())
}

/// [read_module], as far as `room` has room for the files.
pub(crate) fn read_within(program: &Path, room: &mut ReadRoom) -> Result<ModuleFile, ModuleFileError> {
    if room.full {
        return Err(ModuleFileError::Skipped { program: program.to_owned() });
    }
    let file = shape_file_of(program);
    let bytes = match read_shape_file(&file) {
        Ok(bytes) => bytes,
        Err(cause) if cause.kind() == io::ErrorKind::NotFound => {
            let program = program.to_owned();
            let is_link = fs::symlink_metadata(&program).is_ok_and(|about| about.is_symlink());
            return Err(if is_link {
                ModuleFileError::Io { file: program, cause: link_refused() }
            } else {
                ModuleFileError::NoShape { program }
            });
        }
        Err(cause) => return Err(ModuleFileError::Io { file, cause }),
    };
    // one that is too long was read up to the limit, and counts as that
    if !room.take_shape(bytes.len().min(SHAPE_MAX) as u64) {
        return Err(ModuleFileError::Skipped { program: program.to_owned() });
    }
    if bytes.len() > SHAPE_MAX {
        return Err(ModuleFileError::TooLong { file });
    }
    let shape = match checked(&bytes) {
        Ok(shape) => shape,
        Err(cause) => return Err(ModuleFileError::Shape { file, cause }),
    };
    let hash = hash_program(&bytes, program, room)?;
    Ok(ModuleFile { program: program.to_owned(), shape, hash })
}

/// The path of the shape file of `program`: its whole name with [SHAPE_FILE_SUFFIX] after it.
pub(crate) fn shape_file_of(program: &Path) -> PathBuf {
    let mut name = OsString::from(program);
    name.push(SHAPE_FILE_SUFFIX);
    PathBuf::from(name)
}

/// The bytes of a shape file, at most one more than a shape may have.
fn read_shape_file(file: &Path) -> io::Result<Vec<u8>> {
    read_start(open_plain(file)?)
}

/// What `file` gives, at most one byte more than a shape may have.
fn read_start(file: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(SHAPE_MAX as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The shape in `bytes`, checked before anything of it is copied.
fn checked(bytes: &[u8]) -> Result<ShapeOwned, ShapeError> {
    Shape::read(bytes)?;
    Ok(ShapeOwned::from_ww_bytes_owned(bytes)?)
}

/// The hash of `shape` and the program at `program`. One that is too long, or that `room` has no room for, is not read.
fn hash_program(shape: &[u8], program: &Path, room: &mut ReadRoom) -> Result<ModuleHash, ModuleFileError> {
    let refused = |cause| ModuleFileError::Io { file: program.to_owned(), cause };
    let file = open_plain(program).map_err(refused)?;
    let len = file.metadata().map_err(refused)?.len();
    program_len(len).map_err(refused)?;
    if !room.take_program(len) {
        return Err(ModuleFileError::Skipped { program: program.to_owned() });
    }
    ModuleHash::of(shape, file, len).map_err(refused)
}

/// `path` as text for a dialog or a terminal. A name may hold any character: one that could make the text read as
/// something else, such as a line feed, an escape or a mark of direction, is shown as U+FFFD.
pub fn path_text(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if misleads(c) { char::REPLACEMENT_CHARACTER } else { c })
        .collect()
}

/// Opens a plain file to read. Refuses a link, a folder, a pipe and a device, and never waits for the other end of a pipe.
pub(crate) fn open_plain(path: &Path) -> io::Result<File> {
    let file = open_no_link(path)?;
    let about = file.metadata()?;
    if is_elsewhere(&about) {
        Err(link_refused())
    } else if about.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "it is not a plain file"))
    }
}

/// Whether the open file only stands for bytes kept elsewhere: a link, a deduplicated file, one a cloud drive has not
/// fetched. Read as it was opened, it would not give them.
#[cfg(windows)]
fn is_elsewhere(about: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    /// `FILE_ATTRIBUTE_REPARSE_POINT`.
    const REPARSE_POINT: u32 = 0x400;

    about.file_attributes() & REPARSE_POINT != 0
}

/// Whether the open file only stands for bytes kept elsewhere. Here only a link does, and none is opened.
#[cfg(not(windows))]
const fn is_elsewhere(_about: &Metadata) -> bool {
    false
}

/// What is said of a link in the place of a module's file or folder.
pub(crate) fn link_refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "it is a link or stands for bytes kept elsewhere: put a full copy in its place",
    )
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
    /// More programs are in the module's folder than are read. This one is past the limit, by name.
    TooMany {
        /// The program.
        program: PathBuf,
        /// How many are read.
        max: usize,
    },
    /// Not read, as the modules listed before it have more bytes than are read for one list.
    Skipped {
        /// The program.
        program: PathBuf,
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
            Self::NoShape { program } => write!(f, "{} has no shape file beside it", path_text(program)),
            Self::TooLong { file } => write!(f, "the shape file {} is too long", path_text(file)),
            Self::Shape { file, .. } => write!(f, "the shape file {} is refused", path_text(file)),
            Self::TooMany { program, max } => {
                write!(f, "{} is not read: its folder has more than {max} programs", path_text(program))
            }
            Self::Skipped { program } => {
                write!(f, "{} is not read: the modules before it are too large together", path_text(program))
            }
            Self::Io { file, .. } => write!(f, "{} can't be read", path_text(file)),
        }
    }
}

impl std::error::Error for ModuleFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoShape { .. } | Self::TooLong { .. } | Self::TooMany { .. } | Self::Skipped { .. } => None,
            Self::Shape { cause, .. } => Some(cause),
            Self::Io { cause, .. } => Some(cause),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::{self, Read};
    use std::path::Path;

    use eventfull_module_api::SHAPE_MAX;
    use exact_units::Bytes;

    use super::{ModuleFileError, ModuleHash, PIECE_LEN, ReadRoom, hash_program, path_text, read_start};

    /// The hash of a program that keeps its length.
    fn hash_of(shape: &[u8], program: &[u8]) -> ModuleHash {
        ModuleHash::of(shape, program, program.len() as u64).expect("a hash")
    }

    #[test]
    fn bytes_moved_between_the_two_files_give_another_hash() {
        let bytes = [0u8; 24];
        let hashes: BTreeSet<_> = (0..=bytes.len())
            .map(|at| {
                let (shape, program) = bytes.split_at(at);
                hash_of(shape, program)
            })
            .collect();
        assert_eq!(hashes.len(), bytes.len() + 1, "each split has a hash of its own");
    }

    #[test]
    fn every_piece_of_a_long_program_counts() {
        let program = vec![7u8; 2 * PIECE_LEN + 1];
        let hash = hash_of(b"shape", &program);
        for at in [0, PIECE_LEN - 1, PIECE_LEN, 2 * PIECE_LEN] {
            let mut other = program.clone();
            *other.get_mut(at).expect("a byte of the program") = 8;
            assert_ne!(hash_of(b"shape", &other), hash, "byte {at}");
        }
    }

    #[test]
    fn a_hash_reads_back_from_its_text_and_from_no_other() {
        let hash = hash_of(b"shape", b"program");
        let text = hash.to_string();
        assert_eq!(ModuleHash::parse(&text), Some(hash));
        assert_eq!(ModuleHash::parse(&"A".repeat(64)), None, "upper case");
        let (_, short) = text.split_at(1);
        assert_eq!(ModuleHash::parse(&format!("+{short}")), None, "a sign");
        assert_eq!(ModuleHash::parse(short), None, "too short");
        assert_eq!(ModuleHash::parse(&format!("{text}0")), None, "too long");
        assert_eq!(ModuleHash::parse(&"é".repeat(32)), None, "no hex digits");
    }

    #[test]
    fn a_program_that_grows_or_shrinks_while_it_is_hashed_is_refused() {
        let program = vec![7u8; 3 * PIECE_LEN];
        let len = program.len() as u64;
        for expected in [0, 1, len - 1, len + 1] {
            let cause = ModuleHash::of(b"shape", program.as_slice(), expected).expect_err("another length");
            assert!(cause.to_string().contains("length changed"), "{cause}");
        }
        // it stops at the first piece too many: one that grows for good would keep it busy for good
        let mut rest = program.as_slice();
        ModuleHash::of(b"shape", &mut rest, 1).expect_err("another length");
        assert_eq!(rest.len(), 2 * PIECE_LEN);
    }

    #[test]
    fn a_long_shape_file_is_read_up_to_its_limit_only() {
        let file = io::repeat(0).take(SHAPE_MAX as u64 + 1000);
        assert_eq!(read_start(file).expect("its bytes").len(), SHAPE_MAX + 1);
    }

    #[test]
    fn a_program_there_is_no_room_for_closes_the_list() {
        // any plain file will do
        let program = std::env::current_exe().expect("this test's program");
        let len = program.metadata().expect("its length").len();
        let room = |programs| ReadRoom {
            programs: Bytes::new(programs),
            shapes: Bytes::new(1),
            full: false,
        };

        let mut exact = room(len);
        hash_program(b"shape", &program, &mut exact).expect("it fits");
        assert!(!exact.full && !exact.take_program(1), "all of it is taken");

        let mut short = room(len - 1);
        let refused = hash_program(b"shape", &program, &mut short);
        assert!(
            matches!(&refused, Err(ModuleFileError::Skipped { program: named }) if *named == program),
            "{refused:?}"
        );
        assert!(!short.take_program(0) && !short.take_shape(0), "nothing after it is read");
    }

    #[test]
    fn a_path_as_text_can_not_mislead() {
        assert_eq!(path_text(Path::new("/a b/é.exe")), "/a b/é.exe");
        let steering = "/a\n\u{1b}[2J\u{202e}exe.txt";
        assert_eq!(path_text(Path::new(steering)), "/a\u{fffd}\u{fffd}[2J\u{fffd}exe.txt");
        let error = ModuleFileError::NoShape { program: steering.into() };
        assert!(!error.to_string().contains(['\n', '\u{1b}', '\u{202e}']), "{error:?}");
    }
}
