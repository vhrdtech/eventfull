//! The system calls a confined program is refused: what Landlock has no rule for.
//!
//! The filter names what is refused, not what is allowed. A module is any program with any runtime, and a list of all
//! it may need would break it with the next C library. What a list of refusals would miss is closed by number: a call
//! newer than this build knows does not exist for the program, and neither do the x32 numbers, which begin far above.
//! Calls of another architecture, such as 32-bit x86, end it.
//!
//! A filter sees numbers, never what a pointer leads to. So a call is refused as a whole where the path or address in it
//! would decide: sockets by their family, and changes to a file by its path.
//!
//! Every call of both processors was read for the list. What is left does one of these:
//!
//! - It works on a file, pipe or socket the program has open already, or on its own memory, threads, timers and signals.
//! - It opens, makes or cuts a file by its path, or sends a signal: Landlock checks those.
//! - It only tells something: the time, the program's own numbers, the details of a file by its path.
//! - It restricts the program further: more filters and more rules.

use std::collections::BTreeMap;

use seccompiler::SeccompCmpArgLen::{Dword, Qword};
use seccompiler::SeccompCmpOp::{Eq, MaskedEq, Ne};
use seccompiler::{
    BackendError, BpfProgram, SeccompAction, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule, TargetArch, apply_filter,
    sock_filter,
};

use super::limits::Next;
use super::{ConfineError, Confinement};

#[cfg(target_arch = "x86_64")]
const ARCH: TargetArch = TargetArch::x86_64;
#[cfg(target_arch = "aarch64")]
const ARCH: TargetArch = TargetArch::aarch64;

/// The newest system call this build knows, `rseq_slice_yield`. Raise it only after reading what the new ones reach.
const CALL_NEWEST: u32 = 471;

// numbers the libc crate does not name; calls this new have the same one on every architecture
const FCHMODAT2: i64 = 452;
const STATMOUNT: i64 = 457;
const LISTMOUNT: i64 = 458;
const LSM_SET_SELF_ATTR: i64 = 460;
const SETXATTRAT: i64 = 463;
const GETXATTRAT: i64 = 464;
const LISTXATTRAT: i64 = 465;
const REMOVEXATTRAT: i64 = 466;
const OPEN_TREE_ATTR: i64 = 467;
const FILE_GETATTR: i64 = 468;
const FILE_SETATTR: i64 = 469;
const LISTNS: i64 = 470;

