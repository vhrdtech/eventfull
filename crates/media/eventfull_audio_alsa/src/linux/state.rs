//! A capture device's state now: who has it and the card's other devices open, the reservation, levels, mute and
//! whether this user may open it; read without opening it.

use std::path::Path;

use eventfull_audio_in::{Consent, Direction, Presence, RefusalOwned, SameDeviceOwned, SessionOwned, SessionState, StateOwned};
use exact_units::Fixed;
use rustix::fs::{Access, access};

use super::card::{self, Found};
use super::input::Settings;
use super::{mixer, reserve, shared};
use crate::id::HwId;
use crate::procfs::{Proc, Stream};

/// The programs with a PCM device open, running or not.
pub(crate) fn sessions(proc: &Proc, card: u32, device: u32, stream: Stream) -> Vec<SessionOwned> {
    proc.substreams(card, device, stream)
        .into_iter()
        .map(|sub| SessionOwned {
            process: sub.owner,
            name: proc.comm(sub.owner),
            state: if sub.running {
                SessionState::Active
            } else {
                SessionState::Inactive
            },
        })
        .collect()
}

/// The card's other PCM devices, with the rate they run at and who has them open.
pub(crate) fn same_device(proc: &Proc, found: &Found) -> Vec<SameDeviceOwned> {
    let index = found.card.index;
    proc.pcms(index)
        .into_iter()
        .filter(|&(device, stream)| (device, stream) != (found.device, Stream::Capture))
        .filter_map(|(device, stream)| {
            let id = HwId::new(&found.card.id, device)?;
            let direction = match stream {
                Stream::Playback => Direction::Render,
                Stream::Capture => Direction::Capture,
            };
            Some(SameDeviceOwned {
                id: id.to_string(),
                name: proc.pcm_name(index, device, stream).unwrap_or_else(|| format!("PCM {device}")),
                direction,
                shared_rate: proc.rate(index, device, stream).map(Fixed::new),
                sessions: sessions(proc, index, device, stream),
            })
        })
        .collect()
}

/// Whether this user may open the device node of `found`: the audio group, or the seat's ACL.
fn consent(dev: &Path, found: &Found) -> Consent {
    let node = dev.join(format!("pcmC{}D{}c", found.card.index, found.device));
    match access(&node, Access::READ_OK | Access::WRITE_OK) {
        Ok(()) => Consent::Allowed,
        Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) => Consent::Denied,
        Err(_) => Consent::Unreadable,
    }
}

/// The device's state now, read without opening it.
pub(crate) fn state(settings: &Settings, id: &str) -> Result<StateOwned, RefusalOwned> {
    let proc = &settings.proc;
    let found = card::find(proc, id)?;
    let (volume, mute) = mixer::levels(found.card.index, found.device);
    let reserved = reserve::holder(found.card.index, proc);
    let served = shared::served(settings);
    let (clients, engine) = served.map(|served| (served.clients(&found), served.levels(&found))).unwrap_or_default();
    Ok(StateOwned {
        presence: Presence::Active,
        volume,
        mute,
        sessions: sessions(proc, found.card.index, found.device, Stream::Capture),
        same_device: same_device(proc, &found),
        consent: consent(Path::new("/dev/snd"), &found),
        reserved,
        open: None,
        clients,
        engine,
    })
}
