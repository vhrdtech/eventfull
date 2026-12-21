//! The device reservation, `org.freedesktop.ReserveDevice1`: who may use a card, agreed over the session bus.
//!
//! A sound server (PipeWire through WirePlumber, PulseAudio) owns the bus name `org.freedesktop.ReserveDevice1.Audio<N>`
//! while it uses card `N`. Before a stream opens the card, the name is asked for; a holder is asked to let go by its
//! `RequestRelease` with this program's priority, and closes the card when it agrees. The name is kept while the
//! stream is open, and a holder asking it back is told no; dropping the [Reservation] gives the name back.

use std::time::Duration;

use eventfull_audio_in::HolderOwned;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, connection, proxy};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::names::{BusName, WellKnownName};
use zbus::proxy::CacheProperties;
use zbus::zvariant::ObjectPath;

use crate::procfs::Proc;

/// The interface of a reservation's object.
const INTERFACE: &str = "org.freedesktop.ReserveDevice1";

/// Longest wait for a bus call: a holder asked to let go closes the card before it answers.
const CALL_WAIT: Duration = Duration::from_secs(2);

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
        /// What failed, as zbus tells it.
        error: String,
    },
}

/// The session bus, with calls that wait at most [CALL_WAIT]; `None` when there is none (a PC without a desktop, ssh
/// without a user bus): nobody can hold a reservation then.
pub(crate) fn session() -> Option<Connection> {
    connection::Builder::session().ok()?.method_timeout(CALL_WAIT).build().ok()
}

/// The bus name card `card`'s reservation goes by.
fn name(card: u32) -> WellKnownName<'static> {
    WellKnownName::try_from(format!("org.freedesktop.ReserveDevice1.Audio{card}")).expect("a valid bus name: letters, dots and digits")
}

/// The object card `card`'s reservation is served at.
fn path(card: u32) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/org/freedesktop/ReserveDevice1/Audio{card}")).expect("a valid object path: letters, slashes and digits")
}

/// Who holds card `card`'s reservation; `None` when nobody does.
pub(crate) fn holder(bus: &Connection, card: u32, proc: &Proc) -> Option<HolderOwned> {
    let dbus = DBusProxy::new(bus).ok()?;
    let name = name(card);
    if !dbus.name_has_owner(BusName::from(name.clone())).ok()? {
        return None;
    }
    Some(describe(bus, &dbus, card, proc))
}

/// The holder of card `card`'s reservation as it names itself, with its process; what it does not tell is left
/// empty.
fn describe(bus: &Connection, dbus: &DBusProxy<'_>, card: u32, proc: &Proc) -> HolderOwned {
    let process = dbus.get_connection_unix_process_id(BusName::from(name(card))).ok();
    let object: Option<zbus::blocking::Proxy<'_>> = proxy::Builder::new(bus)
        .destination(name(card))
        .and_then(|b| b.path(path(card)))
        .and_then(|b| b.interface(INTERFACE))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(proxy::Builder::build)
        .ok();
    let text = |property: &str| object.as_ref().and_then(|o| o.get_property::<String>(property).ok()).unwrap_or_default();
    HolderOwned {
        application: text("ApplicationName"),
        device: text("ApplicationDeviceName"),
        priority: object.as_ref().and_then(|o| o.get_property::<i32>("Priority").ok()).unwrap_or(0),
        process,
        process_name: process.map(|process| proc.comm(process)).unwrap_or_default(),
    }
}

/// Card `card`'s reservation, held until dropped.
#[derive(Debug)]
pub(crate) struct Reservation {
    bus: Connection,
    card: u32,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // The bus takes the name back when the connection closes too; giving it back first tells the holder at once.
        if let Ok(dbus) = DBusProxy::new(&self.bus) {
            dbus.release_name(name(self.card)).ok();
        }
        self.bus.object_server().remove::<Reserver, _>(path(self.card)).ok();
    }
}

/// Takes card `card`'s reservation on `bus` for device `device`, asking its holder to let go; whether a holder let go.
pub(crate) fn reserve(bus: Connection, card: u32, device: &str, asker: &Asker, proc: &Proc) -> Result<(Reservation, bool), Refused> {
    let bus_error = |call| move |error: zbus::Error| Refused::Bus { call, error: error.to_string() };
    let reserver = Reserver {
        application: asker.application.clone(),
        device: device.to_owned(),
        priority: asker.priority,
    };
    bus.object_server().at(path(card), reserver).map_err(bus_error("serving RequestRelease"))?;
    // From here on the drop gives back the name and the object, whatever happens.
    let reservation = Reservation { bus, card };
    let dbus = DBusProxy::new(&reservation.bus).map_err(bus_error("the bus's own interface"))?;
    let asked = dbus
        .request_name(name(card), RequestNameFlags::DoNotQueue.into())
        .map_err(|e| bus_error("RequestName")(e.into()))?;
    if matches!(asked, RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) {
        return Ok((reservation, false));
    }
    let holder = describe(&reservation.bus, &dbus, card, proc);
    if !request_release(&reservation.bus, card, asker.priority) {
        return Err(Refused::Held(holder));
    }
    let flags = RequestNameFlags::DoNotQueue | RequestNameFlags::ReplaceExisting;
    match dbus.request_name(name(card), flags).map_err(|e| bus_error("RequestName")(e.into()))? {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => Ok((reservation, true)),
        RequestNameReply::InQueue | RequestNameReply::Exists => Err(Refused::Held(holder)),
    }
}

/// Asks the holder of card `card`'s reservation to let go at `priority`; false when it refuses, fails or does not
/// answer within [CALL_WAIT].
fn request_release(bus: &Connection, card: u32, priority: i32) -> bool {
    let object: zbus::Result<zbus::blocking::Proxy<'_>> = proxy::Builder::new(bus)
        .destination(name(card))
        .and_then(|b| b.path(path(card)))
        .and_then(|b| b.interface(INTERFACE))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(proxy::Builder::build);
    object.and_then(|o| o.call::<_, _, bool>("RequestRelease", &(priority,))).unwrap_or(false)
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