/// Refused whatever they are given.
const REFUSED: &[i64] = &[
    // a ring makes other calls, sockets among them, past any filter. The older kind only reads and writes, but the
    // kernel keeps its requests outside the memory limit
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_io_setup,
    // the host ends a module by its process group, so nothing leaves it
    libc::SYS_setsid,
    libc::SYS_setpgid,
    // a change to a file by its path: Landlock checks none of them. fchmod stays: it needs the file opened, which
    // Landlock does check, and copying a file uses it
    libc::SYS_fchmodat,
    FCHMODAT2,
    libc::SYS_fchown,
    libc::SYS_fchownat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_fsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    libc::SYS_fremovexattr,
    SETXATTRAT,
    REMOVEXATTRAT,
    FILE_SETATTR,
    // what is noted with a file, such as where it was downloaded from, by its path
    libc::SYS_getxattr,
    libc::SYS_lgetxattr,
    libc::SYS_listxattr,
    libc::SYS_llistxattr,
    GETXATTRAT,
    LISTXATTRAT,
    FILE_GETATTR,
    // a file by its number instead of its path, which no rule on folders sees
    libc::SYS_name_to_handle_at,
    libc::SYS_open_by_handle_at,
    // the person's other programs: their memory, their open files, and all they do. Landlock closes most of it too
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_process_madvise,
    libc::SYS_process_mrelease,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_kcmp,
    libc::SYS_get_robust_list,
    // what the whole PC does, programs run inside the kernel, and faults of memory answered by the program: the usual
    // ways into the kernel, which no module needs
    libc::SYS_perf_event_open,
    libc::SYS_bpf,
    libc::SYS_userfaultfd,
    libc::SYS_vmsplice,
    // to be called by other programs and PCs: no module needs it
    libc::SYS_listen,
    // names of files that come and go in any folder
    libc::SYS_inotify_add_watch,
    libc::SYS_fanotify_init,
    libc::SYS_fanotify_mark,
    // memory no program can be asked about
    libc::SYS_memfd_secret,
    // memory, queues and semaphores of the person's other programs, found by number or name
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_shmctl,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_msgrcv,
    libc::SYS_msgctl,
    libc::SYS_semget,
    libc::SYS_semop,
    libc::SYS_semtimedop,
    libc::SYS_semctl,
    libc::SYS_mq_open,
    libc::SYS_mq_unlink,
    // the secrets the kernel keeps for the person
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    // what the kernel wrote to its log
    libc::SYS_syslog,
    // a namespace of its own, where it would be root, and the list of those there are
    libc::SYS_unshare,
    libc::SYS_setns,
    LISTNS,
    // who it is. No module gains by a change, and an app that runs as root must not hand that on
    libc::SYS_setuid,
    libc::SYS_setgid,
    libc::SYS_setreuid,
    libc::SYS_setregid,
    libc::SYS_setresuid,
    libc::SYS_setresgid,
    libc::SYS_setfsuid,
    libc::SYS_setfsgid,
    libc::SYS_setgroups,
    libc::SYS_capset,
    LSM_SET_SELF_ATTR,
    // which folders are where, and the names of all mounts. The system asks for root, which an app may be
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_mount_setattr,
    libc::SYS_move_mount,
    libc::SYS_open_tree,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    OPEN_TREE_ATTR,
    STATMOUNT,
    LISTMOUNT,
    // the PC itself, for root too: its kernel, clock, name, swap, disk quotas, accounts and terminals
    libc::SYS_reboot,
    libc::SYS_kexec_load,
    libc::SYS_kexec_file_load,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_settimeofday,
    libc::SYS_clock_settime,
    libc::SYS_clock_adjtime,
    libc::SYS_adjtimex,
    libc::SYS_sethostname,
    libc::SYS_setdomainname,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_quotactl,
    libc::SYS_quotactl_fd,
    libc::SYS_acct,
    libc::SYS_vhangup,
    libc::SYS_nfsservctl,
];

/// The older calls that newer architectures never had: other forms of those in [REFUSED], and of starting a process.
#[cfg(target_arch = "x86_64")]
const REFUSED_OLD: &[i64] = &[
    libc::SYS_fork,
    libc::SYS_vfork,
    libc::SYS_chmod,
    libc::SYS_chown,
    libc::SYS_lchown,
    libc::SYS_utime,
    libc::SYS_utimes,
    libc::SYS_futimesat,
    // ports and segments of the processor's and the kernel's early days
    libc::SYS_iopl,
    libc::SYS_ioperm,
    libc::SYS_modify_ldt,
    libc::SYS_uselib,
    libc::SYS__sysctl,
];
#[cfg(target_arch = "aarch64")]
const REFUSED_OLD: &[i64] = &[];

/// Becoming another program. Refused only to a process that stays what it is: the relay needs it to become the module,
/// and a filter can't tell that first time from a later one.
const BECOMING: &[i64] = &[libc::SYS_execve, libc::SYS_execveat];

/// Memory as a file, which the memory limit does not count. A GPU's driver shares such memory with the GPU.
///
/// With the GPU a module can write a program into such a file and become it: Landlock has no rule for files without a
/// folder, and [BECOMING] stays open to a module. That program is confined as the module was, so it gains nothing.
const MEMORY_FILE: &[i64] = &[libc::SYS_memfd_create];

