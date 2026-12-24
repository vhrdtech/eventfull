//! The rules on files, network, sockets and signals: Landlock.
//!
//! Every right this build knows is asked for, and the kernel drops those it does not have. So a program reaches only
//! what a rule names, and [Closes](super::open::Closes) says from the kernel's version what that leaves open.

use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, PathBeneath, PathFd, RestrictSelf, Ruleset, RulesetAttr, RulesetCreated,
    RulesetCreatedAttr, RulesetError, RulesetStatus, Scope, make_bitflags,
};

use super::{ConfineError, Confinement, gpu};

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

    let run = AccessFs::from_read(ABI::V1);
    for path in &confinement.read {
        rules = allow(rules, PathFd::new(path).map_err(ConfineError::Path)?, path, run)?;
    }
    for path in &confinement.write {
        rules = allow(rules, PathFd::new(path).map_err(ConfineError::Path)?, path, WRITE)?;
    }
    rules = allow_present(rules, LIBRARIES.iter().map(Path::new), run)?;
    rules = allow_present(rules, PLAIN_DEVICES.iter().map(Path::new), DEVICE)?;
    if confinement.network {
        rules = allow_present(rules, NETWORK_FILES.iter().map(Path::new), LIST)?;
    }
    if confinement.gpu {
        rules = allow_present(rules, gpu::nodes().iter().map(PathBuf::as_path), DEVICE)?;
        rules = allow_present(rules, gpu::cards().iter().map(PathBuf::as_path), LIST)?;
        rules = allow_present(rules, gpu::READ.iter().map(Path::new), LIST)?;
        rules = allow_present(rules, gpu::LISTED.iter().map(Path::new), NAMES)?;
    }
    for path in &confinement.devices {
        rules = allow(rules, PathFd::new(path).map_err(ConfineError::Path)?, path, DEVICE)?;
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

/// Allows `access` below each of `paths` that this system has. One that can't be opened stays closed.
fn allow_present<'p>(
    mut rules: RulesetCreated,
    paths: impl Iterator<Item = &'p Path>,
    access: BitFlags<AccessFs>,
) -> Result<RulesetCreated, ConfineError> {
    for path in paths {
        if let Ok(opened) = PathFd::new(path) {
            rules = allow(rules, opened, path, access)?;
        }
    }
    Ok(rules)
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
