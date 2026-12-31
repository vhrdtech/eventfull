//! A call that may be made, and the person's yes to it.

use eventfull_call_api::{CalledOwned, Calls, ClickedOwned};
use eventfull_module_api::{Effect, EntryOwned, GroupValueOwned, RunsOwned, Shape, ShapeOwned};
use eventfull_module_host::ModuleFile;
use eventfull_table_api::check_settings;
use shrink_wrap::prelude::*;

use crate::{CallOff, fits};

/// Whether the person is asked before a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// The module states that it changes nothing, or only what can be changed back. The app may ask all the same.
    Nothing,
    /// The person must agree, each time.
    EachTime,
}

/// The person's yes to one call: a press of the button in the app's dialog that names the module and what it is about to do.
///
/// An app makes one in that one place, so a review finds every other use by the name of [by_the_person](Self::by_the_person). Never
/// make one for a script, a command, an agent or a test of an app's dialog.
///
/// It is used up by one call. It can't be copied, and no constant can hold one:
///
/// ```compile_fail,E0382
/// let yes = eventfull_call_host::PersonsYes::by_the_person();
/// drop(yes);
/// drop(yes);
/// ```
///
/// ```compile_fail,E0015
/// const YES: eventfull_call_host::PersonsYes = eventfull_call_host::PersonsYes::by_the_person();
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct PersonsYes;

impl PersonsYes {
    /// The person agreed, just now, in front of the app.
    // not const: a constant would serve every later call
    pub fn by_the_person() -> Self {
        Self
    }
}

/// The call of one menu entry with what was clicked, checked. It is not made before it is [agreed](Self::agreed) or needs no
/// [yes](Self::unasked).
///
/// It holds the module's file as it was read, so it can't go to another program.
#[derive(Debug)]
pub struct Ready {
    file: ModuleFile,
    entry: EntryOwned,
    effect: Effect,
    /// The settings groups the call reads.
    groups: Vec<String>,
    called: CalledOwned,
}

impl Ready {
    /// The call of the menu entry `entry` of the module `file`, for `clicked`. Its settings are the module's defaults.
    ///
    /// The label of a clock is left out: a module is never told a name.
    ///
    /// # Errors
    ///
    /// See [CallOff].
    pub fn of(file: &ModuleFile, entry: &str, clicked: ClickedOwned) -> Result<Self, CallOff> {
        let shape = &file.shape;
        let entry = shape.entries.iter().find(|one| one.id == entry).ok_or(CallOff::NoEntry)?;
        let RunsOwned::Call { name, effect } = &entry.runs else {
            return Err(CallOff::NoCall);
        };
        let groups = groups_of(shape, name)?;
        if !entry.places.iter().any(|place| fits(place, &clicked)) {
            return Err(CallOff::Unfit);
        }
        let initial = |id: &String| {
            let group = shape.groups.iter().find(|group| group.id == *id)?;
            Some(GroupValueOwned { group: id.clone(), value: group.initial.clone() })
        };
        let settings = groups.iter().filter_map(initial).collect();
        let called = CalledOwned { name: name.clone(), clicked: without_names(clicked), settings };
        called.check()?;
        Ok(Self {
            file: file.clone(),
            entry: entry.clone(),
            effect: *effect,
            groups,
            called,
        })
    }

    /// The ids of the settings groups the call reads. The module's shape describes them.
    pub fn groups(&self) -> &[String] {
        &self.groups
    }

    /// With these settings in place of the defaults: each group the call [reads](Self::groups), and no other.
    ///
    /// # Errors
    ///
    /// Others are given, or they are too large.
    pub fn with_settings(mut self, settings: Vec<GroupValueOwned>) -> Result<Self, CallOff> {
        check_settings(&settings, &self.groups).map_err(CallOff::Settings)?;
        self.called.settings = settings;
        self.called.check()?;
        Ok(self)
    }

    /// The module's id. The dialog shows it: a label may look like that of another module.
    pub fn module(&self) -> &str {
        &self.file.shape.module
    }

    /// The menu entry, with its label and what it says it does.
    pub const fn entry(&self) -> &EntryOwned {
        &self.entry
    }

    /// What is sent to the module, to the last bit.
    pub const fn called(&self) -> &CalledOwned {
        &self.called
    }

    /// Whether the person must agree. An effect of a newer kind counts as the strictest.
    pub const fn asks(&self) -> Asks {
        match self.effect.known() {
            Effect::Read | Effect::Edit => Asks::Nothing,
            Effect::Outbound | Effect::Destructive | Effect::Newer(_) => Asks::EachTime,
        }
    }

    /// The call, once the person said yes to it. An app may ask for any call, whatever [asks](Self::asks) says.
    // the yes is used up here
    pub fn agreed(self, _yes: PersonsYes) -> Agreed {
        self.sent()
    }

    /// The call without a yes, where none is needed.
    ///
    /// # Errors
    ///
    /// [NotAgreed](CallOff::NotAgreed): the person must agree.
    pub fn unasked(self) -> Result<Agreed, CallOff> {
        match self.asks() {
            Asks::Nothing => Ok(self.sent()),
            Asks::EachTime => Err(CallOff::NotAgreed),
        }
    }

    fn sent(self) -> Agreed {
        Agreed { file: self.file, called: self.called }
    }
}

/// A call that is made next, once. Only a [Ready] gives one, and it can't be copied:
///
/// ```compile_fail,E0599
/// fn twice(call: &eventfull_call_host::Agreed) -> eventfull_call_host::Agreed {
///     eventfull_call_host::Agreed::clone(call)
/// }
/// ```
#[derive(Debug)]
#[cfg_attr(
    target_family = "wasm",
    expect(dead_code, reason = "a browser starts no program, so nothing reads it")
)]
pub struct Agreed {
    pub(crate) file: ModuleFile,
    pub(crate) called: CalledOwned,
}

/// The settings groups that the call `name` of `shape` reads. All calls and all menu entries of the module are checked.
fn groups_of(shape: &ShapeOwned, name: &str) -> Result<Vec<String>, CallOff> {
    let bytes = shape.to_ww_bytes_owned()?;
    let shape = Shape::read(&bytes)?;
    let info = Calls::of(&shape)?.find(name)?.ok_or(CallOff::NoCall)?;
    Ok(info.settings.iter().map(|group| group.map(str::to_owned)).collect::<Result<_, _>>()?)
}

/// `clicked` without the name of its clock.
fn without_names(mut clicked: ClickedOwned) -> ClickedOwned {
    if let ClickedOwned::Selection { clock, .. } = &mut clicked {
        clock.label.clear();
    }
    clicked
}
