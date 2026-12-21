//! What the system tells about a capture device as it changes: the card plugged or unplugged (the kernel's uevents),
//! its controls changed (ALSA's control events), and programs starting or stopping on the card's outputs (`/proc`).
//!
//! One thread per watch polls the three; it follows the card by its id, so a card unplugged and plugged back under
//! another index is still the one watched.

use std::os::fd::{AsRawFd, OwnedFd};
use std::thread::JoinHandle;

use alsa::Ctl;
use alsa::poll::{Descriptors, pollfd};
use eventfull_audio_in::{ChangeKind, RefusalOwned, Tell, Watching};
use rustix::net::netlink::{self, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SocketFlags, SocketType};
use rustix::pipe::PipeFlags;

use super::card::{self, EAGAIN};
use crate::procfs::{Proc, Stream};
use crate::uevent::{Action, sound_event};

/// How often the card's outputs are read for programs starting or stopping.
const OUTPUTS_EVERY_MS: i32 = 500;

/// The kernel's multicast group of uevents.
const UEVENT_GROUP: u32 = 1;

/// Most bytes of one uevent message: the kernel sends at most 2 KiB of variables and a header.
const UEVENT_BYTES_MAX: usize = 8192;

/// Most descriptors polled: the wake pipe, the uevent socket and the card's controls.
const POLL_FDS_MAX: usize = 16;

/// Control events read in one go.
const CTL_EVENTS_MAX: u32 = 64;

/// Uevents read in one go.
const UEVENTS_MAX: u32 = 64;

/// Starts watching capture device `id`, calling `tell` for each change of it or its card.
pub(crate) fn watch(proc: &Proc, id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
    let found = card::find(proc, id)?;
    let system = |call: &str, error: rustix::io::Errno| RefusalOwned::Backend {
        call: call.to_owned(),
        code: error.raw_os_error(),
        text: error.to_string(),
    };
    let uevents = rustix::net::socket_with(
        AddressFamily::NETLINK,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        Some(netlink::KOBJECT_UEVENT),
    )
    .map_err(|e| system("socket(NETLINK_KOBJECT_UEVENT)", e))?;
    rustix::net::bind(&uevents, &SocketAddrNetlink::new(0, UEVENT_GROUP)).map_err(|e| system("bind(NETLINK_KOBJECT_UEVENT)", e))?;
    let (wake, woken) = rustix::pipe::pipe_with(PipeFlags::CLOEXEC).map_err(|e| system("pipe", e))?;
    let mut watcher = Watcher {
        proc: proc.clone(),
        card_id: found.card.id.clone(),
        card: Some(found.card.index),
        ctl: controls(found.card.index),
        uevents,
        woken,
        outputs: outputs(proc, found.card.index),
        tell,
    };
    let thread = std::thread::Builder::new()
        .name("alsa watch".to_owned())
        .spawn(move || watcher.run())
        .map_err(|e| RefusalOwned::Backend {
            call: "spawning the watch thread".to_owned(),
            code: e.raw_os_error().unwrap_or(0),
            text: e.to_string(),
        })?;
    Ok(Watching::new(Stopper { wake: Some(wake), thread: Some(thread) }))
}

