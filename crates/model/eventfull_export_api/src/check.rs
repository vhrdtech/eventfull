//! The formats of a module nobody vouches for, and the forms names must have.

use eventfull_module_api::{ABOUT_MAX, ID_MAX, LABEL_MAX, Shape, is_id, misleads};
use shrink_wrap::prelude::*;

use crate::error::{FormatPart, FormatsError};
use crate::format::{FormatInfo, Formats, ShapeKind};
use crate::limits::{EXTENSIONS_MAX, FORMAT_ABOUT_MAX, FORMATS_MAX, MEDIA_TYPE_MAX, NAME_PART_MAX};

impl<'i> Formats<'i> {
    /// The formats a module's checked shape names, checked too. Every settings group they name is in the shape.
    pub fn of(shape: &Shape<'i>) -> Result<Self, FormatsError> {
        for served in shape.serves.iter() {
            let served = served?;
            if served.contract.crate_id != crate::CONTRACT.id || !served.wire.same_line(&crate::VERSION) {
                continue;
            }
            let formats = Self::read(whole(&served.about)?)?;
            for (at, format) in formats.formats.iter().enumerate() {
                for group in format?.settings.iter() {
                    let group = group?;
                    let known = shape.groups.iter().any(|g| g.is_ok_and(|g| g.id == group));
                    ensure(known, at, FormatPart::Settings)?;
                }
            }
            return Ok(formats);
        }
        Err(FormatsError::NotServed)
    }

    /// The formats in `bytes`, checked: every entry decodes, counts and lengths are within the limits, ids and
    /// extensions have their forms, no extension [opens as a program](opens_as_program), and texts are safe to show.
    pub fn read(bytes: &'i [u8]) -> Result<Self, FormatsError> {
        if bytes.len() > ABOUT_MAX {
            return Err(FormatsError::Malformed(shrink_wrap::Error::LenTooLong));
        }
        let formats = Formats::from_ww_bytes(bytes)?;
        let len = formats.formats.len();
        if len == 0 || len > FORMATS_MAX {
            return Err(FormatsError::Number { len });
        }
        for (at, format) in formats.formats.iter().enumerate() {
            let format = format?;
            format.check(at)?;
            for earlier in formats.formats.iter().take(at) {
                if earlier?.id == format.id {
                    return Err(FormatsError::Twice { at });
                }
            }
        }
        Ok(formats)
    }
}

impl FormatInfo<'_> {
    fn check(&self, at: usize) -> Result<(), FormatsError> {
        ensure(is_format_id(self.id), at, FormatPart::Id)?;
        ensure(is_text(self.label, LABEL_MAX), at, FormatPart::Label)?;
        ensure(is_text(self.about, FORMAT_ABOUT_MAX), at, FormatPart::About)?;
        ensure((1..=EXTENSIONS_MAX).contains(&self.extensions.len()), at, FormatPart::Extensions)?;
        for extension in self.extensions.iter() {
            let extension = extension?;
            ensure(is_extension(extension) && !opens_as_program(extension), at, FormatPart::Extensions)?;
        }
        ensure(is_media_type(self.media_type), at, FormatPart::MediaType)?;
        self.check_takes(at)?;
        ensure(self.settings.len() <= eventfull_module_api::GROUPS_MAX, at, FormatPart::Settings)?;
        for (n, group) in self.settings.iter().enumerate() {
            let group = group?;
            let new = !self.settings.iter().take(n).any(|g| g == Ok(group));
            ensure(is_id(group) && new, at, FormatPart::Settings)?;
        }
        Ok(())
    }

    /// Each kind once. A kind this version does not know is no fault: the format takes the others.
    fn check_takes(&self, at: usize) -> Result<(), FormatsError> {
        ensure(!self.takes.is_empty(), at, FormatPart::Takes)?;
        let mut seen = [false; 6];
        for takes in self.takes.iter() {
            let takes = takes?;
            let kind = match takes.shape {
                ShapeKind::Table => 0,
                ShapeKind::Samples => 1,
                ShapeKind::CanFrames => 2,
                ShapeKind::Levels => 3,
                ShapeKind::Grid => 4,
                ShapeKind::SampleBlocks => 5,
                ShapeKind::Unknown(_) => continue,
            };
            let new = seen.get_mut(kind).is_some_and(|seen| !core::mem::replace(seen, true));
            ensure(new && takes.tracks_max > 0, at, FormatPart::Takes)?;
        }
        Ok(())
    }
}

/// The bytes of a list for as long as the message lives. `as_slice` lends them only for as long as the list.
fn whole<'i>(bytes: &RefVec<'i, u8>) -> Result<&'i [u8], shrink_wrap::Error> {
    match bytes {
        RefVec::Slice { slice } => Ok(slice),
        RefVec::Buf { buf, elements_count } => {
            let mut buf = *buf;
            buf.read_raw_slice(*elements_count)
        }
    }
}

fn ensure(right: bool, at: usize, part: FormatPart) -> Result<(), FormatsError> {
    if right { Ok(()) } else { Err(FormatsError::Format { at, part }) }
}

/// Whether `id` has the form of a format's id: lower-case letters, digits, `-` and `_` with a letter first.
pub fn is_format_id(id: &str) -> bool {
    id.len() <= ID_MAX
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Whether `extension` can follow the dot of a file name: letters and digits, also with hyphens within, as in
/// `sigmf-data`, and several joined by single dots, as in `tar.gz`.
pub fn is_extension(extension: &str) -> bool {
    let word = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric());
    extension.len() <= NAME_PART_MAX && extension.split(['.', '-']).all(word)
}