/// The groups of requests to file systems, by the letter in their second byte: those all share, ext4's, btrfs's, F2FS's
/// and bcachefs's. They take room no size tells, make volumes, and write what is not seen yet. Landlock checks requests
/// to devices only.
const FILE_SYSTEM_REQUESTS: [u64; 5] = [0x58, 0x66, 0x94, 0xf5, 0xbc];
/// The byte of a request that says its group.
const REQUEST_GROUP_MASK: u64 = 0xff00;

/// The flag of a file without a name. The constant of libc has the flag of a folder in it too.
const NAMELESS: u64 = (libc::O_TMPFILE & !libc::O_DIRECTORY) as u64;

/// That a number given to `setpriority` is a process.
const PRIORITY_OF_PROCESS: u64 = 0;
/// The same for `ioprio_set`.
const DISK_PRIORITY_OF_PROCESS: u64 = 1;

/// What `personality` is given to only ask.
const PERSONALITY_ASKED: u64 = 0xffff_ffff;

/// The bits of a socket's type that say what it is; the others are flags.
const SOCKET_TYPE_MASK: u64 = 0xf;

/// The filters, made before the memory is limited: making them takes some.
pub(super) struct Filters {
    unknown: BpfProgram,
    refused: BpfProgram,
}

impl Filters {
    /// With the network, sockets of TCP and UDP stay. With the GPU, memory as a file does.
    pub(super) fn new(confinement: &Confinement, next: Next) -> Result<Self, ConfineError> {
        let refused = refused(confinement, next).map_err(|cause| ConfineError::Calls(cause.into()))?;
        Ok(Self { unknown: unknown(), refused })
    }

    /// Refuses these calls to this thread and what it becomes, for good.
    pub(super) fn apply(&self) -> Result<(), ConfineError> {
        apply_filter(&self.unknown).map_err(ConfineError::Calls)?;
        apply_filter(&self.refused).map_err(ConfineError::Calls)
    }
}

/// The filter that makes calls look absent: those newer than this build knows, with the x32 numbers, `clone3` and
/// `openat2`. These two hide what they start or open behind a pointer, and a program that does not find them uses `clone`
/// and `openat`.
fn unknown() -> BpfProgram {
    let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    let equal = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    let greater = libc::BPF_JMP | libc::BPF_JGT | libc::BPF_K;
    let answer = libc::BPF_RET | libc::BPF_K;
    let absent = u32::from(SeccompAction::Errno(libc::ENOSYS as u32));
    // the call's number is the first word a filter can load
    vec![
        step(load, 0, 0, 0),
        step(equal, libc::SYS_clone3 as u32, 3, 0),
        step(equal, libc::SYS_openat2 as u32, 2, 0),
        step(greater, CALL_NEWEST, 1, 0),
        step(answer, u32::from(SeccompAction::Allow), 0, 0),
        step(answer, absent, 0, 0),
    ]
}

/// One step of a filter: `yes` and `no` are the steps to skip after a comparison.
fn step(code: u32, value: u32, yes: u8, no: u8) -> sock_filter {
    sock_filter { code: code as u16, jt: yes, jf: no, k: value }
}

