//! Whether this process runs in a Remote Desktop session, which Windows gives Remote Audio in place of the PC's own
//! sound cards.

use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

use eventfull_audio_in::Remote;

/// Why the endpoints [crate::WasapiInput] lists are not the PC's own sound cards; `None` on a local or console
/// session.
pub(crate) fn remote() -> Option<Remote> {
    crate::session::remote_reason(is_remote_session())
}

/// Whether this process runs in a Remote Desktop session.
fn is_remote_session() -> bool {
    // SAFETY: SM_REMOTESESSION reads a system metric; no pointers, no preconditions.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}
