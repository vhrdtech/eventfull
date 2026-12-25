//! The system's notifications about an endpoint and its device: endpoint states, properties, devices added or
//! removed, and programs starting or stopping on the same device's outputs.
//!
//! The callbacks only queue what they were told; one thread per watch holds the registrations, maps each
//! notification to the watched endpoint and follows the outputs' sessions as they come and go.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;

use eventfull_audio_in::{ChangeKind, RefusalOwned, Tell, Watching};
use wasapi::Direction;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateExpired, DEVICE_STATE, EDataFlow, ERole, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows_core::{BOOL, GUID, HSTRING, Interface, PCWSTR, Ref, implement};

use super::com::{com, win_refused};
use super::device;

/// Most notifications queued for a watch's thread; past them a burst is being told already.
const QUEUED_MAX: usize = 256;

/// A notification as a callback queued it.
enum Raw {
    /// Endpoint `id` was plugged, unplugged, turned on or off.
    State(String),
    /// Endpoint `id` was added or removed.
    Device(String),
    /// A property of endpoint `id` changed.
    Property(String),
    /// A session of one of the device's outputs was created, changed state or ended.
    Sessions,
    /// The watch was dropped.
    Stop,
}

/// Starts watching endpoint `id`, calling `tell` for each change of it or its device.
pub(crate) fn watch(id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
    let (send, queued) = sync_channel(QUEUED_MAX);
    let (ready, started) = sync_channel(1);
    let stop = send.clone();
    let id = id.to_owned();
    let thread = std::thread::Builder::new()
        .name("wasapi-watch".to_owned())
        .spawn(move || run(&id, &tell, &send, &queued, &ready))
        .map_err(|e| RefusalOwned::Backend {
            call: "spawning the watch thread".to_owned(),
            code: e.raw_os_error().unwrap_or(0),
            text: e.to_string(),
        })?;
    let started = started.recv().unwrap_or_else(|e| {
        Err(RefusalOwned::Backend {
            call: "starting the watch thread".to_owned(),
            code: 0,
            text: e.to_string(),
        })
    });
    let watch = Stopper { stop, thread: Some(thread) };
    started.map(|()| Watching::new(watch))
}

/// Ends the watch's thread when dropped.
struct Stopper {
    stop: SyncSender<Raw>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stopper {
    fn drop(&mut self) {
        // The thread drains the queue, so the stop waits at most for the notifications ahead of it.
        let _ended = self.stop.send(Raw::Stop);
        if let Some(thread) = self.thread.take() {
            let _joined = thread.join();
        }
    }
}

/// The watch's thread: registers, tells what concerns endpoint `id` until stopped, then unregisters.
fn run(id: &str, tell: &Tell, send: &SyncSender<Raw>, queued: &Receiver<Raw>, ready: &SyncSender<Result<(), RefusalOwned>>) {
    let registered = register(id, send);
    let (enumerator, client, mut card) = match registered {
        Ok(registered) => {
            let _told = ready.send(Ok(()));
            registered
        }
        Err(refusal) => {
            let _told = ready.send(Err(refusal));
            return;
        }
    };
    let mut outputs = Outputs::follow(&enumerator, &card, send);
    while let Ok(raw) = queued.recv() {
        let kind = match raw {
            Raw::Stop => break,
            Raw::Sessions => {
                outputs.refresh();
                Some(ChangeKind::OutputSessions)
            }
            Raw::State(other) => card.state(&other),
            Raw::Property(other) => card.of(&other).then_some(ChangeKind::Property),
            Raw::Device(other) => card.of(&other).then_some(ChangeKind::Device),
        };
        let Some(kind) = kind else { continue };
        if matches!(kind, ChangeKind::Device | ChangeKind::State) {
            // The card's endpoints, or which of them run, changed: its outputs are followed afresh.
            if let Ok(again) = Card::find(id) {
                card = again;
            }
            outputs.end();
            outputs = Outputs::follow(&enumerator, &card, send);
        }
        tell(kind);
    }
    outputs.end();
    // SAFETY: a COM call on a live interface, unregistering the client this thread registered.
    let _unregistered = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
}

/// Registers the endpoint notifications for endpoint `id`, as the watch's thread.
fn register(id: &str, send: &SyncSender<Raw>) -> Result<(IMMDeviceEnumerator, IMMNotificationClient, Card), RefusalOwned> {
    com()?;
    let card = Card::find(id)?;
    let enumerator = device::enumerator()?;
    let client: IMMNotificationClient = Endpoints { send: send.clone() }.into();
    // SAFETY: a COM call on a live interface; the client stays registered until this thread unregisters it.
    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
        .map_err(|error| win_refused("RegisterEndpointNotificationCallback", &error))?;
    Ok((enumerator, client, card))
}

/// The watched endpoint and the other endpoints of its device.
struct Card {
    /// The watched endpoint's id.
    id: String,
    /// The device's other endpoints, capture and render, present or not.
    others: Vec<String>,
    /// Those of them that render.
    outputs: Vec<String>,
}

impl Card {
    fn find(id: &str) -> Result<Self, RefusalOwned> {
        let described = device::describe(&device::find(id)?, None, None)?;
        let same = described.filter.as_deref().map(|filter| device::same_filter(id, filter)).unwrap_or_default();
        let mut card = Self { id: id.to_owned(), others: Vec::new(), outputs: Vec::new() };
        for other in &same {
            let Ok(other_id) = other.get_id() else { continue };
            if other.get_direction() == Direction::Render {
                card.outputs.push(other_id.clone());
            }
            card.others.push(other_id);
        }
        Ok(card)
    }

