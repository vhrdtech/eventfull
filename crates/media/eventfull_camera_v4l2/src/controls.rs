//! A camera's controls: the driver's numbers as the contract's kinds, settings and ranges, and back.

use eventfull_camera_in::{
    ChoiceOwned, ControlKind, ControlLock, ControlOwned, ControlRangeOwned, ControlSettingOwned, ControlValueOwned, RefusalOwned,
};
use exact_units::units::Item;
use exact_units::{Count, Nanos};

use crate::driver::{Calls, Errno};
use crate::notes::Notes;
use crate::reply::{ControlReply, NEXT_CONTROL, control_value, menu_entry, set_control_value};

/// Most controls read of a camera.
pub const CONTROLS_MAX: Count<Item, u32> = Count::new(256);

/// Most entries read of a control's list.
pub const CHOICES_MAX: Count<Item, u32> = Count::new(64);

/// The unit of `V4L2_CID_EXPOSURE_ABSOLUTE`.
const EXPOSURE_UNIT: Nanos<u64> = Nanos::new(100_000);

/// `V4L2_CID_EXPOSURE_ABSOLUTE`.
const EXPOSURE: u32 = 0x009a_0902;

/// What control `id` sets.
fn kind(id: u32) -> ControlKind {
    match id {
        0x0098_090c => ControlKind::AutoWhiteBalance,
        0x0098_0913 => ControlKind::Gain,
        0x0098_0918 => ControlKind::PowerLine,
        0x0098_091a => ControlKind::WhiteBalance,
        0x009a_0901 => ControlKind::AutoExposure,
        EXPOSURE => ControlKind::Exposure,
        0x009a_0903 => ControlKind::MaySlowDown,
        0x009a_090a => ControlKind::Focus,
        0x009a_090c => ControlKind::AutoFocus,
        _ => ControlKind::Other,
    }
}

/// The driver's kinds of a control's value that a setting carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Int,
    Switch,
    Choice { numbers: bool },
    Time,
}

/// `V4L2_CTRL_TYPE_CLASS`: a heading, not a control.
const TYPE_CLASS: u32 = 6;

/// `V4L2_CTRL_FLAG_DISABLED`.
const DISABLED: u32 = 0x1;
/// `V4L2_CTRL_FLAG_GRABBED`: fixed while the camera streams.
const GRABBED: u32 = 0x2;
/// `V4L2_CTRL_FLAG_READ_ONLY`.
const READ_ONLY: u32 = 0x4;
/// `V4L2_CTRL_FLAG_INACTIVE`: another control has it.
const INACTIVE: u32 = 0x10;
/// `V4L2_CTRL_FLAG_WRITE_ONLY`.
const WRITE_ONLY: u32 = 0x40;

/// The form of the control `reply` tells of; `None` for one no setting carries: a button, a text, 64 bits, a set of bits.
fn form(reply: &ControlReply) -> Option<Form> {
    match reply.kind {
        1 if reply.id == EXPOSURE => Some(Form::Time),
        1 => Some(Form::Int),
        2 => Some(Form::Switch),
        3 => Some(Form::Choice { numbers: false }),
        9 => Some(Form::Choice { numbers: true }),
        _ => None,
    }
}

/// A time of the exposure control; `None` for a negative one.
fn exposure(value: i64) -> Option<Nanos<u64>> {
    u64::try_from(value).ok()?.checked_mul(EXPOSURE_UNIT.get()).map(Nanos::new)
}

/// The setting `value` of a control whose range is `range`; `None` for one that cannot be.
fn setting(range: &ControlRangeOwned, value: i64) -> Option<ControlSettingOwned> {
    Some(match range {
        ControlRangeOwned::Int { .. } => ControlSettingOwned::Int { value },
        ControlRangeOwned::Switch => ControlSettingOwned::Switch { on: value != 0 },
        ControlRangeOwned::Choice { items } => {
            let index = u32::try_from(value).ok()?;
            let name = items.iter().find(|item| item.index == index).map(|item| item.name.clone());
            ControlSettingOwned::Choice { index, name: name.unwrap_or_default() }
        }
        ControlRangeOwned::Time { .. } => ControlSettingOwned::Time { time: exposure(value)? },
        ControlRangeOwned::Unknown(_) => return None,
    })
}

/// The driver's number of `setting`; `None` for one that does not fit its 32 bits.
fn number(setting: &ControlSettingOwned) -> Option<i32> {
    match setting {
        ControlSettingOwned::Int { value } => i32::try_from(*value).ok(),
        ControlSettingOwned::Switch { on } => Some(i32::from(*on)),
        ControlSettingOwned::Choice { index, .. } => i32::try_from(*index).ok(),
        ControlSettingOwned::Time { time } => i32::try_from(time.get() / EXPOSURE_UNIT.get()).ok(),
        ControlSettingOwned::Unknown(_) => None,
    }
}

/// What the control of `reply` takes; `None` for a range that cannot be.
fn range(driver: &impl Calls, reply: &ControlReply, form: Form, notes: &mut Notes) -> Option<ControlRangeOwned> {
    if reply.min > reply.max {
        return None;
    }
    let step = u64::try_from(reply.step).ok().filter(|step| *step > 0).unwrap_or(1);
    Some(match form {
        Form::Int => ControlRangeOwned::Int { min: reply.min, max: reply.max, step },
        Form::Switch => ControlRangeOwned::Switch,
        Form::Time => ControlRangeOwned::Time {
            min: exposure(reply.min)?,
            max: exposure(reply.max)?,
            step: Nanos::new(step.checked_mul(EXPOSURE_UNIT.get())?),
        },
        Form::Choice { numbers } => {
            let (min, max) = (u32::try_from(reply.min).ok()?, u32::try_from(reply.max).ok()?);
            let last = max.min(min.saturating_add(CHOICES_MAX.get() - 1));
            if last < max {
                notes.add(format!("{}: entries past the first {}", reply.name, CHOICES_MAX.get()));
            }
            // an entry the driver refuses is one the camera does not have
            let entry = |index| menu_entry(driver, reply.id, index, numbers).ok().map(|name| ChoiceOwned { index, name });
            ControlRangeOwned::Choice { items: (min..=last).filter_map(entry).collect() }
        }
    })
}

