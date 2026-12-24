//! The rules on files, network, sockets and signals: Landlock.
//!
//! Every right this build knows is asked for, and the kernel drops those it does not have. So a program reaches only
//! what a rule names, and [Closes](super::open::Closes) says from the kernel's version what that leaves open.

use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, PathBeneath, PathFd, RestrictSelf, Ruleset, RulesetAttr, RulesetCreated,
    RulesetCreatedAttr, RulesetError, RulesetStatus, Scope, make_bitflags,
};

use super::gpu::{self, Found};
use super::{ConfineError, Confinement};

/// The newest version whose rights are asked for.
const ABI_NEWEST: ABI = ABI::V10;

/// Where a program finds its loader and libraries. Those a system does not have are left out.
const LIBRARIES: [&str; 11] = [
    "/lib",
    "/lib32",
    "/lib64",
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/usr/local/lib",
    "/nix/store",
    "/gnu/store",
    "/etc/ld.so.cache",
    "/etc/ld.so.preload",
];

/// Devices with nothing behind them: programs use them to throw output away and to draw random numbers.
const PLAIN_DEVICES: [&str; 5] = ["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom"];

/// What looking up a name and checking a certificate read.
const NETWORK_FILES: [&str; 12] = [
    "/etc/resolv.conf",
    "/run/systemd/resolve",
    "/etc/hosts",
    "/etc/host.conf",
    "/etc/nsswitch.conf",
    "/etc/gai.conf",
    "/etc/services",
    "/etc/ssl",
    "/etc/pki",
    "/etc/ca-certificates",
    "/usr/share/ca-certificates",
    "/usr/share/pki",
];

/// What a program does with a folder it writes in. It runs nothing from there, and removes and renames nothing: a file
/// that is removed and still open takes room that nobody finds. It gives room back by cutting the file. Symbolic
/// links and pipes are not made either, as the host reads this folder.
const WRITE: BitFlags<AccessFs> = make_bitflags!(AccessFs::{ReadFile | ReadDir | WriteFile | Truncate | MakeReg | MakeDir});
const DEVICE: BitFlags<AccessFs> = make_bitflags!(AccessFs::{ReadFile | ReadDir | WriteFile | IoctlDev});
const NAMES: BitFlags<AccessFs> = make_bitflags!(AccessFs::{ReadDir});
const LIST: BitFlags<AccessFs> = make_bitflags!(AccessFs::{ReadFile | ReadDir});

/// The kernel's version of Landlock, as far as this build knows it.
pub(super) fn abi() -> ABI {
    // with no flag set and the privileges left alone this only asks: nothing is restricted
    RestrictSelf::default()
        .no_new_privs(false)
        .apply()
        .map_or(ABI::Unsupported, |status| ABI::from(status.landlock))
}

/// What a program may do with a file or folder and all below it.
struct Rule {
    path: PathBuf,
    access: BitFlags<AccessFs>,
    /// Whether the confinement names it, so that it must be there. What a system may lack stays closed where it does.
    asked_for: bool,
}

impl Rule {
    fn asked_for(path: &Path, access: BitFlags<AccessFs>) -> Self {
        Self { path: path.to_owned(), access, asked_for: true }
    }

    fn if_there(path: impl Into<PathBuf>, access: BitFlags<AccessFs>) -> Self {
        Self { path: path.into(), access, asked_for: false }
    }
}

/// The files and folders that `confinement` leaves open. The GPUs are looked for below `root`, the root of the system.
fn opened(confinement: &Confinement, root: &Path) -> Vec<Rule> {
    let run = AccessFs::from_read(ABI::V1);
    let mut rules: Vec<Rule> = confinement.read.iter().map(|path| Rule::asked_for(path, run)).collect();
    rules.extend(confinement.write.iter().map(|path| Rule::asked_for(path, WRITE)));
    rules.extend(LIBRARIES.map(|path| Rule::if_there(path, run)));
    rules.extend(PLAIN_DEVICES.map(|path| Rule::if_there(path, DEVICE)));
    if confinement.network {
        rules.extend(NETWORK_FILES.map(|path| Rule::if_there(path, LIST)));
    }
    if confinement.gpu {
        let found = Found::below(root);
        rules.extend(found.nodes.into_iter().map(|path| Rule::if_there(path, DEVICE)));
        rules.extend(found.files.into_iter().map(|path| Rule::if_there(path, LIST)));
        rules.extend(found.names.into_iter().map(|path| Rule::if_there(path, NAMES)));
        rules.extend(gpu::READ.map(|path| Rule::if_there(path, LIST)));
        rules.extend(gpu::LISTED.map(|path| Rule::if_there(path, NAMES)));
    }
    rules.extend(confinement.devices.iter().map(|path| Rule::asked_for(path, DEVICE)));
    rules
}

/// The rules that leave what `confinement` names. Nothing is restricted yet: making them takes memory and opens files.
pub(super) fn rules(confinement: &Confinement) -> Result<RulesetCreated, ConfineError> {
    let mut rules = Ruleset::default()
        .handle_access(AccessFs::from_all(ABI_NEWEST))
        .and_then(|rules| rules.scope(Scope::from_all(ABI_NEWEST)))
        .map_err(ConfineError::Landlock)?;
    if !confinement.network {
        rules = rules.handle_access(AccessNet::from_all(ABI_NEWEST)).map_err(ConfineError::Landlock)?;
    }
    let mut rules = rules.create().map_err(ConfineError::Landlock)?;

    for Rule { path, access, asked_for } in opened(confinement, Path::new("/")) {
        match PathFd::new(&path) {
            Ok(opened) => rules = allow(rules, opened, &path, access)?,
            Err(cause) if asked_for => return Err(ConfineError::Path(cause)),
            Err(_) => {}
        }
    }
    Ok(rules)
}

