//! Whose a settings group is, when the id of one module begins with the id of another.

use eventfull_module_api::is_own_group;

/// The module of `installed` that owns the settings group `group`: the longest id the group belongs to. `None`: no
/// installed module owns it, such as the app's own groups.
///
/// So `tech.vhrd` does not own `tech.vhrd.mf4` where a module `tech.vhrd.mf4` is installed. Of two installed modules
/// with the same id, both are the owner: it is one id.
pub fn group_owner<'a>(installed: impl IntoIterator<Item = &'a str>, group: &str) -> Option<&'a str> {
    installed.into_iter().filter(|module| is_own_group(module, group)).max_by_key(|module| module.len())
}

#[cfg(test)]
mod tests {
    use super::group_owner;

    #[test]
    fn the_longest_installed_id_owns_a_group() {
        let both = ["tech.vhrd.mf4", "tech.vhrd"];
        assert_eq!(group_owner(both, "tech.vhrd.mf4"), Some("tech.vhrd.mf4"));
        assert_eq!(group_owner(both, "tech.vhrd.mf4.compression"), Some("tech.vhrd.mf4"));
        assert_eq!(group_owner(both, "tech.vhrd.other"), Some("tech.vhrd"));
        assert_eq!(group_owner(["tech.vhrd"], "tech.vhrd.mf4"), Some("tech.vhrd"));
        assert_eq!(group_owner(both, "eventfull.text"), None);
    }
}
