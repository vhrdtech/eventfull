//! Whose a settings group is, when the id of one module begins with the id of another.

use eventfull_module_api::is_own_group;

use crate::AllowedModule;

/// The module of `allowed` that owns the settings group `group`: the one with the longest id the group belongs to.
/// `None`: no module of them owns it, such as the app's own groups.
///
/// So `tech.vhrd` does not own `tech.vhrd.mf4` where a module `tech.vhrd.mf4` is allowed. Of two versions of one module
/// the last is given: the group is of both, as it is one id.
///
/// Only an [AllowedModule] can own a group: a new module takes none from the one that owns it now. That a module may do so
/// once allowed is what [Standing::Overlapping](crate::Standing::Overlapping) tells the person before. The caller leaves out
/// modules whose id begins a group of the app, such as `eventfull.text`: nothing is refused here.
pub fn group_owner<'a>(allowed: impl IntoIterator<Item = &'a AllowedModule>, group: &str) -> Option<&'a AllowedModule> {
    allowed
        .into_iter()
        .filter(|module| is_own_group(&module.file().shape.module, group))
        .max_by_key(|module| module.file().shape.module.len())
}