/// The filter that refuses with "not permitted".
fn refused(confinement: &Confinement, next: Next) -> Result<BpfProgram, BackendError> {
    // no condition: refused whatever the arguments are
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = REFUSED.iter().chain(REFUSED_OLD).map(|call| (*call, Vec::new())).collect();
    if next == Next::Stays {
        rules.extend(BECOMING.iter().map(|call| (*call, Vec::new())));
    }
    if !confinement.gpu {
        rules.extend(MEMORY_FILE.iter().map(|call| (*call, Vec::new())));
    }
    // the signal that ends this process with the app, set before the filter
    rules.insert(libc::SYS_prctl, vec![rule([(0, Eq, libc::PR_SET_PDEATHSIG as u64)])?]);
    rules.insert(libc::SYS_socket, if confinement.network { not_tcp_or_udp()? } else { Vec::new() });
    rules.insert(libc::SYS_socketpair, not_a_connected_pair()?);
    // a thread is started by the same call as a process
    let thread = libc::CLONE_THREAD as u64;
    rules.insert(libc::SYS_clone, vec![rule([(0, MaskedEq(thread), 0)])?]);
    // the times of an open file may be set, those of a path not: an open file comes without a path
    rules.insert(libc::SYS_utimensat, vec![SeccompRule::new(vec![SeccompCondition::new(1, Qword, Ne, 0)?])?]);
    rules.insert(libc::SYS_ioctl, requests()?);
    // a file without a name, which the host would not count
    #[cfg(target_arch = "x86_64")]
    rules.insert(libc::SYS_open, vec![rule([(1, MaskedEq(NAMELESS), NAMELESS)])?]);
    rules.insert(libc::SYS_openat, vec![rule([(2, MaskedEq(NAMELESS), NAMELESS)])?]);
    // room taken without a change of the size, past the limit on it. Giving room back asks for that too, with one more flag
    let (keeps, gives) = (libc::FALLOC_FL_KEEP_SIZE as u64, libc::FALLOC_FL_PUNCH_HOLE as u64);
    rules.insert(libc::SYS_fallocate, vec![rule([(1, MaskedEq(keeps | gives), keeps)])?]);
    // it may run with less protection of its own memory
    rules.insert(libc::SYS_personality, vec![rule([(0, Ne, PERSONALITY_ASKED)])?]);
    rules.extend(other_processes()?);
    let filter = SeccompFilter::new(rules, SeccompAction::Allow, SeccompAction::Errno(libc::EPERM as u32), ARCH)?;
    filter.try_into()
}

/// Requests to a terminal or a file system. Text typed into the terminal the app was started from would be run by its
/// shell.
fn requests() -> Result<Vec<SeccompRule>, BackendError> {
    let mut refused = vec![rule([(1, Eq, libc::TIOCSTI)])?, rule([(1, Eq, libc::TIOCLINUX)])?];
    for group in FILE_SYSTEM_REQUESTS {
        refused.push(rule([(1, MaskedEq(REQUEST_GROUP_MASK), group << 8)])?);
    }
    Ok(refused)
}

/// Calls that take the number of a process, where 0 is the caller: its limits, its share of the processors and disks, and
/// where its memory is. A limit of no processor time would end another process. The number of a thread of its own is
/// refused too, as the filter can't tell it from others: the thread itself may still ask for 0.
fn other_processes() -> Result<Vec<(i64, Vec<SeccompRule>)>, BackendError> {
    let by_first = [
        libc::SYS_prlimit64,
        libc::SYS_sched_setaffinity,
        libc::SYS_sched_setattr,
        libc::SYS_sched_setparam,
        libc::SYS_sched_setscheduler,
        libc::SYS_migrate_pages,
        libc::SYS_move_pages,
    ];
    let mut refused = Vec::new();
    for call in by_first {
        refused.push((call, vec![rule([(0, Ne, 0)])?]));
    }
    // these say first what the number means: a process, a group or a person
    for (call, process) in [
        (libc::SYS_setpriority, PRIORITY_OF_PROCESS),
        (libc::SYS_ioprio_set, DISK_PRIORITY_OF_PROCESS),
    ] {
        refused.push((call, vec![rule([(0, Ne, process)])?, rule([(1, Ne, 0)])?]));
    }
    Ok(refused)
}