/// Ends the watch's thread when dropped.
struct Stopper {
    wake: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stopper {
    fn drop(&mut self) {
        // Closing the write end wakes the thread's poll with a hang-up.
        self.wake.take();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// The card's controls with their events subscribed; `None` when they cannot be read.
fn controls(card: u32) -> Option<Ctl> {
    let ctl = Ctl::new(&format!("hw:{card}"), true).ok()?;
    ctl.subscribe_events(true).ok()?;
    Some(ctl)
}

/// Who has each of the card's outputs open, and whether it runs.
fn outputs(proc: &Proc, card: u32) -> Vec<(u32, u32, bool)> {
    proc.pcms(card)
        .into_iter()
        .filter(|&(_, stream)| stream == Stream::Playback)
        .flat_map(|(device, _)| {
            proc.substreams(card, device, Stream::Playback)
                .into_iter()
                .map(move |s| (device, s.owner, s.running))
        })
        .collect()
}

/// The watch's thread and what it follows.
struct Watcher {
    proc: Proc,
    card_id: String,
    card: Option<u32>,
    ctl: Option<Ctl>,
    uevents: OwnedFd,
    woken: OwnedFd,
    outputs: Vec<(u32, u32, bool)>,
    tell: Tell,
}

impl Watcher {
    fn run(&mut self) {
        let mut fds = vec![pollfd { fd: -1, events: 0, revents: 0 }; POLL_FDS_MAX];
        loop {
            let polled = self.fill(&mut fds);
            let Some(fds) = fds.get_mut(..polled) else { return };
            match alsa::poll::poll(fds, OUTPUTS_EVERY_MS) {
                Ok(_) => {}
                Err(error) if error.errno() == rustix::io::Errno::INTR.raw_os_error() => continue,
                Err(_) => return,
            }
            if fds.first().is_some_and(|fd| fd.revents != 0) {
                return;
            }
            if fds.get(1).is_some_and(|fd| fd.revents != 0) {
                self.uevents();
            }
            if fds.get(2..).is_some_and(|ctl| ctl.iter().any(|fd| fd.revents != 0)) {
                self.controls_changed();
            }
            self.outputs_changed();
        }
    }

    /// Fills `fds` with the wake pipe, the uevent socket and the card's controls; how many it filled.
    fn fill(&self, fds: &mut [pollfd]) -> usize {
        let readable = alsa::poll::Flags::IN.bits();
        let mut filled = 0;
        for fd in [self.woken.as_raw_fd(), self.uevents.as_raw_fd()] {
            if let Some(slot) = fds.get_mut(filled) {
                *slot = pollfd { fd, events: readable, revents: 0 };
                filled += 1;
            }
        }
        let ctl = self.ctl.as_ref().and_then(|ctl| ctl.fill(fds.get_mut(filled..)?).ok()).unwrap_or(0);
        filled + ctl
    }

    /// Tells the card plugged or unplugged, and follows it to its new index.
    fn uevents(&mut self) {
        let mut message = [0u8; UEVENT_BYTES_MAX];
        for _ in 0..UEVENTS_MAX {
            let Ok((_, received)) = rustix::net::recv(&self.uevents, &mut message, RecvFlags::DONTWAIT) else {
                return;
            };
            let Some(event) = message.get(..received.min(UEVENT_BYTES_MAX)).and_then(sound_event) else {
                continue;
            };
            match event.action {
                Action::Remove if self.card == Some(event.card) => {
                    self.card = None;
                    self.ctl = None;
                    (self.tell)(ChangeKind::Device);
                }
                Action::Add if self.card.is_none() => {
                    let index = self.proc.card(&self.card_id).map(|card| card.index);
                    if index == Some(event.card) {
                        self.card = index;
                        self.ctl = controls(event.card);
                        (self.tell)(ChangeKind::Device);
                    }
                }
                Action::Other if self.card == Some(event.card) => (self.tell)(ChangeKind::Property),
                _ => {}
            }
        }
    }

    /// Tells a jack plugged or unplugged as a state change, any other control as a property change.
    fn controls_changed(&mut self) {
        let Some(ctl) = &self.ctl else { return };
        let mut kind = None;
        for _ in 0..CTL_EVENTS_MAX {
            match ctl.read() {
                Ok(Some(event)) => {
                    let jack = event.get_id().get_name().is_ok_and(|name| name.ends_with(" Jack"));
                    kind = Some(if jack || kind == Some(ChangeKind::State) {
                        ChangeKind::State
                    } else {
                        ChangeKind::Property
                    });
                }
                // A nonblocking read with nothing left fails with EAGAIN.
                Ok(None) => break,
                Err(error) if error.errno() == EAGAIN => break,
                Err(_) => {
                    // A card gone fails its reads; its uevent tells the rest.
                    self.ctl = None;
                    break;
                }
            }
        }
        if let Some(kind) = kind {
            (self.tell)(kind);
        }
    }

    /// Tells a program starting or stopping on one of the card's outputs.
    fn outputs_changed(&mut self) {
        let Some(card) = self.card else { return };
        let now = outputs(&self.proc, card);
        if now != self.outputs {
            self.outputs = now;
            (self.tell)(ChangeKind::OutputSessions);
        }
    }
}
