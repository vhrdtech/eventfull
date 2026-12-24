//! A program of the tests in place of a module: it tries one thing on its own system and says whether that worked.
//!
//! It gets no argument and no environment, as a module, so what to try is one line on its standard input:
//! `ORDER ARGUMENT`. It answers `yes`, or `no` with the number of the system's error.

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut order = String::new();
    let tried = io::stdin().read_line(&mut order).and_then(|_| {
        let (name, argument) = order.trim_end().split_once(' ').unwrap_or((order.trim_end(), ""));
        linux::attempt(name, argument)
    });
    let answer = match tried {
        Ok(()) => "yes".to_owned(),
        Err(error) => error.raw_os_error().map_or_else(|| format!("failed: {error}"), |number| format!("no {number}")),
    };
    match writeln!(io::stdout(), "{answer}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(target_os = "linux"))]
mod linux {
    use std::io;

    /// The filter of system calls is Linux's, and so is all there is to try.
    pub fn attempt(_: &str, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{File, Permissions};
    use std::io::{self, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, ToSocketAddrs, UdpSocket};
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::SystemTime;

    use drm::Device;
    use eventfull_module_host::{Confinement, MemoryRoom, OpenPart, confine_self};
    use exact_units::Bytes;
    use rustix::fs::{
        AtFlags, CWD, FallocateFlags, MemfdFlags, OFlags, Timespec, Timestamps, fallocate, listxattr, memfd_create, utimensat,
    };
    use rustix::io::Errno;
    use rustix::net::{
        AddressFamily, Protocol, SendFlags, SocketAddrUnix, SocketFlags, SocketType, connect, ipproto, sendto, socket_with, socketpair,
    };
    use rustix::process::{
        Pid, Resource, Rlimit, getpriority_process, getrlimit, set_parent_process_death_signal, setpgid, setpriority_process, setrlimit,
        setsid,
    };

    /// Tries `name` with `argument`.
    pub fn attempt(name: &str, argument: &str) -> io::Result<()> {
        match name {
            // connects to a local socket and says nothing there
            "local" => {
                let socket = socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
                Ok(connect(&socket, &SocketAddrUnix::new(argument)?)?)
            }
            // one of a pair of datagram sockets sends to a third, a local one
            "pair" => {
                let (one, _other) = socketpair(AddressFamily::UNIX, SocketType::DGRAM, SocketFlags::CLOEXEC, None)?;
                sendto(&one, b"hello", SendFlags::empty(), &SocketAddrUnix::new(argument)?)?;
                Ok(())
            }
            "multipath" => {
                let socket = socket(AddressFamily::INET, SocketType::STREAM, Some(ipproto::MPTCP))?;
                Ok(connect(&socket, &here(argument)?)?)
            }
            "udp" => UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?.send_to(b"hello", here(argument)?).map(drop),
            // waits for other programs to connect
            "listen" => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map(drop),
            "netlink" => socket(AddressFamily::NETLINK, SocketType::RAW, None).map(drop),
            "lookup" => (argument, 80).to_socket_addrs()?.next().map(drop).ok_or(io::ErrorKind::NotFound.into()),
            "open" => File::open(argument).map(drop),
            "alone" => alone(),
            "mode" => std::fs::set_permissions(argument, Permissions::from_mode(0o600)),
            "times" => {
                let start = Timespec { tv_sec: 0, tv_nsec: 0 };
                let times = Timestamps { last_access: start, last_modification: start };
                Ok(utimensat(CWD, argument, &times, AtFlags::empty())?)
            }
            // what a program does with files of its own: copies one, with its permissions, and sets its time
            "copy" => {
                let copy = format!("{argument}.copy");
                std::fs::copy(argument, &copy)?;
                File::options().write(true).open(&copy)?.set_modified(SystemTime::UNIX_EPOCH)
            }
            "session" => Ok(setsid().map(drop)?),
            "group" => Ok(setpgid(None, None)?),
            "threads" => threads(),
            "room" => room(argument),
            "worker" => worker(argument),
            // asks to live on after the app
            "pdeathsig" => Ok(set_parent_process_death_signal(None)?),
            "attributes" => Ok(listxattr(argument, [0_u8; 1024].as_mut_slice()).map(drop)?),
            "program" => program(),
            "memory-file" => memory_file(),
            // makes a file nobody finds by a name
            "nameless" => {
                let nameless = OFlags::TMPFILE.bits().cast_signed();
                File::options().write(true).custom_flags(nameless).open(argument).map(drop)
            }
            "remove" => std::fs::remove_file(argument),
            "rename" => std::fs::rename(argument, format!("{argument}.new")),
            "symlink" => symlink("own", format!("{argument}.symlink")),
            // takes room on the disk that the size of the file does not tell
            "reserve" => Ok(fallocate(File::options().write(true).open(argument)?, FallocateFlags::KEEP_SIZE, 0, 1 << 16)?),
            // gives the room of a file back
            "cut" => File::options().write(true).open(argument)?.set_len(0),
            // writes twice the bytes the test grants
            "fill" => std::fs::write(argument, vec![1; 2 << 20]),
            "raise" => raise(),
            "names" => std::fs::read_dir(argument).map(drop),
            // leaves another process the share of the processors it has
            "share" => {
                let process = argument.parse().ok().and_then(Pid::from_raw);
                Ok(setpriority_process(process, getpriority_process(process)?)?)
            }
            "gpu" => gpu(argument),
            _ => Err(io::Error::other(format!("an unknown order {name}"))),
        }
    }

    fn socket(family: AddressFamily, kind: SocketType, protocol: Option<Protocol>) -> io::Result<std::os::fd::OwnedFd> {
        Ok(socket_with(family, kind, SocketFlags::CLOEXEC, protocol)?)
    }

    /// A node of a GPU, as the drm crate asks for one.
    struct Node(File);

    impl AsFd for Node {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
    }

    impl Device for Node {}

    /// Opens a node of a GPU and asks its driver for its name, which goes to the standard error for a person who looks.
    fn gpu(node: &str) -> io::Result<()> {
        let node = Node(File::options().read(true).write(true).open(node)?);
        let driver = node.get_driver()?;
        writeln!(io::stderr(), "driver {}", driver.name().to_string_lossy())
    }

    /// Lets itself write one byte more into a file than the highest limit it has.
    fn raise() -> io::Result<()> {
        let held = getrlimit(Resource::Fsize);
        let max = held.maximum.ok_or_else(|| io::Error::other("there is no limit to raise"))?;
        let more = Rlimit { current: held.current, maximum: Some(max.saturating_add(1)) };
        Ok(setrlimit(Resource::Fsize, more)?)
    }

    /// Memory as a file, as a driver of a GPU shares it: made, sized and written.
    fn memory_file() -> io::Result<()> {
        let mut file = File::from(memfd_create("probe", MemfdFlags::CLOEXEC)?);
        file.set_len(1 << 16)?;
        file.write_all(&[1; 1 << 12])
    }

    /// Finds out whether something is open besides the input, output and standard error. A confined program can't read
    /// the list, but a new file gets the lowest free number: one that is left out is taken.
    fn alone() -> io::Result<()> {
        let numbers = 3..256;
        let mut opened = Vec::new();
        for number in numbers {
            let file = File::open("/dev/null")?;
            if file.as_raw_fd() != number {
                return Err(io::Error::other(format!("{number} is open")));
            }
            opened.push(file);
        }
        Ok(())
    }

    /// A port of this PC, written as a number.
    fn here(port: &str) -> io::Result<SocketAddr> {
        let port = port.parse().map_err(io::Error::other)?;
        Ok((Ipv4Addr::LOCALHOST, port).into())
    }

    /// More than one thread at once, each waiting for the others.
    fn threads() -> io::Result<()> {
        const THREADS: usize = 4;
        let all = std::sync::Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 1..THREADS {
                std::thread::Builder::new().spawn_scoped(scope, || all.wait())?;
            }
            all.wait();
            Ok(())
        })
    }

    /// Confines itself, starts its threads and only then limits its memory, as a worker of an app does.
    fn room(parent: &str) -> io::Result<()> {
        const ROOM: usize = 32 << 20;
        let room = MemoryRoom::new().map_err(io::Error::other)?;
        confine(parent)?;
        threads()?;
        // more than the room is in use already, so a limit that does not count it leaves nothing
        let _used = memory(2 * ROOM)?;
        drop(memory(2 * ROOM)?);
        room.limit(Bytes::new(ROOM as u64)).map_err(io::Error::other)?;
        drop(memory(ROOM / 2)?);
        threads()?;
        match memory(2 * ROOM) {
            Ok(_) => Err(io::Error::other("it got more than its room")),
            Err(_) => Ok(()),
        }
    }

    /// Confines itself as a worker of the app with the number `parent`, which gives it nothing. Gives what stays open.
    fn confine(parent: &str) -> io::Result<Vec<OpenPart>> {
        let confinement = Confinement {
            memory: None,
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            gpu: false,
            network: false,
            devices: Vec::new(),
        };
        let parent = parent.parse().map_err(io::Error::other)?;
        Ok(confine_self(&confinement, parent).map_err(io::Error::other)?.open)
    }

    /// Confines itself and stays what it is: it works with threads, and neither reads a file nor becomes a program.
    fn worker(parent: &str) -> io::Result<()> {
        let mut itself = Command::new(std::env::current_exe()?);
        let open = confine(parent)?;
        if open.contains(&OpenPart::OutlivesApp) {
            return Err(io::Error::other("it could outlive the app"));
        }
        threads()?;
        let answers = [
            (File::open("/etc/passwd").map(drop), Errno::ACCESS),
            (Err(itself.exec()), Errno::PERM),
            (set_parent_process_death_signal(None).map_err(io::Error::from), Errno::PERM),
        ];
        for (answer, refusal) in answers {
            match answer {
                Err(cause) if Errno::from_io_error(&cause) == Some(refusal) => {}
                other => return Err(io::Error::other(format!("not refused with {refusal}: {other:?}"))),
            }
        }
        Ok(())
    }

    /// `len` bytes from the system, or its refusal.
    fn memory(len: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(io::Error::other)?;
        Ok(std::hint::black_box(bytes))
    }

    /// Starts this program again, which ends as it reads no order.
    fn program() -> io::Result<()> {
        Command::new(std::env::current_exe()?).stdin(Stdio::null()).stdout(Stdio::null()).status().map(drop)
    }
}
