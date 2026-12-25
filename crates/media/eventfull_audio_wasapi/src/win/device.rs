//! Capture endpoints: listing, lookup, and the device node behind each, read for its USB ids and driver.

use eventfull_audio_in::{DriverOwned, EndpointOwned, ModesOwned, Presence, RefusalOwned, Remote, SharedOwned, UsbDevice};
use wasapi::{Device, DeviceEnumerator, DeviceState, Direction};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_InstanceId;
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_DriverDesc, DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPKEY_Device_InstanceId,
    DEVPKEY_Device_LocationPaths, DEVPKEY_Device_Service, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
};
use windows::Win32::Foundation::{DEVPROPKEY, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATEMASK_ALL, EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator, eAll, eCapture,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows_core::HSTRING;

use super::com::{Properties, refused, win_refused};
use super::probe::format;
use crate::{ENGINE, devnode};

/// The endpoint property holding the instance path of the kernel streaming filter the endpoint belongs to, after a
/// `{n}.` prefix.
const PKEY_FILTER_INSTANCE: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows_core::GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
    pid: 2,
};

/// Device nodes walked up from a filter for its USB device: the interface's node, its composite parent, the device.
const ANCESTORS_MAX: usize = 3;

/// UTF-16 units read from a device node property: an instance path is at most 200 characters.
const DEVNODE_TEXT_MAX: usize = 512;

/// `E_NOTFOUND`: no endpoint has the id.
const NOT_FOUND: i32 = 0x8007_0490_u32.cast_signed();

/// `E_INVALIDARG`: the id is not one an endpoint could have; the id is GetDevice's only argument.
const INVALID_ARG: i32 = 0x8007_0057_u32.cast_signed();

/// An endpoint described, with the instance path of its filter for grouping endpoints of one device.
pub(crate) struct Described {
    pub(crate) endpoint: EndpointOwned,
    pub(crate) filter: Option<String>,
}

pub(crate) fn enumerator() -> Result<IMMDeviceEnumerator, RefusalOwned> {
    // SAFETY: a COM call; the class and interface ids come from the bindings.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|error| win_refused("CoCreateInstance", &error))
}

/// Every endpoint of `flow`, present or not.
fn every(flow: EDataFlow) -> Result<Vec<Device>, RefusalOwned> {
    let enumerator = enumerator()?;
    // SAFETY: a COM call on a live interface.
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATEMASK_ALL)) }
        .map_err(|error| win_refused("EnumAudioEndpoints", &error))?;
    // SAFETY: a COM call on a live interface.
    let count = unsafe { collection.GetCount() }.map_err(|error| win_refused("GetCount", &error))?;
    let mut devices = Vec::new();
    for index in 0..count {
        // SAFETY: a COM call on a live interface, with an index below its count.
        let device = unsafe { collection.Item(index) }.map_err(|error| win_refused("Item", &error))?;
        devices.push(Device::from_immdevice(device).map_err(|error| refused("GetDataFlow", &error))?);
    }
    Ok(devices)
}

/// Every capture endpoint, present or not.
pub(crate) fn captures() -> Result<Vec<Device>, RefusalOwned> {
    every(eCapture)
}

/// The capture endpoint `id`.
pub(crate) fn find(id: &str) -> Result<Device, RefusalOwned> {
    let enumerator = DeviceEnumerator::new().map_err(|error| refused("CoCreateInstance", &error))?;
    let device = enumerator.get_device(id).map_err(|error| match super::com::hresult(&error) {
        Some(NOT_FOUND | INVALID_ARG) => RefusalOwned::NoSuchEndpoint { id: id.to_owned() },
        _ => refused("GetDevice", &error),
    })?;
    if device.get_direction() != Direction::Capture {
        return Err(RefusalOwned::NoSuchEndpoint { id: id.to_owned() });
    }
    Ok(device)
}

/// The id of the default capture endpoint, when there is one.
pub(crate) fn default_id() -> Option<String> {
    let enumerator = DeviceEnumerator::new().ok()?;
    enumerator.get_default_device(Direction::Capture).ok()?.get_id().ok()
}

/// What the endpoint is: its names, presence, device node, USB ids and driver; `remote` says why it is not the PC's
/// own sound card, when it is not.
pub(crate) fn describe(device: &Device, default: Option<&str>, remote: Option<Remote>) -> Result<Described, RefusalOwned> {
    let id = device.get_id().map_err(|error| refused("GetId", &error))?;
    let presence = match device.get_state().map_err(|error| refused("GetState", &error))? {
        DeviceState::Active => Presence::Active,
        DeviceState::Disabled => Presence::Disabled,
        DeviceState::NotPresent => Presence::NotPresent,
        DeviceState::Unplugged => Presence::Unplugged,
    };
    let properties = Properties::open(device.as_immdevice()).ok();
    let filter = properties
        .as_ref()
        .and_then(|p| p.text(&PKEY_FILTER_INSTANCE))
        .map(|path| devnode::filter_instance(&path).to_owned());
    let instance = properties.as_ref().and_then(|p| p.text(&PKEY_Device_InstanceId));
    let nodes = filter.as_deref().map(ancestors).unwrap_or_default();
    let usb = usb_device(&nodes);
    let driver = nodes
        .iter()
        .find_map(|node| driver(*node))
        .or_else(|| instance.as_deref().and_then(locate).and_then(parent).and_then(driver));
    let bluetooth = [filter.as_deref(), instance.as_deref()].into_iter().flatten().any(devnode::is_bluetooth)
        || nodes
            .iter()
            .filter_map(|node| node_text(*node, &DEVPKEY_Device_InstanceId))
            .any(|node| devnode::is_bluetooth(&node));
    let shared = if presence == Presence::Active {
        shared(device, bluetooth)
    } else {
        None
    };
    let endpoint = EndpointOwned {
        default: default == Some(id.as_str()),
        id,
        name: device.get_friendlyname().unwrap_or_default(),
        device: device.get_interface_friendlyname().unwrap_or_default(),
        usb,
        driver,
        presence,
        remote,
        modes: Some(ModesOwned { exclusive: true, shared }),
    };
    Ok(Described { endpoint, filter })
}