    /// Whether endpoint `id` is the watched one or another of its device.
    fn of(&self, id: &str) -> bool {
        self.id == id || self.others.iter().any(|other| other == id)
    }

    /// What a state change of endpoint `id` is to the watched endpoint: its own state, or its device changed.
    fn state(&self, id: &str) -> Option<ChangeKind> {
        if self.id == id {
            Some(ChangeKind::State)
        } else {
            self.of(id).then_some(ChangeKind::Device)
        }
    }
}

/// The sessions of the device's outputs, followed: a new one is told, and so is each start, stop and end.
struct Outputs {
    send: SyncSender<Raw>,
    followed: Vec<Output>,
}

/// One output's session manager, its registration and the sessions it has.
struct Output {
    manager: IAudioSessionManager2,
    created: IAudioSessionNotification,
    /// The registered events of each session, by its instance id.
    sessions: BTreeMap<String, (IAudioSessionControl, IAudioSessionEvents)>,
}

impl Outputs {
    /// Follows the card's outputs that run; one that does not is followed once it does (a state change).
    fn follow(enumerator: &IMMDeviceEnumerator, card: &Card, send: &SyncSender<Raw>) -> Self {
        let mut outputs = Self { send: send.clone(), followed: Vec::new() };
        for id in &card.outputs {
            if let Some(output) = Output::register(enumerator, id, send) {
                outputs.followed.push(output);
            }
        }
        outputs.refresh();
        outputs
    }

    /// Registers the events of sessions that are new and lets go of those that ended.
    fn refresh(&mut self) {
        for output in &mut self.followed {
            output.refresh(&self.send);
        }
    }

    fn end(&mut self) {
        for output in self.followed.drain(..) {
            output.end();
        }
    }
}

impl Output {
    fn register(enumerator: &IMMDeviceEnumerator, id: &str, send: &SyncSender<Raw>) -> Option<Self> {
        // SAFETY: COM calls on live interfaces; the id is a string the bindings copy.
        let device = unsafe { enumerator.GetDevice(&HSTRING::from(id)) }.ok()?;
        // SAFETY: a COM call on a live interface; no activation parameters.
        let manager = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }.ok()?;
        let created: IAudioSessionNotification = Created { send: send.clone() }.into();
        // SAFETY: a COM call on a live interface; the notification stays registered until `end`.
        unsafe { manager.RegisterSessionNotification(&created) }.ok()?;
        Some(Self { manager, created, sessions: BTreeMap::new() })
    }

