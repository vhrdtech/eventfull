//! The device reservation, `org.freedesktop.ReserveDevice1`: who may use a card, agreed over the session bus.
//!
//! A sound server (PipeWire through WirePlumber, PulseAudio) owns the bus name `org.freedesktop.ReserveDevice1.Audio<N>`
//! while it uses card `N`. Before a stream opens the card, the name is asked for; a holder is asked to let go by its
//! `RequestRelease` with this program's priority, and closes the card when it agrees. The name is kept while the
//! stream is open, and a holder asking it back is told no; dropping the [Reservation] gives the name back.
//!
//! zbus drives a connection only while a thread runs its `block_on`, so each bus call runs on a thread of its own:
//! a query on a thread that ends with it, a reservation on a thread that serves `RequestRelease` until it is dropped.

use std::num::NonZeroUsize;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eventfull_audio_in::HolderOwned;
use zbus::conn::Builder;
use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::names::{BusName, WellKnownName};
use zbus::proxy::{self, CacheProperties};
use zbus::{Connection, ObjectPath, Proxy};
use zruntime::sync::mpmc::{self, Sender};

use crate::procfs::Proc;

/// The interface of a reservation's object.
const INTERFACE: &str = "org.freedesktop.ReserveDevice1";

/// Longest wait for a bus call: a holder asked to let go closes the card before it answers.
const CALL_WAIT: Duration = Duration::from_secs(2);

/// Longest wait for the reservation's thread to take the name: a few calls of at most [CALL_WAIT] each.
const RESERVE_WAIT_MAX: Duration = Duration::from_secs(8);

/// The priority a stream asks with unless set: the highest, as JACK asks.
pub(crate) const PRIORITY_DEFAULT: i32 = i32::MAX;

/// What this program says of itself when it asks for a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asker {
    /// Its name, which a holder shows.
    pub(crate) application: String,
    /// The priority it asks with: a holder lets go to a higher one if it wants to.
    pub(crate) priority: i32,
}

/// Why a reservation was not had.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The holder did not let go, or did not answer in time.
    Held(HolderOwned),
    /// A call on the bus failed.
    Bus {
        /// The call.
        call: &'static str,
        /// What failed, as zbus or the thread tells it.
        error: String,
    },
}

/// The session bus, with calls that wait at most [CALL_WAIT]; `None` when there is none (a PC without a desktop, ssh
/// without a user bus): nobody can hold a reservation then.
async fn session() -> Option<Connection> {
    Builder::session().method_timeout(CALL_WAIT).build().await.ok()
}

/// The bus name card `card`'s reservation goes by.
fn name(card: u32) -> WellKnownName<'static> {
    WellKnownName::try_from(format!("org.freedesktop.ReserveDevice1.Audio{card}")).expect("a valid bus name: letters, dots and digits")
}

/// The object card `card`'s reservation is served at.
fn path(card: u32) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/org/freedesktop/ReserveDevice1/Audio{card}")).expect("a valid object path: letters, slashes and digits")
}

/// Who holds card `card`'s reservation; `None` when nobody does or there is no session bus.
pub(crate) fn holder(card: u32, proc: &Proc) -> Option<HolderOwned> {
    thread::scope(|scope| {
        let asked = thread::Builder::new()
            .name("alsa reservation query".to_owned())
            .spawn_scoped(scope, || {
                zbus::block_on(async {
                    let bus = session().await?;
                    let dbus = DBusProxy::new(&bus).await.ok()?;
                    if !dbus.name_has_owner(BusName::from(name(card))).await.ok()? {
                        return None;
                    }
                    Some(describe(&bus, &dbus, card, proc).await)
                })
            })
            .ok()?;
        asked.join().ok().flatten()
    })
}

/// The reservation's object on `bus`, read without a property cache; `None` when it cannot be reached.
async fn object(bus: &Connection, card: u32) -> Option<Proxy<'static>> {
    proxy::Builder::new(bus)
        .destination(name(card))
        .path(path(card))
        .interface(INTERFACE)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()
}

/// The holder of card `card`'s reservation as it names itself, with its process; what it does not tell is left
/// empty.
async fn describe(bus: &Connection, dbus: &DBusProxy<'_>, card: u32, proc: &Proc) -> HolderOwned {
    let process = dbus.get_connection_unix_process_id(BusName::from(name(card))).await.ok();
    let object = object(bus, card).await;
    let text = async |property: &str| match &object {
        Some(object) => object.get_property::<String>(property).await.unwrap_or_default(),
        None => String::new(),
    };
    let priority = match &object {
        Some(object) => object.get_property::<i32>("Priority").await.unwrap_or(0),
        None => 0,
    };
    HolderOwned {
        application: text("ApplicationName").await,
        device: text("ApplicationDeviceName").await,
        priority,
        process,
        process_name: process.map(|process| proc.comm(process)).unwrap_or_default(),
    }
}