/// Restricts this thread, and what it starts from now on, to `rules`. Gives the version that holds.
pub(super) fn enforce(rules: RulesetCreated) -> Result<ABI, ConfineError> {
    let status = rules.restrict_self().map_err(ConfineError::Landlock)?;
    Ok(match status.ruleset {
        RulesetStatus::NotEnforced => ABI::Unsupported,
        RulesetStatus::FullyEnforced | RulesetStatus::PartiallyEnforced => ABI::from(status.landlock),
    })
}

/// Allows `access` below `opened`, which is the file or folder `path`.
fn allow(rules: RulesetCreated, opened: PathFd, path: &Path, access: BitFlags<AccessFs>) -> Result<RulesetCreated, ConfineError> {
    // a rule on a file takes only the rights a file has
    let access = if path.is_dir() {
        access
    } else {
        access & AccessFs::from_file(ABI_NEWEST)
    };
    let allowed: Result<RulesetCreated, RulesetError> = rules.add_rule(PathBeneath::new(opened, access));
    allowed.map_err(ConfineError::Landlock)
}

#[cfg(test)]
mod tests {
    use std::fs::{create_dir_all, write};
    use std::os::unix::fs::symlink;

    use super::*;

    fn confinement(gpu: bool) -> Confinement {
        Confinement {
            memory: None,
            read: vec!["/module".into()],
            write: Vec::new(),
            written: None,
            network: false,
            gpu,
            devices: Vec::new(),
        }
    }

    /// What `rules` allow with `path`: the rules on it and on every folder above it add up, as in the kernel.
    fn access(rules: &[Rule], path: &Path) -> BitFlags<AccessFs> {
        let above = rules.iter().filter(|rule| path.starts_with(&rule.path));
        above.fold(BitFlags::empty(), |all, rule| all | rule.access)
    }

    /// A system with one GPU that has a node to compute, a card and a screen on it.
    struct Pc {
        _folder: tempfile::TempDir,
        root: PathBuf,
        device: PathBuf,
    }

    impl Pc {
        fn new() -> Self {
            let folder = tempfile::tempdir().expect("a folder");
            let root = folder.path().canonicalize().expect("its real path");
            let device = root.join("sys/devices/pci0000:00/0000:01:00.0");
            for file in [
                "vendor",
                "config",
                "uevent",
                "unique_id",
                "drm/renderD128/uevent",
                "drm/card0/card0-DP-1/edid",
            ] {
                put(&device.join(file));
            }
            for node in ["dri/renderD128", "dri/card0", "nvidia0", "nvidia-modeset"] {
                put(&root.join("dev").join(node));
            }
            symlink(&device, device.join("drm/renderD128/device")).expect("a link");
            let cards = root.join("sys/class/drm");
            create_dir_all(&cards).expect("a folder");
            for card in ["renderD128", "card0"] {
                symlink(device.join("drm").join(card), cards.join(card)).expect("a link");
            }
            Self { _folder: folder, root, device }
        }
    }

    fn put(file: &Path) {
        create_dir_all(file.parent().expect("a folder above")).expect("folders");
        write(file, [0]).expect("a file");
    }

    #[test]
    fn the_nodes_that_compute_are_open_only_with_the_grant() {
        let pc = Pc::new();
        let without = opened(&confinement(false), &pc.root);
        let with = opened(&confinement(true), &pc.root);
        for node in ["dev/dri/renderD128", "dev/nvidia0"] {
            let node = pc.root.join(node);
            assert_eq!(access(&without, &node), BitFlags::empty(), "{}", node.display());
            assert_eq!(access(&with, &node), DEVICE, "{}", node.display());
        }
        for node in ["dev/dri/card0", "dev/nvidia-modeset"] {
            assert_eq!(access(&with, &pc.root.join(node)), BitFlags::empty(), "{node}");
        }
        for path in ["/proc/cpuinfo", "/dev/dri"] {
            assert_eq!(access(&without, Path::new(path)), BitFlags::empty(), "{path}");
            assert_ne!(access(&with, Path::new(path)), BitFlags::empty(), "{path}");
        }
    }

    #[test]
    fn of_a_gpu_the_files_drivers_read_are_open_and_no_screen() {
        let pc = Pc::new();
        let without = opened(&confinement(false), &pc.root);
        let with = opened(&confinement(true), &pc.root);
        for file in ["vendor", "config", "uevent", "drm/renderD128/uevent"] {
            let file = pc.device.join(file);
            assert_eq!(access(&without, &file), BitFlags::empty(), "{}", file.display());
            assert!(access(&with, &file).contains(AccessFs::ReadFile), "{}", file.display());
        }
        assert!(access(&with, &pc.device.join("drm")).contains(AccessFs::ReadDir));
        for file in ["drm/card0/card0-DP-1/edid", "unique_id"] {
            assert!(!access(&with, &pc.device.join(file)).contains(AccessFs::ReadFile), "{file}");
        }
    }
}