/// Every socket but those of TCP and UDP: local ones, and protocols that Landlock's rules on TCP don't see, such as
/// Multipath TCP.
fn not_tcp_or_udp() -> Result<Vec<SeccompRule>, BackendError> {
    let mut refused = vec![
        rule([(0, Ne, libc::AF_INET as u64), (0, Ne, libc::AF_INET6 as u64)])?,
        rule([(2, Ne, 0), (2, Ne, libc::IPPROTO_TCP as u64), (2, Ne, libc::IPPROTO_UDP as u64)])?,
    ];
    refused.extend(types_but([libc::SOCK_STREAM, libc::SOCK_DGRAM])?);
    Ok(refused)
}

/// Every pair of sockets but local ones that stay connected to each other. One of a datagram pair can still send to any
/// local socket by its path.
fn not_a_connected_pair() -> Result<Vec<SeccompRule>, BackendError> {
    let mut refused = vec![rule([(0, Ne, libc::AF_UNIX as u64)])?];
    refused.extend(types_but([libc::SOCK_STREAM, libc::SOCK_SEQPACKET])?);
    Ok(refused)
}

/// A rule for each type of socket that is not `kept`.
fn types_but(kept: [i32; 2]) -> Result<Vec<SeccompRule>, BackendError> {
    let kept = kept.map(|kind| kind as u64);
    (0..=SOCKET_TYPE_MASK)
        .filter(|kind| !kept.contains(kind))
        .map(|kind| rule([(1, MaskedEq(SOCKET_TYPE_MASK), kind)]))
        .collect()
}

