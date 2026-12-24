//! The backend on the real system: calls that need no particular card, and one that needs a card named by the
//! environment (Linux only).

#[cfg(target_os = "linux")]
mod system;