/// Card `card`'s reservation, held by its thread until dropped.
#[derive(Debug)]
pub(crate) struct Reservation {
    release: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // Closing the channel ends the thread's wait; it gives the name back before it ends.
        self.release.close();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

/// What the reservation's thread answers: whether a holder let go, `None` without a session bus.
type Taken = Result<Option<bool>, Refused>;

/// Takes card `card`'s reservation for device `device`, asking its holder to let go; whether a holder let go. Without
/// a session bus nobody can hold it, and nothing is taken.
pub(crate) fn reserve(card: u32, device: &str, asker: &Asker, proc: &Proc) -> Result<Option<(Reservation, bool)>, Refused> {
    let (release, released) = mpmc::bounded::<()>(NonZeroUsize::MIN);
    let (taken_tx, taken_rx) = sync_channel::<Taken>(1);
    let reserver = Reserver {
        application: asker.application.clone(),
        device: device.to_owned(),
        priority: asker.priority,
    };
    let proc = proc.clone();
    let thread = thread::Builder::new()
        .name("alsa reservation".to_owned())
        .spawn(move || {
            zbus::block_on(async move {
                let Some(bus) = session().await else {
                    taken_tx.send(Ok(None)).ok();
                    return;
                };
                let taken = take(&bus, card, reserver, &proc).await;
                let held = matches!(taken, Ok(Some(_)));
                if taken_tx.send(taken).is_ok() && held {
                    // Nothing is ever sent: the wait ends when the reservation drops and closes the channel.
                    released.recv().await.ok();
                }
                give_back(&bus, card).await;
            });
        })
        .map_err(|error| Refused::Bus {
            call: "spawning the reservation's thread",
            error: error.to_string(),
        })?;
    let reservation = Reservation { release, thread: Some(thread) };
    match taken_rx.recv_timeout(RESERVE_WAIT_MAX) {
        Ok(Ok(Some(took))) => Ok(Some((reservation, took))),
        Ok(Ok(None)) => Ok(None),
        Ok(Err(refused)) => Err(refused),
        // The reservation drops here, and its thread gives back whatever it took.
        Err(RecvTimeoutError::Timeout) => Err(Refused::Bus {
            call: "RequestName",
            error: format!("no answer within {RESERVE_WAIT_MAX:?}"),
        }),
        Err(RecvTimeoutError::Disconnected) => Err(Refused::Bus { call: "the reservation's thread", error: "it ended".to_owned() }),
    }
}

/// Serves the reservation's object on `bus` and asks for card `card`'s name, asking its holder to let go; whether a
/// holder let go.
async fn take(bus: &Connection, card: u32, reserver: Reserver, proc: &Proc) -> Taken {
    let bus_error = |call| move |error: zbus::Error| Refused::Bus { call, error: error.to_string() };
    let priority = reserver.priority;
    bus.object_server().at(path(card), reserver).await.map_err(bus_error("serving RequestRelease"))?;
    let dbus = DBusProxy::new(bus).await.map_err(bus_error("the bus's own interface"))?;
    let asked = dbus
        .request_name(name(card), RequestNameFlags::DO_NOT_QUEUE)
        .await
        .map_err(|e| bus_error("RequestName")(e.into()))?;
    if matches!(asked, RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) {
        return Ok(Some(false));
    }
    let holder = describe(bus, &dbus, card, proc).await;
    if !request_release(bus, card, priority).await {
        return Err(Refused::Held(holder));
    }
    let flags = RequestNameFlags::DO_NOT_QUEUE | RequestNameFlags::REPLACE_EXISTING;
    match dbus.request_name(name(card), flags).await.map_err(|e| bus_error("RequestName")(e.into()))? {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => Ok(Some(true)),
        RequestNameReply::InQueue | RequestNameReply::Exists => Err(Refused::Held(holder)),
    }
}

/// Gives card `card`'s name and object back on `bus`. The bus takes the name back when the connection closes too;
/// giving it back first tells the holder at once.
async fn give_back(bus: &Connection, card: u32) {
    if let Ok(dbus) = DBusProxy::new(bus).await {
        dbus.release_name(name(card)).await.ok();
    }
    bus.object_server().remove::<Reserver, _>(path(card)).await.ok();
}

/// Asks the holder of card `card`'s reservation to let go at `priority`; false when it refuses, fails or does not
/// answer within [CALL_WAIT].
async fn request_release(bus: &Connection, card: u32, priority: i32) -> bool {
    match object(bus, card).await {
        Some(object) => object.call::<_, _, bool>("RequestRelease", &(priority,)).await.unwrap_or(false),
        None => false,
    }
}

/// The reservation's object while a stream holds the card: it names this program and never lets go.
struct Reserver {
    application: String,
    device: String,
    priority: i32,
}

#[zbus::interface(name = "org.freedesktop.ReserveDevice1")]
impl Reserver {
    /// A recording is not cut short: another program asking for the card is told no, whatever its priority.
    #[expect(clippy::unused_self, reason = "zbus calls an interface's methods on its object")]
    fn request_release(&self, _priority: i32) -> bool {
        false
    }

    #[zbus(property)]
    fn priority(&self) -> i32 {
        self.priority
    }

    #[zbus(property)]
    fn application_name(&self) -> String {
        self.application.clone()
    }

    #[zbus(property)]
    fn application_device_name(&self) -> String {
        self.device.clone()
    }
}
