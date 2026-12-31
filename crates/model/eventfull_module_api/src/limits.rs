//! The largest shape a host reads. Lengths of texts are in bytes.

/// The bytes of one message between a host and a module, either way.
pub const MESSAGE_MAX: usize = 4 << 20;
/// The bytes of a whole shape: it must fit one message.
pub const SHAPE_MAX: usize = 2 << 20;
/// The contracts one module serves.
pub const SERVES_MAX: usize = 8;
/// The groups of settings a module names, and the values one request carries.
pub const GROUPS_MAX: usize = 64;
/// The permissions a module asks for, devices included.
pub const PERMISSIONS_MAX: usize = 24;
/// An id: of a module, a group or a contract.
pub const ID_MAX: usize = 128;
/// A label shown in a window.
pub const LABEL_MAX: usize = 120;
/// A module's version.
pub const VERSION_MAX: usize = 64;
/// A module's licence.
pub const LICENCE_MAX: usize = 200;
/// The reason a module gives for a permission.
pub const REASON_MAX: usize = 300;
/// The text of a report during a long call. A longer one is cut, not refused.
pub const REPORT_MAX: usize = 200;
/// A contract's own description, such as an exporter's formats.
pub const ABOUT_MAX: usize = 1 << 20;
/// The model of a settings group.
pub const MODEL_MAX: usize = 256 << 10;
/// The bytes of a settings group's values.
pub const INITIAL_MAX: usize = 64 << 10;
/// The menu entries of a module.
pub const MENU_ENTRIES_MAX: usize = 32;
/// What a menu entry says it does.
pub const HELP_MAX: usize = 300;
/// The places of one menu entry.
pub const PLACES_MAX: usize = 8;
/// The kinds of track one place names.
pub const FITS_MAX: usize = 16;
/// The item types or the elements one kind of track names.
pub const FIT_TYPES_MAX: usize = 64;
/// The columns one place asks of a table.
pub const ENTRY_COLUMNS_MAX: usize = 64;
/// The name of a column, a unit or an item type, also in the contracts of tables.
pub const NAME_MAX: usize = 255;
/// The arguments of a command that a menu entry asks the app for.
pub const ARGUMENTS_MAX: usize = 4 << 10;
