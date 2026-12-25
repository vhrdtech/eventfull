//! The cards and their capture devices, as `/proc` and sysfs tell them; ALSA's errors as refusals.

use alsa::pcm::PCM;
use alsa::{Ctl, Direction};
use eventfull_audio_in::{DriverOwned, EndpointOwned, ModesOwned, Presence, RefusalOwned};

use super::shared::Served;
use crate::id::HwId;
use crate::procfs::{Card, Proc, Stream};
use crate::sysfs::Sys;

/// Who provides every card's driver: the kernel's sound drivers.
const PROVIDER: &str = "Linux";

/// A capture device found: its card and its id.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    /// Its card.
    pub(crate) card: Card,
    /// Its device number on the card.
    pub(crate) device: u32,
    /// Its id, `hw:CARD=<id>,DEV=<n>`.
    pub(crate) id: HwId,
}

/// The capture devices of every card present, in card order.
pub(crate) fn captures(proc: &Proc) -> Vec<Found> {
    proc.cards()
        .into_iter()
        .flat_map(|card| {
            let devices: Vec<u32> = proc.pcms(card.index).into_iter().filter(|(_, s)| *s == Stream::Capture).map(|(d, _)| d).collect();
            devices
                .into_iter()
                .filter_map(move |device| Some(Found { id: HwId::new(&card.id, device)?, card: card.clone(), device }))
        })
        .collect()
}

/// The capture device with id `id`.
pub(crate) fn find(proc: &Proc, id: &str) -> Result<Found, RefusalOwned> {
    let none = || RefusalOwned::NoSuchEndpoint { id: id.to_owned() };
    let hw = HwId::parse(id).ok_or_else(none)?;
    let card = proc.card(&hw.card).ok_or_else(none)?;
    if !proc.pcms(card.index).contains(&(hw.device, Stream::Capture)) {
        return Err(none());
    }
    Ok(Found { card, device: hw.device, id: hw })
}

/// The endpoint of a capture device: its names, USB identity and driver, and how the sound server as read in `served` shares it.
pub(crate) fn describe(proc: &Proc, sys: &Sys, found: &Found, served: Option<&Served>) -> EndpointOwned {
    let index = found.card.index;
    let name = proc
        .pcm_name(index, found.device, Stream::Capture)
        .unwrap_or_else(|| format!("PCM {}", found.device));
    EndpointOwned {
        id: found.id.to_string(),
        name,
        device: found.card.name.clone(),
        usb: sys.usb(index),
        driver: Some(DriverOwned {
            service: sys.module(index).unwrap_or_default(),
            description: found.card.driver.clone(),
            provider: PROVIDER.to_owned(),
            version: proc.kernel_release(),
        }),
        presence: Presence::Active,
        default: false,
        remote: None,
        modes: Some(ModesOwned {
            exclusive: true,
            shared: served.and_then(|served| served.offer(found)),
        }),
    }
}

/// Card `card`'s controls with their change events subscribed, read without blocking; `None` when they cannot be
/// watched.
pub(crate) fn events(card: u32) -> Option<Ctl> {
    let ctl = Ctl::new(&format!("hw:{card}"), true).ok()?;
    ctl.subscribe_events(true).ok()?;
    Some(ctl)
}

/// The capture device `found` opened, not started; nonblocking, so a busy device is refused at once.
pub(crate) fn open(proc: &Proc, found: &Found) -> Result<PCM, RefusalOwned> {
    PCM::new(&found.id.to_string(), Direction::Capture, true).map_err(|error| open_refused(proc, found, &error))
}

/// What a failed open of `found` tells: who holds it, a denied device node, a card gone.
pub(crate) fn open_refused(proc: &Proc, found: &Found, error: &alsa::Error) -> RefusalOwned {
    match error.errno() {
        EBUSY => RefusalOwned::Held {
            reserved: None,
            sessions: crate::linux::state::sessions(proc, found.card.index, found.device, Stream::Capture),
        },
        EACCES | EPERM => RefusalOwned::ConsentDenied,
        ENOENT | ENODEV | ENXIO => {
            if proc.card(&found.card.id).is_some() {
                RefusalOwned::NoSuchEndpoint { id: found.id.to_string() }
            } else {
                RefusalOwned::EndpointGone
            }
        }
        _ => refused(error),
    }
}

/// An ALSA call's failure as a refusal: the call, its errno and the system's text for it.
pub(crate) fn refused(error: &alsa::Error) -> RefusalOwned {
    let code = error.errno();
    let text = rustix::io::Errno::from_raw_os_error(code).to_string();
    RefusalOwned::Backend { call: error.func().to_owned(), code, text }
}

/// Whether `error` says the card is gone.
pub(crate) fn gone(error: &alsa::Error) -> bool {
    matches!(error.errno(), ENODEV | ENXIO)
}

/// The errno values told apart.
const EBUSY: i32 = rustix::io::Errno::BUSY.raw_os_error();
const EACCES: i32 = rustix::io::Errno::ACCESS.raw_os_error();
const EPERM: i32 = rustix::io::Errno::PERM.raw_os_error();
const ENOENT: i32 = rustix::io::Errno::NOENT.raw_os_error();
const ENODEV: i32 = rustix::io::Errno::NODEV.raw_os_error();
const ENXIO: i32 = rustix::io::Errno::NXIO.raw_os_error();
/// The errno of an xrun.
pub(crate) const EPIPE: i32 = rustix::io::Errno::PIPE.raw_os_error();
/// The errno of a suspended device.
pub(crate) const ESTRPIPE: i32 = rustix::io::Errno::STRPIPE.raw_os_error();
/// The errno of a call that would wait on a nonblocking device.
pub(crate) const EAGAIN: i32 = rustix::io::Errno::AGAIN.raw_os_error();
