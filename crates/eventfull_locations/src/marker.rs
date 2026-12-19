//! A location's marker file, and the app that names it.

use std::io;
use std::path::{Path, PathBuf};

use exact_units::Bytes;
use exact_units::origins::UnixSecs;

use crate::{Error, LocationId};

/// Most of a marker file read.
const MARKER_SIZE_MAX: Bytes<u64> = Bytes::new(4096);

/// Most bytes of a location's name.
pub const NAME_LEN_MAX: usize = 64;

/// The app whose locations these are: its marker file and which markers it takes as its own.
///
/// Each app has its own marker file, so one drive may hold the locations of two apps in separate folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct App {
    /// The marker file's name in a location's root: `.scopewright-library.toml`, `.zyablik-library.toml`.
    pub marker: &'static str,
    /// The comment line a new marker file starts with, without `# ` or the line end.
    pub head: &'static str,
    /// Which markers of that name are this app's locations.
    pub membership: Membership,
    /// The move file's name in a project being moved ([`ProjectMove`](crate::ProjectMove)): `.scopewright-move.toml`,
    /// `.zyablik-move.toml`.
    pub move_file: &'static str,
    /// The comment line a move file starts with, without `# ` or the line end.
    pub move_head: &'static str,
}

/// Which markers of an app's file name are its locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    /// Every one: a drive with the marker is a location on every PC as soon as it is plugged in, wherever it was made.
    /// Markers name no library.
    AnyMarker,
    /// Only those of the base's library: the base's marker names its own id as the library, every other marker
    /// written names the base's id, and a marker of another library is no location. An app whose catalogue owns its
    /// projects keeps another library's drive out.
    BaseLibrary,
}

/// What a location's marker file says.
///
/// ```toml
/// # A location of ... (the app's head)
/// id = "0f8e…"        # this location
/// library = "5a1c…"   # Membership::BaseLibrary only: the base's id
/// name = "ext1"
/// created_s = 1764547200
/// ```
///
/// Nothing is written into a folder without a marker, except the marker by the call that makes the location: an
/// unplugged drive leaves an empty mount point, and a write there would fill the disk under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// The location.
    pub id: LocationId,
    /// The library it belongs to, with [`Membership::BaseLibrary`]: its base's id.
    pub library: Option<LocationId>,
    /// The location's name, given when it was made.
    pub name: String,
    /// When the marker was written; its file names it `created_s`.
    pub created: UnixSecs<i64>,
}

impl Marker {
    /// The marker of `app` in `root`; none when `root` holds none, or does not exist.
    ///
    /// # Errors
    ///
    /// [`Error::Marker`] for a file that is not a marker, [`Error::Io`] for one that does not read.
    pub fn read(app: &App, root: &Path) -> Result<Option<Self>, Error> {
        let path = root.join(app.marker);
        let text = match read_bounded(&path) {
            Ok(text) => text,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(None),
            Err(source) => return Err(Error::Io { path, source }),
        };
        Self::parse(&text).map(Some).map_err(|why| Error::Marker { path, why })
    }

    /// The marker the text `text` holds; keys it does not know are passed over.
    fn parse(text: &str) -> Result<Self, String> {
        let doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
        let text_of = |key: &str| doc.get(key).and_then(|v| v.as_str()).ok_or_else(|| format!("no text `{key}`"));
        let id_of = |key: &str| text_of(key).and_then(|hex| LocationId::parse(hex).ok_or_else(|| format!("`{key}` is not 32 hex digits")));
        let id = id_of("id")?;
        let library = if doc.contains_key("library") {
            Some(id_of("library")?)
        } else {
            None
        };
        let name = text_of("name")?.to_owned();
        let created = doc.get("created_s").and_then(|v| v.as_integer()).ok_or("no integer `created_s`")?;
        Ok(Self { id, library, name, created: UnixSecs::from_raw(created) })
    }

    /// The marker as its file holds it, under `app`'s head.
    pub(crate) fn to_text(&self, app: &App) -> String {
        let mut doc = toml_edit::DocumentMut::new();
        doc.insert("id", toml_edit::value(self.id.to_string()));
        if let Some(library) = self.library {
            doc.insert("library", toml_edit::value(library.to_string()));
        }
        doc.insert("name", toml_edit::value(self.name.as_str()));
        doc.insert("created_s", toml_edit::value(self.created.raw()));
        format!("# {}\n{doc}", app.head)
    }

