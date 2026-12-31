//! The cameras of the PC, from sysfs, udev's notes and `/proc`: no device is opened.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use eventfull_camera_in::{Access, CameraOwned, DriverOwned, HolderOwned, ListedOwned, UsbDevice};
use exact_units::units::Item;
use exact_units::{Bytes, Count};

/// Most video devices looked at.
const DEVICES_MAX: Count<Item, u32> = Count::new(256);

/// Most open files looked at of all programs together, for who has a camera open.
const OPEN_FILES_MAX: Count<Item, u32> = Count::new(1_000_000);

/// Most bytes read of a file udev keeps of a device.
const UDEV_MAX: Bytes<u64> = Bytes::new(64 << 10);

/// Where the PC's files are: its own, or copies under another folder in tests.
#[derive(Debug, Clone)]
pub struct Roots {
    /// `/sys`.
    pub sys: PathBuf,
    /// `/run/udev/data`.
    pub udev: PathBuf,
    /// `/dev`.
    pub dev: PathBuf,
    /// `/proc`.
    pub proc: PathBuf,
}

impl Default for Roots {
    fn default() -> Self {
        Self {
            sys: "/sys".into(),
            udev: "/run/udev/data".into(),
            dev: "/dev".into(),
            proc: "/proc".into(),
        }
    }
}

/// A camera of the PC and the device file that gives its frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The camera.
    pub camera: CameraOwned,
    /// Its device file.
    pub node: PathBuf,
    /// The numbers of the device file, so another one under the same name is told apart.
    pub numbers: [u32; 2],
}

/// Every camera, by its id.
pub fn cameras(roots: &Roots) -> Vec<Found> {
    let Ok(entries) = fs::read_dir(roots.sys.join("class/video4linux")) else {
        // a kernel without a camera's driver has no such folder
        return Vec::new();
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    let mut names: Vec<String> = names.filter(|name| is_node(name)).take(DEVICES_MAX.get() as usize).collect();
    names.sort_unstable();
    let mut found: Vec<(Found, String)> = names.iter().filter_map(|name| camera(roots, name)).collect();
    // cameras of one maker may share a serial: then the port tells them apart
    let mut count = BTreeMap::new();
    for (found, _) in &found {
        *count.entry(found.camera.id.clone()).or_insert(0) += 1;
    }
    for (found, place) in &mut found {
        if count.get(&found.camera.id).is_some_and(|count| *count > 1) {
            found.camera.id = format!("{}@{place}", found.camera.id);
        }
    }
    let mut found: Vec<Found> = found.into_iter().map(|(found, _)| found).collect();
    found.sort_by(|a, b| a.camera.id.cmp(&b.camera.id));
    found
}

/// Whether `name` is one of a video device's file: `video0`.
fn is_node(name: &str) -> bool {
    name.strip_prefix("video")
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The camera whose device file is `name`, with its place; `None` for a device that gives no pictures.
fn camera(roots: &Roots, name: &str) -> Option<(Found, String)> {
    let class = roots.sys.join("class/video4linux").join(name);
    let attribute = |name: &str| eventfull_sysfs::text(&class.join(name), eventfull_sysfs::ATTRIBUTE_MAX);
    let numbers = attribute("dev")?;
    let (major, minor) = numbers.trim().split_once(':')?;
    let numbers = [major.parse().ok()?, minor.parse().ok()?];
    let index: u32 = attribute("index").and_then(|index| index.trim().parse().ok()).unwrap_or(0);
    // udev noted what the device can do when it was plugged in; without that, a camera's first device is its pictures
    let noted = eventfull_sysfs::text(&roots.udev.join(format!("c{}:{}", numbers[0], numbers[1])), UDEV_MAX);
    let can = noted
        .as_deref()
        .and_then(|noted| noted.lines().find_map(|line| line.strip_prefix("E:ID_V4L_CAPABILITIES=")));
    if !can.map_or(index == 0, |can| can.split(':').any(|can| can == "capture")) {
        return None;
    }
    let device = fs::canonicalize(class.join("device")).ok();
    let usb = device.as_deref().and_then(eventfull_sysfs::usb);
    let bus = device
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let place = if bus.is_empty() { name.to_owned() } else { bus.clone() };
    let camera = CameraOwned {
        id: id(usb.as_ref(), &place, index),
        name: attribute("name")
            .map(|name| name.trim().chars().filter(|c| !c.is_control()).collect())
            .unwrap_or_default(),
        usb,
        driver: device
            .as_deref()
            .and_then(eventfull_sysfs::module)
            .map(|name| DriverOwned { name, version: String::new() }),
        bus,
    };
    Some((Found { camera, node: roots.dev.join(name), numbers }, place))
}

/// The id of a camera: of a USB one its maker, product and serial, or its port when it has none; `index` tells apart the
/// pictures of a device that has several.
fn id(usb: Option<&UsbDevice>, place: &str, index: u32) -> String {
    let Some(usb) = usb else {
        return format!("v4l2:{place}:{index}");
    };
    let serial = usb.serial.as_ref().map(|serial| serial.as_str().to_owned());
    format!("v4l2:usb:{}:{}:{index}", usb.id, serial.unwrap_or_else(|| format!("@{place}")))
}

/// The programs with one of `nodes` open, by the file; those of other users are not seen without rights to them.
pub fn holders(roots: &Roots, nodes: &[PathBuf]) -> BTreeMap<PathBuf, Vec<HolderOwned>> {
    let mut found: BTreeMap<PathBuf, Vec<HolderOwned>> = BTreeMap::new();
    let mut left = OPEN_FILES_MAX.get();
    for entry in fs::read_dir(&roots.proc).into_iter().flatten().flatten() {
        let Some(process) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        for open in fs::read_dir(entry.path().join("fd")).into_iter().flatten().flatten() {
            left = left.saturating_sub(1);
            if left == 0 {
                return found;
            }
            let Some(node) = fs::read_link(open.path()).ok().filter(|open| nodes.contains(open)) else {
                continue;
            };
            let holders = found.entry(node).or_default();
            if holders.iter().all(|holder| holder.process != process) {
                let name = eventfull_sysfs::text(&entry.path().join("comm"), eventfull_sysfs::ATTRIBUTE_MAX);
                holders.push(HolderOwned {
                    process,
                    name: name.map(|name| name.trim().to_owned()).unwrap_or_default(),
                });
            }
        }
    }
    found
}

/// Every camera with who has it open; `access` tells whether this user may open a device file.
pub fn listed(roots: &Roots, access: impl Fn(&Path) -> Access) -> Vec<ListedOwned> {
    let cameras = cameras(roots);
    let nodes: Vec<PathBuf> = cameras.iter().map(|found| found.node.clone()).collect();
    let mut holders = if nodes.is_empty() {
        BTreeMap::new()
    } else {
        holders(roots, &nodes)
    };
    let listed = |found: Found| ListedOwned {
        access: access(&found.node),
        holders: holders.remove(&found.node).unwrap_or_default(),
        camera: found.camera,
    };
    cameras.into_iter().map(listed).collect()
}
