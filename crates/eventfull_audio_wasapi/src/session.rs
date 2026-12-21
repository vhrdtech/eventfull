//! Why an endpoint is not the PC's own sound card, from whether this process runs in a Remote Desktop session.

use eventfull_audio_in::Remote;

/// [Remote::Session] where `remote_session` is true (Windows' `GetSystemMetrics(SM_REMOTESESSION)`); `None`
/// otherwise.
pub(crate) fn remote_reason(remote_session: bool) -> Option<Remote> {
    remote_session.then_some(Remote::Session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_session_gives_its_reason() {
        assert_eq!(remote_reason(true), Some(Remote::Session));
    }

    #[test]
    fn a_local_session_gives_none() {
        assert_eq!(remote_reason(false), None);
    }
}