/// The control `reply` tells of, with its value now; `None` with a note for one that is left out.
fn control(driver: &impl Calls, reply: &ControlReply, notes: &mut Notes) -> Result<Option<ControlOwned>, RefusalOwned> {
    if reply.kind == TYPE_CLASS || reply.flags & DISABLED != 0 {
        return Ok(None);
    }
    let Some(form) = form(reply).filter(|_| reply.flags & WRITE_ONLY == 0) else {
        notes.add(format!("{}: a control of a kind that is not carried ({})", reply.name, reply.kind));
        return Ok(None);
    };
    let Some(range) = range(driver, reply, form, notes) else {
        notes.add(format!("{}: a range that cannot be: {} to {}", reply.name, reply.min, reply.max));
        return Ok(None);
    };
    let now = match control_value(driver, reply.id) {
        Ok(value) => value,
        Err(errno) if errno.is_gone() => return Err(RefusalOwned::Gone),
        Err(errno) => {
            notes.add(format!("{}: its value cannot be read: {}", reply.name, errno.text()));
            return Ok(None);
        }
    };
    let Some(now) = setting(&range, now.into()) else {
        notes.add(format!("{}: a value that cannot be: {now}", reply.name));
        return Ok(None);
    };
    let locked = match reply.flags {
        flags if flags & READ_ONLY != 0 => Some(ControlLock::ReadOnly),
        flags if flags & INACTIVE != 0 => Some(ControlLock::Inactive),
        flags if flags & GRABBED != 0 => Some(ControlLock::Streaming),
        _ => None,
    };
    let default = (reply.min..=reply.max).contains(&reply.default).then(|| setting(&range, reply.default)).flatten();
    let value = ControlValueOwned {
        id: reply.id,
        kind: kind(reply.id),
        name: reply.name.clone(),
        setting: now,
    };
    Ok(Some(ControlOwned { value, range, default, locked }))
}

/// Every control of the camera, by its number.
///
/// # Errors
///
/// The camera is gone.
pub(crate) fn controls(driver: &impl Calls, notes: &mut Notes) -> Result<Vec<ControlOwned>, RefusalOwned> {
    let mut found = Vec::new();
    let mut last = 0;
    for _ in 0..CONTROLS_MAX.get() {
        let reply = match ControlReply::ask(driver, last | NEXT_CONTROL) {
            Ok(reply) => reply,
            Err(errno) if errno.is_gone() => return Err(RefusalOwned::Gone),
            // the end of the list, or a driver without controls
            Err(_) => return Ok(found),
        };
        if reply.id <= last || reply.id & NEXT_CONTROL != 0 {
            notes.add(format!("controls from {:#010x} on: the driver's list does not go on", reply.id));
            return Ok(found);
        }
        last = reply.id;
        found.extend(control(driver, &reply, notes)?);
    }
    notes.add(format!("controls past the first {}", CONTROLS_MAX.get()));
    Ok(found)
}

/// Sets control `id` and reads back what the driver made of it.
///
/// # Errors
///
/// [RefusalOwned::ControlRefused] with why, or the camera is gone.
pub fn set_control(driver: &impl Calls, id: u32, setting: &ControlSettingOwned) -> Result<ControlValueOwned, RefusalOwned> {
    let refused = |why: String| RefusalOwned::ControlRefused { id, why };
    if id & NEXT_CONTROL != 0 {
        return Err(refused("the camera has no such control".to_owned()));
    }
    let read = |notes: &mut Notes| match ControlReply::ask(driver, id) {
        Ok(reply) if reply.id == id => control(driver, &reply, notes),
        Ok(_) | Err(Errno::INVAL | Errno::NOTTY) => Ok(None),
        Err(errno) => Err(errno.refusal("VIDIOC_QUERY_EXT_CTRL")),
    };
    let mut notes = Notes::default();
    let missing = |notes: Notes| refused(notes.take().pop().unwrap_or_else(|| "the camera has no such control".to_owned()));
    let Some(control) = read(&mut notes)? else {
        return Err(missing(notes));
    };
    control.check(setting).map_err(refused)?;
    let value = number(setting).ok_or_else(|| refused("the setting does not fit the driver's 32 bits".to_owned()))?;
    match set_control_value(driver, id, value) {
        Ok(()) => {}
        Err(errno) if errno.is_gone() => return Err(RefusalOwned::Gone),
        Err(Errno::BUSY) => return Err(refused("it is fixed while the camera streams".to_owned())),
        Err(errno) => return Err(refused(errno.text())),
    }
    let now = read(&mut notes)?.ok_or_else(|| missing(notes))?;
    Ok(now.value)
}

/// What an event says control `known` is now: `value` in the driver's number; `None` for one that cannot be.
pub(crate) fn changed(known: &ControlOwned, value: i64) -> Option<ControlValueOwned> {
    Some(ControlValueOwned { setting: setting(&known.range, value)?, ..known.value.clone() })
}
