//! Why a shape is refused.

use core::fmt;

/// A part of a shape, as an error names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Part {
    /// The whole shape.
    Shape,
    /// The module's id.
    Module,
    /// The module's label.
    Label,
    /// The module's version.
    Version,
    /// The module's licence.
    Licence,
    /// The contracts served.
    Serves,
    /// The crate of a contract.
    Contract,
    /// A contract's own description.
    About,
    /// The groups of settings.
    Groups,
    /// A group's id.
    GroupId,
    /// A group's label.
    GroupLabel,
    /// A group's model.
    Model,
    /// A group's defaults.
    Initial,
    /// The permissions asked for.
    Permissions,
    /// A device's name.
    DeviceLabel,
    /// The reason for a permission.
    Reason,
    /// The menu entries.
    Entries,
    /// A menu entry's id.
    EntryId,
    /// A menu entry's label.
    EntryLabel,
    /// What a menu entry says it does.
    Help,
    /// The places of a menu entry.
    Places,
    /// The tracks a menu entry is for.
    Fits,
    /// The item types a menu entry is for.
    ItemType,
    /// The columns a menu entry is for.
    Columns,
    /// The API of the devices a menu entry is for.
    DeviceApi,
    /// The panel a menu entry opens.
    Panel,
    /// The work a menu entry starts, or its contract.
    Work,
    /// The command a menu entry asks the app for.
    Command,
    /// The arguments of that command.
    Arguments,
    /// The call a menu entry makes.
    Call,
    /// The id of an opener.
    Opener,
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Shape => "shape",
            Self::Module => "module id",
            Self::Label => "label",
            Self::Version => "version",
            Self::Licence => "licence",
            Self::Serves => "list of contracts",
            Self::Contract => "contract name",
            Self::About => "contract's description",
            Self::Groups => "list of settings groups",
            Self::GroupId => "settings group id",
            Self::GroupLabel => "settings group label",
            Self::Model => "settings group model",
            Self::Initial => "settings group defaults",
            Self::Permissions => "list of permissions",
            Self::DeviceLabel => "device label",
            Self::Reason => "reason for a permission",
            Self::Entries => "list of menu entries",
            Self::EntryId => "menu entry id",
            Self::EntryLabel => "menu entry label",
            Self::Help => "help of a menu entry",
            Self::Places => "list of places of a menu entry",
            Self::Fits => "list of tracks of a menu entry",
            Self::ItemType => "item type of a menu entry",
            Self::Columns => "column of a menu entry",
            Self::DeviceApi => "device API of a menu entry",
            Self::Panel => "panel of a menu entry",
            Self::Work => "work of a menu entry",
            Self::Command => "command of a menu entry",
            Self::Arguments => "list of arguments of a menu entry",
            Self::Call => "call of a menu entry",
            Self::Opener => "opener id",
        })
    }
}

/// Why the bytes of a shape are refused. No variant holds text of the module, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShapeError {
    /// The bytes are no shape of this wire version.
    Malformed(shrink_wrap::Error),
    /// A part is longer, or has more entries, than allowed.
    TooLong {
        /// Which part.
        part: Part,
        /// Its length: bytes, or entries of a list.
        len: usize,
        /// The most allowed.
        max: usize,
    },
    /// A text that must not be empty is empty or blank.
    Empty(Part),
    /// A text has a character that breaks a line, hides, or turns the direction of writing.
    Text(Part),
    /// An id is not in the form of an id.
    Id(Part),
    /// An id is there twice.
    Twice(Part),
    /// The module serves no contract.
    ServesNothing,
    /// A part names a contract that the module does not serve.
    NotServed(Part),
    /// The module asks for something this version of the crate does not know: the app is older than the module.
    Newer(Part),
}

impl fmt::Display for ShapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(_) => f.write_str("the bytes are not a module's shape"),
            Self::TooLong { part, len, max } => write!(f, "the {part} has a length of {len}, at most {max} is allowed"),
            Self::Empty(part) => write!(f, "the {part} is empty"),
            Self::Text(part) => write!(f, "the {part} has a control character or an invisible one"),
            Self::Id(part) => write!(f, "the {part} is not in the form of an id"),
            Self::Twice(part) => write!(f, "the same {part} is there twice"),
            Self::ServesNothing => f.write_str("the module serves no contract"),
            Self::NotServed(part) => write!(f, "the {part} is of a contract that the module does not serve"),
            Self::Newer(part) => write!(f, "the {part} has a kind that is newer than the app: update the app"),
        }
    }
}

impl core::error::Error for ShapeError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            // shrink_wrap's error is an `Error` only with std
            #[cfg(feature = "std")]
            Self::Malformed(cause) => Some(cause),
            _ => None,
        }
    }
}

impl From<shrink_wrap::Error> for ShapeError {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Malformed(cause)
    }
}