    /// Writes the marker of `app` into the folder `root`, which exists: whole, under a temporary name first.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when it does not write.
    pub(crate) fn write(&self, app: &App, root: &Path) -> Result<(), Error> {
        let path = root.join(app.marker);
        let staged = root.join(format!("{}.new", app.marker));
        let io_error = |path: &Path| {
            let path = path.to_owned();
            move |source| Error::Io { path, source }
        };
        // one writable handle: Windows refuses to flush a file opened only to read
        let mut file = std::fs::File::create(&staged).map_err(io_error(&staged))?;
        io::Write::write_all(&mut file, self.to_text(app).as_bytes()).map_err(io_error(&staged))?;
        file.sync_all().map_err(io_error(&staged))?;
        drop(file);
        std::fs::rename(&staged, &path).map_err(io_error(&path))
    }
}

/// The marker file of `app` in `root`.
pub(crate) fn marker_path(app: &App, root: &Path) -> PathBuf {
    root.join(app.marker)
}

/// Whether `name` can name a location: 1 to [`NAME_LEN_MAX`] bytes, no control character, no space at either end.
pub(crate) fn is_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= NAME_LEN_MAX && name.trim() == name && !name.chars().any(char::is_control)
}

/// The text of the file `path`, at most [`MARKER_SIZE_MAX`] of it.
fn read_bounded(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)?.take(MARKER_SIZE_MAX.get()).read_to_string(&mut text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: App = App {
        marker: ".test-library.toml",
        head: "A test location.",
        membership: Membership::AnyMarker,
        move_file: ".test-move.toml",
        move_head: "A move of the tests.",
    };

    /// Zyablik's marker, as Zyablik names it.
    const ZYABLIK: App = App {
        marker: ".zyablik-library.toml",
        head: "A location of a Zyablik library. Zyablik writes into this folder only while this file is in it.",
        membership: Membership::BaseLibrary,
        move_file: ".zyablik-move.toml",
        move_head: "A move of this project between locations of a Zyablik library has not ended. Zyablik removes this file when it ends.",
    };

    /// A marker Zyablik 0.9.2 wrote is written back to the same bytes.
    #[test]
    fn zyablik_markers_are_written_back_byte_for_byte() {
        for text in [
            include_str!("../tests/it/fixtures/zyablik-0.9.2/base/.zyablik-library.toml"),
            include_str!("../tests/it/fixtures/zyablik-0.9.2/ext1/.zyablik-library.toml"),
        ] {
            assert_eq!(Marker::parse(text).unwrap().to_text(&ZYABLIK), text);
        }
    }

    #[test]
    fn a_marker_reads_back_as_written_with_or_without_a_library() {
        let dir = tempfile::tempdir().unwrap();
        for library in [None, Some(LocationId::new_random())] {
            let marker = Marker {
                id: LocationId::new_random(),
                library,
                name: "Big SSD".to_owned(),
                created: UnixSecs::from_raw(9),
            };
            marker.write(&APP, dir.path()).unwrap();
            assert_eq!(Marker::read(&APP, dir.path()).unwrap(), Some(marker));
        }
        assert!(!dir.path().join(".test-library.toml.new").exists());
        assert_eq!(Marker::read(&APP, &dir.path().join("none")).unwrap(), None);
    }

    #[test]
    fn a_file_that_is_no_marker_says_why() {
        let dir = tempfile::tempdir().unwrap();
        for (text, why) in [
            ("id = ", ""),
            ("name = \"a\"\ncreated_s = 1\n", "no text `id`"),
            ("id = \"0f\"\nname = \"a\"\ncreated_s = 1\n", "`id` is not 32 hex digits"),
            (&format!("id = \"{}\"\ncreated_s = 1\n", "0".repeat(32)), "no text `name`"),
            (&format!("id = \"{}\"\nname = \"a\"\n", "0".repeat(32)), "no integer `created_s`"),
        ] {
            std::fs::write(dir.path().join(APP.marker), text).unwrap();
            let refused = Marker::read(&APP, dir.path()).unwrap_err();
            assert!(matches!(&refused, Error::Marker { why: found, .. } if found.contains(why)), "{text:?}: {refused}");
        }
    }

    #[test]
    fn a_name_is_short_printable_text() {
        for name in ["ext1", "Big SSD", "диск", &"x".repeat(NAME_LEN_MAX)] {
            assert!(is_name(name), "{name:?}");
        }
        for name in ["", " ext1", "ext1 ", "a\nb", &"x".repeat(NAME_LEN_MAX + 1)] {
            assert!(!is_name(name), "{name:?}");
        }
    }
}