/// The extensions that Windows, macOS or a Linux desktop opens by running what is in the file, or by a program that runs
/// it: programs, scripts, installers, links to them, disk images, documents and databases that may hold macros, and pages
/// with scripts of their own.
const PROGRAMS: [&str; 145] = [
    "accda",
    "accdb",
    "accde",
    "accdr",
    "action",
    "ade",
    "adp",
    "app",
    "appimage",
    "appinstaller",
    "applescript",
    "application",
    "appx",
    "appxbundle",
    "bash",
    "bat",
    "chm",
    "cmd",
    "com",
    "command",
    "cpl",
    "csh",
    "deb",
    "desktop",
    "diagcab",
    "dll",
    "dmg",
    "doc",
    "docm",
    "dot",
    "dotm",
    "dylib",
    "elf",
    "exe",
    "fileloc",
    "fish",
    "flatpak",
    "flatpakref",
    "flatpakrepo",
    "gadget",
    "hlp",
    "hta",
    "htm",
    "html",
    "img",
    "inetloc",
    "inf",
    "ins",
    "iqy",
    "iso",
    "isp",
    "jar",
    "jnlp",
    "js",
    "jse",
    "ksh",
    "lnk",
    "mda",
    "mdb",
    "mde",
    "mht",
    "mhtml",
    "mjs",
    "mobileconfig",
    "mpkg",
    "msc",
    "msh",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "msu",
    "ocx",
    "osd",
    "pif",
    "pkg",
    "pl",
    "pot",
    "potm",
    "ppa",
    "ppam",
    "pps",
    "ppsm",
    "ppt",
    "pptm",
    "prefpane",
    "ps1",
    "ps1xml",
    "psc1",
    "psm1",
    "py",
    "pyc",
    "pyw",
    "pyz",
    "pyzw",
    "rb",
    "rdp",
    "reg",
    "rpm",
    "run",
    "scf",
    "scpt",
    "scptd",
    "scr",
    "sct",
    "sh",
    "shb",
    "shortcut",
    "shs",
    "shtml",
    "slk",
    "snap",
    "so",
    "svg",
    "svgz",
    "sys",
    "terminal",
    "theme",
    "tool",
    "url",
    "vb",
    "vbe",
    "vbs",
    "vhd",
    "vhdx",
    "webloc",
    "website",
    "workflow",
    "ws",
    "wsb",
    "wsc",
    "wsf",
    "wsh",
    "xhtml",
    "xla",
    "xlam",
    "xll",
    "xlm",
    "xls",
    "xlsb",
    "xlsm",
    "xlt",
    "xltm",
    "zsh",
];

/// Whether a file with this `extension` is opened as a program somewhere, or by one that runs what is in it. Only the last
/// part counts, in any case: `txt.exe` does, `exe.txt` does not.
pub fn opens_as_program(extension: &str) -> bool {
    let last = extension.rsplit('.').next().unwrap_or(extension);
    PROGRAMS.iter().any(|program| last.eq_ignore_ascii_case(program))
}

/// Whether `suffix` can follow the name a person gives a file: letters, digits, `-` and `_`, or nothing. So it holds no
/// separator, no dot and nothing that hides.
pub fn is_suffix(suffix: &str) -> bool {
    suffix.len() <= NAME_PART_MAX && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_text(text: &str, max: usize) -> bool {
    text.len() <= max && !text.trim().is_empty() && !text.chars().any(misleads)
}

fn is_media_type(text: &str) -> bool {
    text.len() <= MEDIA_TYPE_MAX
        && text.split_once('/').is_some_and(|(kind, name)| !kind.is_empty() && !name.is_empty())
        && text.bytes().all(|b| b.is_ascii_graphic())
}

/// The type whole numbers of a column travel in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntType {
    /// 8 bits, unsigned.
    U8,
    /// 8 bits, signed.
    I8,
    /// 16 bits, unsigned.
    U16,
    /// 16 bits, signed.
    I16,
    /// 32 bits, unsigned.
    U32,
    /// 32 bits, signed.
    I32,
    /// 64 bits, unsigned.
    U64,
    /// 64 bits, signed.
    I64,
    /// 128 bits, signed.
    I128,
}

impl IntType {
    /// The narrowest type that holds `min` to `max`: an unsigned one where no number is below 0.
    pub const fn of(min: i128, max: i128) -> Self {
        if min >= 0 {
            if max <= u8::MAX as i128 {
                Self::U8
            } else if max <= u16::MAX as i128 {
                Self::U16
            } else if max <= u32::MAX as i128 {
                Self::U32
            } else if max <= u64::MAX as i128 {
                Self::U64
            } else {
                Self::I128
            }
        } else if min >= i8::MIN as i128 && max <= i8::MAX as i128 {
            Self::I8
        } else if min >= i16::MIN as i128 && max <= i16::MAX as i128 {
            Self::I16
        } else if min >= i32::MIN as i128 && max <= i32::MAX as i128 {
            Self::I32
        } else if min >= i64::MIN as i128 && max <= i64::MAX as i128 {
            Self::I64
        } else {
            Self::I128
        }
    }
}