    /// Windows tells new sessions only once the sessions were enumerated, so this runs right after registering.
    fn refresh(&mut self, send: &SyncSender<Raw>) {
        self.sessions.retain(|_, (control, events)| {
            // SAFETY: a COM call on a live interface.
            let ended = unsafe { control.GetState() }.map_or(true, |state| state == AudioSessionStateExpired);
            if ended {
                // SAFETY: a COM call on a live interface, unregistering events this thread registered.
                let _unregistered = unsafe { control.UnregisterAudioSessionNotification(&*events) };
            }
            !ended
        });
        // SAFETY: a COM call on a live interface.
        let Ok(list) = (unsafe { self.manager.GetSessionEnumerator() }) else {
            return;
        };
        // SAFETY: a COM call on a live interface.
        let count = unsafe { list.GetCount() }.unwrap_or(0);
        for index in 0..count {
            // SAFETY: a COM call on a live interface, with an index below its count.
            let Ok(control) = (unsafe { list.GetSession(index) }) else {
                continue;
            };
            let Some(instance) = instance(&control) else { continue };
            if self.sessions.contains_key(&instance) {
                continue;
            }
            let events: IAudioSessionEvents = Session { send: send.clone() }.into();
            // SAFETY: a COM call on a live interface; the events stay registered until the session ends or `end`.
            if unsafe { control.RegisterAudioSessionNotification(&events) }.is_ok() {
                self.sessions.insert(instance, (control, events));
            }
        }
    }

    fn end(self) {
        for (control, events) in self.sessions.values() {
            // SAFETY: a COM call on a live interface, unregistering events this thread registered.
            let _unregistered = unsafe { control.UnregisterAudioSessionNotification(events) };
        }
        // SAFETY: a COM call on a live interface, unregistering the notification this thread registered.
        let _unregistered = unsafe { self.manager.UnregisterSessionNotification(&self.created) };
    }
}

/// A session's instance id, unique per session on the system.
fn instance(control: &IAudioSessionControl) -> Option<String> {
    let control: IAudioSessionControl2 = control.cast().ok()?;
    // SAFETY: a COM call on a live interface; the string it gives is the caller's, freed below.
    let text = unsafe { control.GetSessionInstanceIdentifier() }.ok()?;
    // SAFETY: Windows gave a valid, terminated string.
    let instance = unsafe { text.to_string() }.ok();
    // SAFETY: the string came from the COM allocator and is not used after.
    unsafe { CoTaskMemFree(Some(text.0.cast_const().cast())) };
    instance
}

/// Queues `raw` for the watch's thread; a full queue drops it, the burst being told already.
fn queue(send: &SyncSender<Raw>, raw: Raw) {
    let _full = send.try_send(raw);
}

/// Queues the endpoint notifications.
#[implement(IMMNotificationClient)]
struct Endpoints {
    send: SyncSender<Raw>,
}

impl Endpoints {
    fn queue(&self, id: &PCWSTR, raw: fn(String) -> Raw) {
        // SAFETY: Windows passes a terminated string valid for the call.
        if let Ok(id) = unsafe { id.to_string() } {
            queue(&self.send, raw(id));
        }
    }
}

impl IMMNotificationClient_Impl for Endpoints_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, _state: DEVICE_STATE) -> windows_core::Result<()> {
        self.queue(id, Raw::State);
        Ok(())
    }

    fn OnDeviceAdded(&self, id: &PCWSTR) -> windows_core::Result<()> {
        self.queue(id, Raw::Device);
        Ok(())
    }

    fn OnDeviceRemoved(&self, id: &PCWSTR) -> windows_core::Result<()> {
        self.queue(id, Raw::Device);
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnPropertyValueChanged(&self, id: &PCWSTR, _key: &PROPERTYKEY) -> windows_core::Result<()> {
        self.queue(id, Raw::Property);
        Ok(())
    }
}

/// Queues each session created on an output.
#[implement(IAudioSessionNotification)]
struct Created {
    send: SyncSender<Raw>,
}

impl IAudioSessionNotification_Impl for Created_Impl {
    fn OnSessionCreated(&self, _session: Ref<IAudioSessionControl>) -> windows_core::Result<()> {
        queue(&self.send, Raw::Sessions);
        Ok(())
    }
}

/// Queues a session's starts, stops and end.
#[implement(IAudioSessionEvents)]
struct Session {
    send: SyncSender<Raw>,
}

impl IAudioSessionEvents_Impl for Session_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _context: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _path: &PCWSTR, _context: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _volume: f32, _mute: BOOL, _context: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnChannelVolumeChanged(&self, _count: u32, _volumes: *const f32, _changed: u32, _context: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _grouping: *const GUID, _context: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _state: AudioSessionState) -> windows_core::Result<()> {
        queue(&self.send, Raw::Sessions);
        Ok(())
    }

    fn OnSessionDisconnected(&self, _reason: AudioSessionDisconnectReason) -> windows_core::Result<()> {
        queue(&self.send, Raw::Sessions);
        Ok(())
    }
}