/// How the audio engine shares the endpoint: at its mix format; `None` when it does not tell one now.
fn shared(device: &Device, switches_profile: bool) -> Option<SharedOwned> {
    let mix = device.get_iaudioclient().and_then(|client| client.get_mixformat()).ok()?;
    Some(SharedOwned {
        engine: ENGINE.to_owned(),
        format: format(&mix)?,
        switches_profile,
    })
}

/// The other endpoints, capture and render, whose filter is `filter`.
pub(crate) fn same_filter(id: &str, filter: &str) -> Vec<Device> {
    let Ok(mut devices) = every(eAll) else { return Vec::new() };
    devices.retain(|device| {
        let path = Properties::open(device.as_immdevice()).ok().and_then(|p| p.text(&PKEY_FILTER_INSTANCE));
        path.is_some_and(|path| devnode::filter_instance(&path).eq_ignore_ascii_case(filter))
            && device.get_id().is_ok_and(|other| other != id)
    });
    devices
}

/// The USB device among `nodes`: the first that is a USB device's own node, else the first with USB ids, its port
/// unknown.
fn usb_device(nodes: &[u32]) -> Option<UsbDevice> {
    let instances: Vec<(u32, String)> = nodes
        .iter()
        .filter_map(|node| Some((*node, node_text(*node, &DEVPKEY_Device_InstanceId)?)))
        .collect();
    let own = instances.iter().find(|(_, instance)| devnode::is_usb_device(instance));
    if let Some((node, instance)) = own {
        let location = node_first(*node, &DEVPKEY_Device_LocationPaths);
        return devnode::usb_device(instance, location.as_deref());
    }
    instances.iter().find_map(|(_, instance)| devnode::usb_id(instance)).map(UsbDevice::new)
}

fn ancestors(instance: &str) -> Vec<u32> {
    let mut nodes = Vec::new();
    let mut node = locate(instance);
    while let Some(found) = node {
        nodes.push(found);
        if nodes.len() == ANCESTORS_MAX {
            break;
        }
        node = parent(found);
    }
    nodes
}

fn locate(instance: &str) -> Option<u32> {
    let wide = HSTRING::from(instance);
    let mut node = 0;
    // SAFETY: `node` is a valid out pointer and `wide` a NUL-terminated string that outlives the call.
    let result = unsafe { CM_Locate_DevNodeW(&raw mut node, &wide, CM_LOCATE_DEVNODE_NORMAL) };
    (result == CR_SUCCESS).then_some(node)
}

fn parent(node: u32) -> Option<u32> {
    let mut up = 0;
    // SAFETY: `up` is a valid out pointer; a node handle from the configuration manager.
    let result = unsafe { CM_Get_Parent(&raw mut up, node, 0) };
    (result == CR_SUCCESS).then_some(up)
}

fn driver(node: u32) -> Option<DriverOwned> {
    let version = node_text(node, &DEVPKEY_Device_DriverVersion)?;
    Some(DriverOwned {
        service: node_text(node, &DEVPKEY_Device_Service).unwrap_or_default(),
        description: node_text(node, &DEVPKEY_Device_DriverDesc).unwrap_or_default(),
        provider: node_text(node, &DEVPKEY_Device_DriverProvider).unwrap_or_default(),
        version,
    })
}

fn node_text(node: u32, key: &DEVPROPKEY) -> Option<String> {
    node_string(node, key, DEVPROP_TYPE_STRING)
}

/// The first string of a string list property, such as a node's location paths.
fn node_first(node: u32, key: &DEVPROPKEY) -> Option<String> {
    node_string(node, key, DEVPROP_TYPE_STRING_LIST)
}

/// A property of type `want`, up to its first NUL: a string, or a list's first.
fn node_string(node: u32, key: &DEVPROPKEY, want: DEVPROPTYPE) -> Option<String> {
    let mut buffer = [0u16; DEVNODE_TEXT_MAX];
    let mut kind = DEVPROPTYPE(0);
    let mut size = u32::try_from(size_of_val(&buffer)).expect("the buffer is a few hundred bytes");
    // SAFETY: the buffer pointer and `size` describe `buffer` exactly; the call writes at most `size` bytes.
    let result = unsafe { CM_Get_DevNode_PropertyW(node, key, &raw mut kind, Some(buffer.as_mut_ptr().cast()), &raw mut size, 0) };
    if result != CR_SUCCESS || kind != want {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let text = buffer.get(..units)?;
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    String::from_utf16(text.get(..end)?).ok()
}
