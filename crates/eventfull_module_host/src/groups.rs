//! Whose a settings group is, when the id of one module begins with the id of another.

use eventfull_module_api::is_own_group;

use crate::{AllowList, ModuleFile, Standing};

impl AllowList {
    /// The file among `files` whose module owns the settings group `group`, so its settings may be handed to it.
    ///
    /// Of all modules in the list the one with the longest id the group belongs to owns it: `tech.vhrd` does not own
    /// `tech.vhrd.mf4` where the person knows a module `tech.vhrd.mf4`. That holds too while that module can't be started, as
    /// after a change of its program, until it is [forgotten](Self::forget). `None` then: nobody gets its settings.
    ///
    /// `None` is also the answer for a group of no module, such as the app's own `eventfull.text`. Of two allowed versions of
    /// one module the last in `files` is given: the group is of both.
    ///
    /// An app asks this for each group a module declares, and hands out no group that another module owns: any module can
    /// declare any id. [Standing::Overlapping] and [Standing::Changed] tell the person of such a module before.
    pub fn group_owner<'a>(&self, files: impl IntoIterator<Item = &'a ModuleFile>, group: &str) -> Option<&'a ModuleFile> {
        let owner = self.known().filter(|id| is_own_group(id, group)).max_by_key(|id| id.len())?;
        let allowed = |file: &&ModuleFile| file.shape.module == owner && matches!(self.standing(file), Standing::Allowed(_));
        files.into_iter().filter(allowed).last()
    }
}
