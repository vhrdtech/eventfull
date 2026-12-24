//! The largest shape a host reads. Lengths of texts are in bytes.

/// The bytes of one message between a host and a module, either way.
pub const MESSAGE_MAX: usize = 4 << 20;
/// The bytes of a whole shape: it must fit one message.
pub const SHAPE_MAX: usize = 2 << 20;
/// The contracts one module serves.
pub const SERVES_MAX: usize = 8;
/// The groups of settings a module names, and the values one request carries.
pub const GROUPS_MAX: usize = 64;
/// The devices a module asks for.
pub const DEVICES_MAX: usize = 16;
/// An id: of a module, a group or a contract.
pub const ID_MAX: usize = 128;
/// A label shown in a window.
pub const LABEL_MAX: usize = 120;
/// A module's version.
pub const VERSION_MAX: usize = 64;
/// A module's licence.
pub const LICENCE_MAX: usize = 200;
/// The reason a module gives for a device.
pub const REASON_MAX: usize = 300;
/// A contract's own description, such as an exporter's formats.
pub const ABOUT_MAX: usize = 1 << 20;
/// The model of a settings group.
pub const MODEL_MAX: usize = 256 << 10;
/// The bytes of a settings group's values.
pub const INITIAL_MAX: usize = 64 << 10;