/// A rule that holds when all of these do: the argument by its place, how it compares, and with what. The kernel reads
/// these arguments as 32 bits, so the filter does too.
fn rule<const N: usize>(conditions: [(u8, SeccompCmpOp, u64); N]) -> Result<SeccompRule, BackendError> {
    let conditions: Result<Vec<_>, _> = conditions
        .into_iter()
        .map(|(place, compare, value)| SeccompCondition::new(place, Dword, compare, value))
        .collect();
    SeccompRule::new(conditions?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOW: u32 = 0x7fff_0000;
    const REFUSE: u32 = 0x0005_0000 | libc::EPERM as u32;
    const ABSENT: u32 = 0x0005_0000 | libc::ENOSYS as u32;
    const KILL: u32 = 0x8000_0000;
    #[cfg(target_arch = "x86_64")]
    const HERE: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const HERE: u32 = 0xc000_00b7;
    const I386: u32 = 0x4000_0003;
    /// Added to a call's number by a program of the x32 kind.
    const X32: i64 = 0x4000_0000;

    /// What `program` answers to a call, run as the kernel does.
    fn answer(program: &[sock_filter], arch: u32, call: i64, args: &[u64]) -> u32 {
        let mut words = vec![call as u32, arch, 0, 0];
        for place in 0..6 {
            let arg = args.get(place).copied().unwrap_or(0);
            words.extend([arg as u32, (arg >> 32) as u32]);
        }
        let (mut at, mut held) = (0_usize, 0_u32);
        loop {
            let step = program.get(at).expect("a filter ends with an answer");
            at += 1;
            let skip = |holds: bool| usize::from(if holds { step.jt } else { step.jf });
            match step.code {
                0x20 => held = *words.get(step.k as usize / 4).expect("a word of the call"),
                0x54 => held &= step.k,
                0x05 => at += step.k as usize,
                0x15 => at += skip(held == step.k),
                0x25 => at += skip(held > step.k),
                0x35 => at += skip(held >= step.k),
                0x06 => return step.k,
                code => panic!("an unknown step {code:#x}"),
            }
        }
    }

    fn confinement(network: bool) -> Confinement {
        Confinement {
            memory: None,
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            network,
            gpu: false,
            devices: Vec::new(),
        }
    }

    /// The answer of both filters: the kernel takes the strictest.
    fn asked_of(confinement: &Confinement, call: i64, args: &[u64]) -> u32 {
        let refused = answer(&refused(confinement, Next::Becomes).expect("a filter"), HERE, call, args);
        let unknown = answer(&unknown(), HERE, call, args);
        refused.min(unknown)
    }

    fn asked(network: bool, call: i64, args: &[u64]) -> u32 {
        asked_of(&confinement(network), call, args)
    }

    #[test]
    fn every_call_of_the_list_is_refused_with_and_without_network() {
        for call in REFUSED.iter().chain(REFUSED_OLD).chain(MEMORY_FILE) {
            for network in [false, true] {
                assert_eq!(asked(network, *call, &[1, 2, 3]), REFUSE, "{call}");
            }
        }
    }

    #[test]
    fn other_programs_and_what_is_noted_with_a_file_are_not_reached() {
        let programs = [
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_pidfd_getfd,
            libc::SYS_perf_event_open,
            libc::SYS_bpf,
            libc::SYS_userfaultfd,
        ];
        let notes = [
            libc::SYS_getxattr,
            libc::SYS_lgetxattr,
            libc::SYS_listxattr,
            libc::SYS_llistxattr,
            464,
            465,
        ];
        for call in programs.into_iter().chain(notes) {
            assert_eq!(asked(true, call, &[1, 2, 3]), REFUSE, "{call}");
        }
        // by an open file, which Landlock let it open
        assert_eq!(asked(false, libc::SYS_fgetxattr, &[3]), ALLOW);
    }

    #[test]
    fn the_signal_that_ends_it_with_the_app_stays() {
        assert_eq!(asked(false, libc::SYS_prctl, &[1, 0]), REFUSE);
        // the kernel looks at the lower half only
        assert_eq!(asked(false, libc::SYS_prctl, &[1 | (1 << 32), 0]), REFUSE);
        // a thread's name
        assert_eq!(asked(false, libc::SYS_prctl, &[15, 0x7000]), ALLOW);
    }

    #[test]
    fn only_a_relay_becomes_another_program() {
        for call in [libc::SYS_execve, libc::SYS_execveat] {
            for (next, expected) in [(Next::Stays, REFUSE), (Next::Becomes, ALLOW)] {
                assert_eq!(answer(&refused(&confinement(false), next).expect("a filter"), HERE, call, &[]), expected, "{call}");
            }
        }
    }

    #[test]
    fn a_call_of_x32_or_newer_than_known_does_not_exist() {
        for call in [libc::SYS_setsid, libc::SYS_socket, libc::SYS_read, libc::SYS_io_uring_setup] {
            assert_eq!(answer(&unknown(), HERE, call | X32, &[]), ABSENT, "{call}");
        }
        assert_eq!(asked(true, i64::from(CALL_NEWEST) + 1, &[]), ABSENT);
        assert_eq!(asked(true, i64::from(CALL_NEWEST), &[]), ALLOW);
    }

    #[test]
    fn a_call_of_another_architecture_ends_the_program() {
        assert_eq!(
            answer(&refused(&confinement(true), Next::Becomes).expect("a filter"), I386, libc::SYS_read, &[]),
            KILL
        );
    }

    #[test]
    fn threads_start_and_processes_do_not() {
        // what the C library asks for a thread, for fork and for posix_spawn
        assert_eq!(asked(false, libc::SYS_clone, &[0x003d_0f00]), ALLOW);
        assert_eq!(asked(false, libc::SYS_clone, &[0x0120_0011]), REFUSE);
        assert_eq!(asked(false, libc::SYS_clone, &[0x4111]), REFUSE);
        assert_eq!(asked(false, libc::SYS_clone3, &[]), ABSENT);
        assert_eq!(asked(false, libc::SYS_execve, &[]), ALLOW);
    }

    #[test]
    fn sockets_are_of_tcp_and_udp_and_only_with_network() {
        let flags = (libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u64;
        let (tcp, udp) = (6, 17);
        let kept = [(2, 1, 0), (10, 1 | flags, tcp), (2, 2 | flags, udp), (10, 2, 0)];
        for (family, kind, protocol) in kept {
            assert_eq!(asked(true, libc::SYS_socket, &[family, kind, protocol]), ALLOW);
            assert_eq!(asked(false, libc::SYS_socket, &[family, kind, protocol]), REFUSE);
        }
        // Multipath TCP, SCTP by its number and by its type, raw, local, netlink, packet, vsock and a family unknown
        let refused = [
            (2, 1, 262),
            (2, 1, 132),
            (2, 5, 0),
            (2, 3, 0),
            (1, 1, 0),
            (1, 2 | flags, 0),
            (16, 3, 0),
            (17, 3, 0),
            (40, 1, 0),
            (99, 1, 0),
        ];
        for (family, kind, protocol) in refused {
            assert_eq!(asked(true, libc::SYS_socket, &[family, kind, protocol]), REFUSE, "{family} {kind} {protocol}");
        }
        // the kernel looks at the lower half only, so the upper one hides nothing
        assert_eq!(asked(true, libc::SYS_socket, &[1 | (1 << 32), 1, 0]), REFUSE);
    }

    #[test]
    fn with_network_it_calls_and_is_not_called() {
        for call in [libc::SYS_connect, libc::SYS_bind, libc::SYS_sendto, libc::SYS_recvfrom] {
            assert_eq!(asked(true, call, &[3, 0x7000, 16]), ALLOW, "{call}");
        }
        assert_eq!(asked(true, libc::SYS_listen, &[3, 1]), REFUSE);
    }

    #[test]
    fn nothing_is_typed_into_a_terminal() {
        assert_eq!(asked(false, libc::SYS_ioctl, &[2, 0x5412, 0]), REFUSE);
        // the kernel drops the upper half of the request
        assert_eq!(asked(false, libc::SYS_ioctl, &[2, 0x5412 | (1 << 32), 0]), REFUSE);
        assert_eq!(asked(false, libc::SYS_ioctl, &[2, 0x541c, 0]), REFUSE);
        // the size of the terminal
        assert_eq!(asked(false, libc::SYS_ioctl, &[2, 0x5413, 0]), ALLOW);
    }

    #[test]
    fn a_pair_of_sockets_stays_connected() {
        let flags = libc::SOCK_CLOEXEC as u64;
        assert_eq!(asked(false, libc::SYS_socketpair, &[1, 1 | flags, 0]), ALLOW);
        assert_eq!(asked(false, libc::SYS_socketpair, &[1, 5, 0]), ALLOW);
        assert_eq!(asked(false, libc::SYS_socketpair, &[1, 2 | flags, 0]), REFUSE);
        assert_eq!(asked(false, libc::SYS_socketpair, &[1, 3, 0]), REFUSE);
        assert_eq!(asked(false, libc::SYS_socketpair, &[30, 1, 0]), REFUSE);
    }

    #[test]
    fn a_file_changes_only_when_open_and_limits_only_for_itself() {
        assert_eq!(asked(false, libc::SYS_utimensat, &[3, 0, 0x7000, 0]), ALLOW);
        assert_eq!(asked(false, libc::SYS_utimensat, &[3, 0x7000, 0, 0]), REFUSE);
        // a pointer whose lower half is 0
        assert_eq!(asked(false, libc::SYS_utimensat, &[3, 1 << 32, 0, 0]), REFUSE);
        assert_eq!(asked(false, libc::SYS_fchmod, &[3, 0o600]), ALLOW);
        assert_eq!(asked(false, libc::SYS_prlimit64, &[0, 7]), ALLOW);
        assert_eq!(asked(false, libc::SYS_prlimit64, &[1234, 0]), REFUSE);
    }

    #[test]
    fn the_gpu_adds_memory_as_a_file_and_nothing_else() {
        let gpu = Confinement { gpu: true, ..confinement(false) };
        assert_eq!(asked(true, libc::SYS_memfd_create, &[]), REFUSE);
        assert_eq!(asked_of(&gpu, libc::SYS_memfd_create, &[]), ALLOW);
        for call in REFUSED.iter().chain(REFUSED_OLD) {
            assert_eq!(asked_of(&gpu, *call, &[1, 2, 3]), REFUSE, "{call}");
        }
        assert_eq!(asked_of(&gpu, libc::SYS_socket, &[2, 1, 0]), REFUSE);
        // the version of a driver and a job for it
        for request in [0xc040_6400, 0xc018_6444] {
            assert_eq!(asked_of(&gpu, libc::SYS_ioctl, &[3, request]), ALLOW);
        }
    }

    #[test]
    fn no_file_is_opened_without_a_name() {
        let (folder, nameless) = (0o200_000, 0o20_000_000);
        let write = 0o2;
        assert_eq!(asked(false, libc::SYS_openat, &[3, 0x7000, nameless | folder | write, 0o600]), REFUSE);
        // the kernel looks at the lower half only
        assert_eq!(asked(false, libc::SYS_openat, &[3, 0x7000, nameless | (1 << 32)]), REFUSE);
        assert_eq!(asked(false, libc::SYS_openat, &[3, 0x7000, folder]), ALLOW);
        assert_eq!(asked(false, libc::SYS_openat, &[3, 0x7000, 0o100 | write, 0o600]), ALLOW);
        #[cfg(target_arch = "x86_64")]
        for (flags, expected) in [(nameless | folder | write, REFUSE), (0o100 | write, ALLOW)] {
            assert_eq!(asked(false, libc::SYS_open, &[0x7000, flags, 0o600]), expected);
        }
        // its flags are behind a pointer
        assert_eq!(asked(false, libc::SYS_openat2, &[3, 0x7000, 0x8000, 24]), ABSENT);
    }

    #[test]
    fn no_room_is_taken_past_the_size_of_a_file() {
        // keeps the size; the same with zeros; gives a hole back; grows the file
        for (mode, expected) in [(0x01, REFUSE), (0x11, REFUSE), (0x03, ALLOW), (0, ALLOW)] {
            assert_eq!(asked(false, libc::SYS_fallocate, &[3, mode, 0, 4096]), expected, "{mode:#x}");
        }
        // the older request for the same, a volume of btrfs and a write of F2FS that is not seen
        for request in [0x4030_5828, 0x5000_940e, 0xf501] {
            assert_eq!(asked(false, libc::SYS_ioctl, &[3, request]), REFUSE, "{request:#x}");
        }
        // how many bytes wait
        assert_eq!(asked(false, libc::SYS_ioctl, &[0, 0x541b]), ALLOW);
    }

    #[test]
    fn the_share_of_the_pc_changes_only_for_itself() {
        let calls = [
            libc::SYS_sched_setaffinity,
            libc::SYS_sched_setattr,
            libc::SYS_sched_setparam,
            libc::SYS_sched_setscheduler,
            libc::SYS_migrate_pages,
            libc::SYS_move_pages,
        ];
        for call in calls {
            assert_eq!(asked(false, call, &[0, 1]), ALLOW, "{call}");
            assert_eq!(asked(false, call, &[1234, 1]), REFUSE, "{call}");
        }
        for (call, process) in [(libc::SYS_setpriority, 0), (libc::SYS_ioprio_set, 1)] {
            assert_eq!(asked(false, call, &[process, 0, 5]), ALLOW, "{call}");
            assert_eq!(asked(false, call, &[process, 1234, 5]), REFUSE, "{call}");
            // all processes of the person
            assert_eq!(asked(false, call, &[process + 2, 0, 5]), REFUSE, "{call}");
        }
    }

    #[test]
    fn its_personality_is_told_and_not_changed() {
        assert_eq!(asked(false, libc::SYS_personality, &[0xffff_ffff]), ALLOW);
        assert_eq!(asked(false, libc::SYS_personality, &[0x0040_0000]), REFUSE);
    }
}
