//! What computing on the GPU needs: the nodes of the GPUs and the files their drivers read.
//!
//! Looked for at the start and by name, so what appears later stays closed. A PC without a GPU has none of them.

use std::path::{Path, PathBuf};

/// Where the kernel puts the nodes of devices.
const NODES: &str = "/dev";
/// Where it puts those of the cards.
const CARD_NODES: &str = "/dev/dri";
/// The cards as the kernel tells about them, each a link to its device.
const CARDS: &str = "/sys/class/drm";

/// The nodes of NVIDIA's driver besides one per GPU. Not `nvidia-modeset`, which sets the mode of a screen, nor
/// `nvidia-uvm-tools`, which watches other programs.
const NVIDIA: [&str; 2] = ["nvidiactl", "nvidia-uvm"];
/// The node of AMD's compute driver.
const AMD_COMPUTE: &str = "kfd";

/// Folders a driver lists to find the GPUs. Only the names in them: what they lead to has rules of its own.
pub(super) const LISTED: [&str; 5] = [CARD_NODES, CARDS, "/sys/class/kfd", "/sys/dev/char", "/sys/bus/pci/devices"];

/// What the drivers read: which of them there are, their settings and tables, and what the kernel tells about the PC's
/// processors, memory and drivers.
pub(super) const READ: [&str; 29] = [
    "/etc/vulkan",
    "/usr/share/vulkan",
    "/usr/local/share/vulkan",
    "/etc/OpenCL",
    "/etc/glvnd",
    "/usr/share/glvnd",
    "/etc/egl",
    "/usr/share/egl",
    "/etc/drirc",
    "/usr/share/drirc.d",
    "/usr/share/libdrm",
    "/usr/share/nvidia",
    "/etc/nvidia",
    "/opt/rocm",
    "/opt/amdgpu",
    "/opt/amdgpu-pro",
    "/run/opengl-driver",
    "/run/opengl-driver-32",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/proc/cpuinfo",
    "/proc/meminfo",
    "/proc/devices",
    "/proc/driver/nvidia",
    "/sys/devices/system/cpu",
    "/sys/devices/system/node",
    "/sys/devices/virtual/kfd",
    "/sys/module/amdgpu",
    "/sys/module/nvidia",
];

/// The nodes that compute. Never those of a card, `card0`, which set the mode of a screen.
pub(super) fn nodes() -> Vec<PathBuf> {
    let mut nodes = named(CARD_NODES, is_render_node);
    nodes.extend(named(NODES, |name| is_nvidia(name) || name == AMD_COMPUTE));
    nodes
}

/// The folders in which the kernel tells about the GPUs: their makers, models and sizes.
pub(super) fn cards() -> Vec<PathBuf> {
    let links = named(CARDS, is_render_node);
    links
        .iter()
        .filter_map(|link| link.join("device").canonicalize().ok())
        .map(|device| on_bus(&device))
        .collect()
}

/// The folder of `device`, or that of the PCI device it is a part of, as the GPU of a virtual PC is.
fn on_bus(device: &Path) -> PathBuf {
    device.ancestors().find(|folder| folder.join("config").is_file()).unwrap_or(device).to_owned()
}

/// What `folder` has with a name that `is` takes. Nothing where there is no such folder.
fn named(folder: &str, is: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_name().to_str().is_some_and(&is))
        .map(|entry| entry.path())
        .collect()
}

fn is_render_node(name: &str) -> bool {
    name.strip_prefix("renderD").is_some_and(is_number)
}

fn is_nvidia(name: &str) -> bool {
    NVIDIA.contains(&name) || name.strip_prefix("nvidia").is_some_and(is_number)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nodes_that_compute_are_opened() {
        for name in ["renderD128", "renderD9"] {
            assert!(is_render_node(name), "{name}");
        }
        for name in ["card0", "controlD64", "renderD", "renderD128x", "by-path"] {
            assert!(!is_render_node(name), "{name}");
        }
        for name in ["nvidia0", "nvidia12", "nvidiactl", "nvidia-uvm"] {
            assert!(is_nvidia(name), "{name}");
        }
        for name in ["nvidia", "nvidia-modeset", "nvidia-uvm-tools", "nvidia-caps", "nvidia0p1"] {
            assert!(!is_nvidia(name), "{name}");
        }
    }

    #[test]
    fn a_part_of_a_pci_device_leads_to_the_whole() {
        let bus = tempfile::tempdir().expect("a folder");
        let device = bus.path().join("0000:00:01.0");
        let part = device.join("virtio0");
        std::fs::create_dir_all(&part).expect("folders");
        assert_eq!(on_bus(&part), part, "no bus that is known");
        std::fs::write(device.join("config"), [0]).expect("a file");
        assert_eq!(on_bus(&part), device);
        assert_eq!(on_bus(&device), device);
    }
}
