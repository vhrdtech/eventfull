//! Handles that pass to a started program without being named, and the use of one by its number (Windows).

use std::fs::File;
use std::os::windows::io::AsRawHandle;

use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_DISK, GetFileType, WriteFile};

/// Marks the handle of `file` to be inherited, as a C library in an app may do, and gives its number: a program that
/// inherits it has it under the same one.
///
/// # Panics
///
/// When Windows refuses.
#[expect(unsafe_code, reason = "no safe binding marks a handle")]
pub fn mark_inherited(file: &File) -> usize {
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: the handle is open for as long as `file` is borrowed, and only its mark changes
    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(HANDLE_FLAG_INHERIT.0)) }.expect("the handle marked");
    handle.0.addr()
}

/// Writes `bytes` to the file whose handle has this number in this program. Whether there is one: any other kind of handle
/// is left alone.
#[expect(unsafe_code, reason = "a number of a handle has no owner here, which is what is tried")]
pub fn write_to(handle: usize, bytes: &[u8]) -> bool {
    let handle = HANDLE(std::ptr::with_exposed_provenance_mut(handle));
    // SAFETY: Windows checks the number itself, and a wrong one is an error
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return false;
    }
    let mut written = 0;
    // SAFETY: as above, and `bytes` and `written` outlive the call, which waits as no overlapped structure is given
    unsafe { WriteFile(handle, Some(bytes), Some(&raw mut written), None) }.is_ok() && usize::try_from(written) == Ok(bytes.len())
}
