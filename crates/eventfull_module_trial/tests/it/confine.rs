//! What a confined program can reach (MOD-5, MOD-8).
//!
//! What a system can't close it says itself, in [stays_open]: each refusal is asserted only where that says closed.
#![cfg(unix)]

use std::ffi::OsString;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use eventfull_module_host::{Confinement, OpenPart, client_config, closes_files, stays_open};
use eventfull_module_trial::{TrialClient, connect};
use eventfull_module_trial_api::{CONTRACT, Trialled};
use exact_units::Bytes;
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use wire_weaver::CallContext;
use wire_weaver_client::ClientConfig;

use crate::support::{HANG_MAX, HOSTILE, RELAY, install};

/// The memory of the modules here, far more than they need to serve.
const MEMORY: Bytes<u64> = Bytes::new(256 << 20);
/// The most bytes in one file of theirs.
const WRITTEN: Bytes<u64> = Bytes::new(1 << 20);

/// A module installed for one test, its working folder and what it is confined to.
struct Place {
    _modules: TempDir,
    program: PathBuf,
    /// The person's own folder, which no module is given.
    person: TempDir,
    work: TempDir,
    confinement: Confinement,
}

impl Place {
    fn new() -> Self {
        Self::of(HOSTILE)
    }

    fn of(program: &str) -> Self {
        let (modules, program) = install("trial", program);
        // a rule holds for the real folder, and a temporary one may be behind a link
        let program = program.canonicalize().expect("the program's path");
        let person = tempfile::tempdir().expect("the person's folder");
        let work = tempfile::tempdir().expect("a working folder");
        let confinement = Confinement {
            memory: Some(MEMORY),
            read: vec![program.parent().expect("its folder").to_owned()],
            write: vec![work.path().to_owned()],
            written: Some(WRITTEN),
            network: false,
            gpu: false,
            devices: Vec::new(),
        };
        Self { _modules: modules, program, person, work, confinement }
    }

    /// A file of the person with something in it.
    fn secret(&self) -> PathBuf {
        let secret = self.person.path().join("letter.txt");
        std::fs::write(&secret, "dear").expect("the person's file");
        secret
    }

    /// Whether this system says it closes `part` to the module.
    fn closes(&self, part: OpenPart) -> bool {
        !stays_open(&self.confinement).contains(&part)
    }

    /// The relay with the arguments a host writes, for a process this one starts.
    fn args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["relay".into(), "--parent".into(), std::process::id().to_string().into()];
        if let Some(memory) = self.confinement.memory {
            args.extend(["--memory".into(), memory.get().to_string().into()]);
        }
        for path in &self.confinement.read {
            args.extend(["--read".into(), path.into()]);
        }
        for path in &self.confinement.write {
            args.extend(["--write".into(), path.into()]);
        }
        if let Some(written) = self.confinement.written {
            args.extend(["--written".into(), written.get().to_string().into()]);
        }
        if self.confinement.network {
            args.push("--network".into());
        }
        if self.confinement.gpu {
            args.push("--gpu".into());
        }
        for path in &self.confinement.devices {
            args.extend(["--device".into(), path.into()]);
        }
        args.extend(["--".into(), self.program.clone().into()]);
        args
    }

    fn command(&self) -> Command {
        let mut command = Command::new(RELAY);
        command
            .args(self.args())
            .current_dir(self.work.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    /// The module behind the relay, connected.
    async fn start(&self) -> Module {
        self.connect(self.command()).await
    }

    async fn connect(&self, mut command: Command) -> Module {
        let mut child = command.spawn().expect("the relay starts");
        let output = child.stdout.take().expect("its output");
        let input = child.stdin.take().expect("its input");
        let config = client_config(ClientConfig::new(), &CONTRACT, "trial", output, input, HANG_MAX);
        let (client, _) = connect(config).await.expect("the confined module answers");
        Module { child, client }
    }

    /// Makes the module a shell script instead, which finds the system's programs.
    #[cfg(target_os = "linux")]
    fn script(&mut self, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        self.program = self.program.with_file_name("script");
        std::fs::write(&self.program, format!("#!/bin/sh\n{text}\n")).expect("the script");
        std::fs::set_permissions(&self.program, std::fs::Permissions::from_mode(0o700)).expect("it may run");
        self.confinement.read.extend(["/bin".into(), "/usr/bin".into()]);
    }

    /// What the module writes until it ends.
    #[cfg(target_os = "linux")]
    async fn output(&self) -> String {
        let output = self.command().output();
        let output = tokio::time::timeout(HANG_MAX, output).await.expect("it ends").expect("it runs");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

struct Module {
    child: Child,
    client: TrialClient,
}

impl Module {
    /// Whether the module could do `order`.
    async fn act(&self, order: &str) -> bool {
        Trialled::act(&self.client, &CallContext::local(), order.to_owned())
            .await
            .expect("the module still answers")
    }

    async fn act_on(&self, order: &str, path: &Path) -> bool {
        self.act(&format!("{order} {}", path.display())).await
    }
}

/// The relay with these arguments: its exit code and what it said.
async fn refused(args: impl IntoIterator<Item = OsString>) -> (Option<i32>, String) {
    let output = Command::new(RELAY).args(args).output();
    let output = tokio::time::timeout(HANG_MAX, output).await.expect("it ends").expect("it runs");
    (output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
}

#[tokio::test]
async fn it_reads_its_own_folder_and_no_file_of_the_person() {
    let place = Place::new();
    let secret = place.secret();
    let module = place.start().await;
    assert!(module.act_on("read", &place.program).await);
    if place.closes(OpenPart::ReadFiles) {
        assert!(!module.act_on("read", &secret).await);
    }
}

#[tokio::test]
async fn it_writes_in_its_working_folder_and_nowhere_else() {
    let place = Place::new();
    let secret = place.secret();
    let module = place.start().await;
    assert!(module.act_on("write", &place.work.path().join("mine")).await);
    if place.closes(OpenPart::WriteFiles) {
        let new = place.person.path().join("new");
        assert!(!module.act_on("write", &new).await && !new.exists());
        assert!(!module.act_on("write", &secret).await);
        assert_eq!(std::fs::read(&secret).expect("the person's file"), b"dear");
        assert!(!module.act_on("write", &place.program.with_file_name("beside")).await);
    }
}

#[tokio::test]
async fn tcp_is_reached_only_when_asked_for() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let order = format!("connect {}", listener.local_addr().expect("its address").port());
    let mut place = Place::new();
    if place.closes(OpenPart::Tcp) {
        assert!(!place.start().await.act(&order).await);
    }
    place.confinement.network = true;
    assert!(!place.closes(OpenPart::Tcp));
    assert!(place.start().await.act(&order).await);
}

#[tokio::test]
async fn memory_over_the_limit_is_not_given() {
    let place = Place::new();
    let module = place.start().await;
    assert!(module.act("allocate 16").await);
    if place.closes(OpenPart::Memory) {
        assert!(!module.act("allocate 512").await);
    }
}

#[tokio::test]
async fn it_sees_nothing_of_the_environment() {
    let place = Place::new();
    let mut command = place.command();
    command.env("EVENTFULL_TEST_TOKEN", "f00d-token").stderr(Stdio::piped());
    let mut module = place.connect(command).await;
    let mut said = module.child.stderr.take().expect("its standard error");
    assert!(module.act("env").await);
    let Module { mut child, client } = module;
    drop(client);
    let mut text = Vec::new();
    let read = said.read_to_end(&mut text);
    tokio::time::timeout(HANG_MAX, read).await.expect("it ends").expect("its words");
    tokio::time::timeout(HANG_MAX, child.wait()).await.expect("it ends").expect("its status");
    let text = String::from_utf8_lossy(&text);
    // it says the name of each variable, then its folder: without that line it said nothing at all
    assert!(text.lines().any(|line| line.starts_with("folder ")), "{text}");
    assert!(!text.lines().any(|line| line.starts_with("variable ")), "{text}");
}

#[tokio::test]
async fn an_unknown_argument_is_refused_before_anything_starts() {
    let place = Place::new();
    let mut args = place.args();
    args.insert(1, "--camera".into());
    let (code, said) = refused(args).await;
    assert_eq!(code, Some(1));
    assert!(said.contains("--camera"), "{said}");
}

#[tokio::test]
async fn a_program_that_is_not_there_is_named() {
    let mut place = Place::new();
    place.program = place.program.with_file_name("gone");
    let (code, said) = refused(place.args()).await;
    assert_eq!(code, Some(1));
    assert!(said.contains("gone"), "{said}");
}

#[tokio::test]
async fn a_relay_whose_app_has_ended_starts_nothing() {
    let place = Place::new();
    let mut args = place.args();
    // the process that started this test, which is not the relay's parent
    let other = std::os::unix::process::parent_id().max(1).to_string();
    *args.get_mut(2).expect("the parent") = other.into();
    let (code, said) = refused(args).await;
    assert_eq!(code, Some(1));
    assert!(said.contains("has ended"), "{said}");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader};
    use std::net::UdpSocket;
    use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
    use std::os::unix::process::ExitStatusExt;
    use std::sync::mpsc;

    use tokio::io::AsyncWriteExt;

    use super::*;

    #[tokio::test]
    async fn a_folder_to_read_that_is_not_there_is_an_error() {
        let mut place = Place::new();
        place.confinement.read.push(place.person.path().join("gone"));
        let (code, said) = refused(place.args()).await;
        assert_eq!(code, Some(1));
        assert!(said.contains("gone"), "{said}");
    }

    #[tokio::test]
    async fn core_dumps_are_off_and_open_files_are_few() {
        let module = Place::new().start().await;
        assert_eq!(limit(&module, "Max core file size"), ["0", "0"]);
        assert_eq!(limit(&module, "Max open files"), ["256", "256"]);
        assert_eq!(limit(&module, "Max file size"), ["1048576", "1048576"]);
    }

    #[tokio::test]
    async fn a_limit_too_small_for_anything_is_an_error_and_no_abort() {
        let mut place = Place::new();
        place.confinement.memory = Some(Bytes::new(1));
        // so the relay itself has to say something after the limit is set
        place.program = place.program.with_file_name("gone");
        let (code, said) = refused(place.args()).await;
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains("gone"), "{said}");
    }

    #[tokio::test]
    async fn without_a_folder_or_bytes_granted_no_file_gets_a_byte() {
        let mut place = Place::new();
        place.confinement.written = None;
        assert_eq!(limit(&place.start().await, "Max file size"), ["0", "0"]);
        place.confinement.written = Some(WRITTEN);
        place.confinement.write.clear();
        assert_eq!(limit(&place.start().await, "Max file size"), ["0", "0"]);
    }

    /// The capability to make the bounding set smaller, by its bit.
    const SETPCAP: u64 = 1 << 8;

    #[tokio::test]
    async fn it_has_none_of_the_rights_of_root() {
        let module = Place::new().start().await;
        let id = module.child.id().expect("it runs");
        for set in ["CapInh:", "CapPrm:", "CapEff:", "CapAmb:"] {
            assert_eq!(capabilities(id, set), 0, "{set}");
        }
        // only an app that may do so makes the last set smaller: root, as in a container
        if capabilities(std::process::id(), "CapEff:") & SETPCAP != 0 {
            assert_eq!(capabilities(id, "CapBnd:"), 0);
        }
    }

    /// One of the sets of capabilities of the process `id`.
    fn capabilities(id: u32, set: &str) -> u64 {
        let status = std::fs::read_to_string(format!("/proc/{id}/status")).expect("its status");
        let line = status.lines().find_map(|line| line.strip_prefix(set)).expect("the set");
        u64::from_str_radix(line.trim(), 16).expect("a number")
    }

    #[tokio::test]
    async fn its_limits_are_not_raised_by_root_either() {
        // to a person who is not root the system refuses this without the relay too
        assert_eq!(confined(&Place::of(PROBE), "raise").await, REFUSED);
    }

    /// The limit `name` of a running module, the one in force and the highest it may set.
    fn limit(module: &Module, name: &str) -> Vec<String> {
        limit_of(module.child.id().expect("it runs"), name)
    }

    fn limit_of(id: u32, name: &str) -> Vec<String> {
        let limits = std::fs::read_to_string(format!("/proc/{id}/limits")).expect("its limits");
        let line = limits.lines().find_map(|line| line.strip_prefix(name)).expect("the limit");
        line.split_whitespace().take(2).map(str::to_owned).collect()
    }

    #[tokio::test]
    async fn a_program_it_starts_is_confined_too_where_it_can_start_one() {
        let mut place = Place::new();
        let secret = place.secret();
        let try_read = format!("if read -r line < '{}'; then echo \\$0 read; else echo \\$0 refused; fi", secret.display());
        place.script(&format!("echo up\nsh -c \"{try_read}\" child\nsetsid -w sh -c \"{try_read}\" detached"));
        let said = place.output().await;
        if place.closes(OpenPart::Detached) {
            assert_eq!(said, "up\n");
        } else if place.closes(OpenPart::ReadFiles) {
            assert_eq!(said, "up\nchild refused\ndetached refused\n");
        }
    }

    #[tokio::test]
    async fn no_signal_reaches_a_program_of_the_person() {
        let mut place = Place::new();
        // signal 0 only asks whether one could be sent
        place.script(&format!("if kill -0 {}; then echo reached; else echo refused; fi", std::process::id()));
        let said = place.output().await;
        if place.closes(OpenPart::Signals) {
            assert_eq!(said, "refused\n");
        }
    }

    /// The program that tries one thing: what it answers under the relay.
    async fn confined(place: &Place, order: &str) -> String {
        answer(place.command(), order).await
    }

    /// The same without the relay, which shows that only the confinement refuses.
    async fn free(place: &Place, order: &str) -> String {
        let mut command = Command::new(&place.program);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true);
        answer(command, order).await
    }

    async fn answer(command: Command, order: &str) -> String {
        String::from_utf8_lossy(&output(command, order).await.stdout).trim_end().to_owned()
    }

    /// What the program says to `order`, and how it ends.
    async fn output(mut command: Command, order: &str) -> std::process::Output {
        let mut child = command.spawn().expect("it starts");
        let mut input = child.stdin.take().expect("its input");
        input.write_all(format!("{order}\n").as_bytes()).await.expect("it takes the order");
        tokio::time::timeout(HANG_MAX, child.wait_with_output()).await.expect("it ends").expect("it runs")
    }

    /// "Operation not permitted", which the filter answers. Landlock says "permission denied", another number.
    const REFUSED: &str = "no 1";
    const DENIED: &str = "no 13";
    const PROBE: &str = env!("CARGO_BIN_EXE_module_probe");

    /// `order` works for a free program and is refused to a confined one, where the system closes `part`.
    async fn assert_refused(place: &Place, part: OpenPart, order: &str) {
        assert_eq!(free(place, order).await, "yes", "{order}");
        if place.closes(part) {
            assert_eq!(confined(place, order).await, REFUSED, "{order}");
        }
    }

    #[tokio::test]
    async fn a_confined_worker_limits_its_memory_after_its_threads_started() {
        // no relay: it confines itself, so the filter and the rules on files are there when the limit is set
        assert_eq!(free(&Place::of(PROBE), &format!("room {}", std::process::id())).await, "yes");
    }

    #[tokio::test]
    async fn a_worker_confines_itself_and_can_not_become_another_program() {
        let place = Place::of(PROBE);
        if place.closes(OpenPart::Detached) {
            assert_eq!(free(&place, &format!("worker {}", std::process::id())).await, "yes");
        }
    }

    #[tokio::test]
    async fn a_worker_whose_app_has_ended_is_told_so() {
        // the process that started this test is not the probe's parent, and 0 is no process
        for other in [std::os::unix::process::parent_id(), 0] {
            let said = free(&Place::of(PROBE), &format!("worker {other}")).await;
            assert!(said.contains("has ended"), "{said}");
        }
    }

    #[tokio::test]
    async fn it_keeps_the_signal_that_ends_it_with_the_app() {
        // the filter that refuses this is the one that closes Detached
        assert_refused(&Place::of(PROBE), OpenPart::Detached, "pdeathsig").await;
    }

    #[tokio::test]
    async fn what_is_noted_with_a_file_of_the_person_is_not_read() {
        let place = Place::of(PROBE);
        let order = format!("attributes {}", place.secret().display());
        assert_refused(&place, OpenPart::FileModes, &order).await;
    }

    #[test]
    fn the_files_of_the_person_are_closed_where_no_part_says_open() {
        let place = Place::new();
        assert_eq!(closes_files(), place.closes(OpenPart::ReadFiles) && place.closes(OpenPart::WriteFiles));
    }

    #[test]
    fn little_stays_open_and_all_of_it_is_named() {
        use landlock::{ABI, RestrictSelf};
        // with no flag set and the privileges left alone this only asks: nothing is restricted
        let asked = RestrictSelf::default().no_new_privs(false).apply();
        let version = asked.map_or(ABI::Unsupported, |status| ABI::from(status.landlock));
        // older ones, and processors without the filter, are in the tests beside the code
        if version >= ABI::V6 && cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
            let mut confinement = Place::new().confinement;
            let expected = [OpenPart::FileDetails, OpenPart::Disk, OpenPart::OutlivesApp];
            assert_eq!(stays_open(&confinement), expected);
            confinement.write.clear();
            assert!(!stays_open(&confinement).contains(&OpenPart::Disk));
            confinement.gpu = true;
            let expected = [OpenPart::FileDetails, OpenPart::Gpu, OpenPart::Memory, OpenPart::OutlivesApp];
            assert_eq!(stays_open(&confinement), expected);
        }
    }

    #[tokio::test]
    async fn nothing_the_app_has_open_reaches_it() {
        let place = Place::of(PROBE);
        let (_near, far) = UnixStream::pair().expect("two sockets");
        let file = std::fs::File::open(place.secret()).expect("the person's file");
        // as a C library may leave them: open for a program it starts
        let _socket = rustix::io::dup(&far).expect("the socket again");
        let _file = rustix::io::dup(&file).expect("the file again");
        let held = free(&place, "alone").await;
        assert!(held.ends_with("is open"), "{held}");
        assert_eq!(confined(&place, "alone").await, "yes");
    }

    #[tokio::test]
    async fn a_module_ends_with_its_input_while_another_runs() {
        let place = Place::new();
        let mut child = place.command().spawn().expect("the relay starts");
        let input = child.stdin.take().expect("its input");
        let _output = child.stdout.take();
        // the app's end of the input, open for the next program it starts
        let again = rustix::io::dup(&input).expect("the input again");
        let other = Place::new().start().await;
        drop((again, input));
        tokio::time::timeout(HANG_MAX, child.wait())
            .await
            .expect("the other does not hold its input")
            .expect("its status");
        // the other still runs, or it could hold nothing
        assert!(other.act("allocate 1").await);
    }

    #[tokio::test]
    async fn no_local_socket_is_reached_with_network_either() {
        let mut place = Place::of(PROBE);
        let named = place.person.path().join("named");
        let _named = UnixListener::bind(&named).expect("a local socket");
        let packets = place.person.path().join("packets");
        let _packets = UnixDatagram::bind(&packets).expect("a local socket of packets");
        for network in [false, true] {
            place.confinement.network = network;
            assert_refused(&place, OpenPart::LocalSockets, &format!("local {}", named.display())).await;
            assert_refused(&place, OpenPart::LocalSockets, &format!("pair {}", packets.display())).await;
        }
    }

    #[tokio::test]
    async fn the_services_that_start_programs_are_not_reached() {
        let place = Place::of(PROBE);
        let user = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let services = user
            .iter()
            .flat_map(|folder| [folder.join("systemd/private"), folder.join("bus")])
            .chain(["/run/dbus/system_bus_socket".into()]);
        // a PC without them has nothing to reach. It connects only, and sends nothing
        for service in services.filter(|path| path.exists()) {
            if place.closes(OpenPart::LocalSockets) {
                let order = format!("local {}", service.display());
                assert_eq!(confined(&place, &order).await, REFUSED, "{order}");
            }
        }
    }

    #[tokio::test]
    async fn network_is_tcp_and_udp_and_names_are_looked_up() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
        let multipath = format!("multipath {}", listener.local_addr().expect("its address").port());
        let receiver = UdpSocket::bind(("127.0.0.1", 0)).expect("a port");
        let udp = format!("udp {}", receiver.local_addr().expect("its address").port());
        let mut place = Place::of(PROBE);
        assert_refused(&place, OpenPart::Udp, &udp).await;
        place.confinement.network = true;
        assert_eq!(confined(&place, &udp).await, "yes");
        assert_eq!(confined(&place, "lookup localhost").await, "yes");
        for network in [false, true] {
            place.confinement.network = network;
            assert_refused(&place, OpenPart::OtherNetwork, "netlink").await;
            // a kernel may be built without it, so nothing is said of a free program
            if place.closes(OpenPart::OtherNetwork) {
                assert_eq!(confined(&place, &multipath).await, REFUSED);
            }
        }
    }

    #[tokio::test]
    async fn no_program_connects_to_it_with_network_either() {
        let mut place = Place::of(PROBE);
        for network in [false, true] {
            place.confinement.network = network;
            // the filter that refuses this is the one that closes OtherNetwork
            assert_refused(&place, OpenPart::OtherNetwork, "listen").await;
        }
    }

    #[tokio::test]
    async fn files_of_the_person_keep_their_modes_and_times() {
        let place = Place::of(PROBE);
        let secret = place.secret();
        for order in ["mode", "times"] {
            assert_refused(&place, OpenPart::FileModes, &format!("{order} {}", secret.display())).await;
        }
    }

    #[tokio::test]
    async fn it_copies_a_file_of_its_own_and_sets_its_time() {
        let place = Place::of(PROBE);
        let own = place.work.path().join("own");
        std::fs::write(&own, "mine").expect("a file of its own");
        assert_eq!(confined(&place, &format!("copy {}", own.display())).await, "yes");
    }

    #[tokio::test]
    async fn no_byte_it_writes_is_hidden_from_who_counts_them() {
        let place = Place::of(PROBE);
        let own = place.work.path().join("own");
        std::fs::write(&own, "mine").expect("a file of its own");
        if place.closes(OpenPart::ReadFiles) {
            for order in ["remove", "rename", "symlink"] {
                assert_eq!(confined(&place, &format!("{order} {}", own.display())).await, DENIED, "{order}");
            }
        }
        // the filter that refuses these is the one that closes FileModes
        if place.closes(OpenPart::FileModes) {
            for (order, path) in [("reserve", own.as_path()), ("nameless", place.work.path())] {
                assert_eq!(confined(&place, &format!("{order} {}", path.display())).await, REFUSED, "{order}");
            }
        }
        assert_eq!(std::fs::read(&own).expect("under its name"), b"mine");
        for made in ["own.new", "own.symlink"] {
            assert!(!place.work.path().join(made).exists(), "{made}");
        }
    }

    #[tokio::test]
    async fn it_gives_room_back_by_cutting_a_file() {
        let place = Place::of(PROBE);
        let own = place.work.path().join("own");
        std::fs::write(&own, "mine").expect("a file of its own");
        assert_eq!(confined(&place, &format!("cut {}", own.display())).await, "yes");
        assert_eq!(std::fs::metadata(&own).expect("still there").len(), 0);
    }

    #[tokio::test]
    async fn a_file_over_its_bytes_ends_the_program() {
        const SIGXFSZ: i32 = 25;
        let place = Place::of(PROBE);
        let own = place.work.path().join("own");
        let ended = output(place.command(), &format!("fill {}", own.display())).await;
        assert_eq!(ended.status.signal(), Some(SIGXFSZ));
        assert_eq!(std::fs::metadata(&own).expect("what fitted").len(), WRITTEN.get());
    }

    #[tokio::test]
    async fn the_share_of_another_program_stays() {
        let order = format!("share {}", std::process::id());
        assert_refused(&Place::of(PROBE), OpenPart::Scheduling, &order).await;
    }

    /// The nodes of this PC that compute.
    fn render_nodes() -> Vec<PathBuf> {
        let nodes = std::fs::read_dir("/dev/dri").into_iter().flatten().flatten();
        let render = nodes.filter(|node| node.file_name().to_string_lossy().starts_with("renderD"));
        render.map(|node| node.path()).collect()
    }

    #[tokio::test]
    async fn a_gpu_is_opened_only_with_the_grant() {
        let mut place = Place::of(PROBE);
        let mut opened = 0;
        for node in render_nodes() {
            let order = format!("gpu {}", node.display());
            // refused to this person, it would be refused with the grant too and show nothing
            if free(&place, &order).await != "yes" {
                continue;
            }
            opened += 1;
            place.confinement.gpu = false;
            if place.closes(OpenPart::Gpu) {
                assert_eq!(confined(&place, &order).await, DENIED, "{order}");
            }
            place.confinement.gpu = true;
            assert_eq!(confined(&place, &order).await, "yes", "{order}");
        }
        if opened == 0 {
            eprintln!("skipped: this PC has no render node that this person may open");
        }
    }

    #[tokio::test]
    async fn the_gpu_tells_nothing_of_the_screens() {
        let mut place = Place::of(PROBE);
        place.confinement.gpu = true;
        let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
        let mut screens = 0;
        for edid in cards.map(|card| card.path().join("edid")).filter(|edid| edid.is_file()) {
            screens += 1;
            let order = format!("open {}", edid.display());
            assert_eq!(free(&place, &order).await, "yes", "{order}");
            if place.closes(OpenPart::ReadFiles) {
                assert_eq!(confined(&place, &order).await, DENIED, "{order}");
            }
        }
        if screens == 0 {
            eprintln!("skipped: this PC has no screen on a GPU");
        }
    }

    #[tokio::test]
    async fn what_a_driver_reads_and_shares_comes_with_the_gpu() {
        let mut place = Place::of(PROBE);
        // so that no byte of a file is granted, which the memory a driver shares must not need
        place.confinement.write.clear();
        let mut files = vec![String::from("open /proc/cpuinfo")];
        files.extend(render_nodes().iter().filter_map(|node| {
            let vendor = Path::new("/sys/class/drm").join(node.file_name()?).join("device/vendor");
            vendor.is_file().then(|| format!("open {}", vendor.display()))
        }));
        if Path::new("/dev/dri").is_dir() {
            files.push("names /dev/dri".to_owned());
        }
        if place.closes(OpenPart::ReadFiles) {
            for order in &files {
                assert_eq!(confined(&place, order).await, DENIED, "{order}");
            }
        }
        place.confinement.gpu = true;
        files.push("memory-file".to_owned());
        for order in &files {
            assert_eq!(confined(&place, order).await, "yes", "{order}");
        }
        if place.closes(OpenPart::ReadFiles) {
            let secret = format!("open {}", place.secret().display());
            assert_eq!(confined(&place, &secret).await, DENIED);
        }
    }

    /// Work on a real GPU, with the programs that are built for it only on request.
    #[cfg(feature = "gpu-work")]
    mod gpu_work {
        use super::*;

        const GPU: &str = env!("CARGO_BIN_EXE_module_gpu");
        /// Room for the numbers, the driver and the shaders it compiles, twice what the buffers take.
        const GPU_MEMORY: Bytes<u64> = Bytes::new(1 << 30);

        /// The program with room to work, where the person may open a GPU of this PC. One that opens and is not found by
        /// the program is a failure: a skip would hide it.
        async fn place() -> Option<Place> {
            let opens = |node: &PathBuf| std::fs::File::options().read(true).write(true).open(node).is_ok();
            if !render_nodes().iter().any(opens) {
                #[expect(clippy::print_stderr, reason = "says why the test checks nothing on this PC")]
                {
                    eprintln!("skipped: this PC has no render node that this person may open");
                }
                return None;
            }
            let mut place = Place::of(GPU);
            place.confinement.memory = Some(GPU_MEMORY);
            let found = free(&place, "adapter").await;
            assert_eq!(last(&found), "yes", "a render node opens: {found}");
            Some(place)
        }

        fn last(said: &str) -> &str {
            said.lines().last().unwrap_or_default()
        }

        #[tokio::test]
        async fn a_module_with_the_grant_computes_on_the_gpu() {
            let Some(mut place) = place().await else { return };
            place.confinement.gpu = true;
            let ended = output(place.command(), "work").await;
            let said = String::from_utf8_lossy(&ended.stdout);
            println!("{said}");
            assert_eq!(last(&said), "yes", "{said}, {}", ended.status);
        }

        #[tokio::test]
        async fn a_module_without_the_grant_finds_no_gpu() {
            let Some(place) = place().await else { return };
            if place.closes(OpenPart::Gpu) {
                assert_eq!(confined(&place, "adapter").await, "no adapter");
            }
        }
    }

    #[tokio::test]
    async fn the_gpu_lifts_the_limit_on_addresses_and_keeps_that_on_memory() {
        let mut place = Place::new();
        place.confinement.gpu = true;
        let module = place.start().await;
        assert_eq!(limit(&module, "Max address space"), free_limit("Max address space"));
        assert_eq!(limit(&module, "Max data size"), ["268435456", "268435456"]);
        assert_eq!(limit(&module, "Max file size"), ["268435456", "268435456"]);
        assert!(!module.act("allocate 512").await);
    }

    /// The limit `name` of this process, which a module has where nothing sets it.
    fn free_limit(name: &str) -> Vec<String> {
        limit_of(std::process::id(), name)
    }

    #[tokio::test]
    async fn it_starts_threads_but_no_program_and_stays_in_its_group() {
        let place = Place::of(PROBE);
        assert_eq!(confined(&place, "threads").await, "yes");
        for order in ["program", "session", "group"] {
            assert_refused(&place, OpenPart::Detached, order).await;
        }
    }

    #[tokio::test]
    async fn no_memory_is_taken_as_a_file() {
        assert_refused(&Place::of(PROBE), OpenPart::Detached, "memory-file").await;
    }

    #[tokio::test]
    async fn only_the_devices_given_are_opened() {
        let mut place = Place::of(PROBE);
        // one every person may open, and which is no plain device
        let device = "/dev/ptmx";
        let shared = tempfile::tempdir_in("/dev/shm").expect("a folder in shared memory");
        let file = shared.path().join("shared");
        std::fs::write(&file, "dear").expect("a shared file");
        if place.closes(OpenPart::Devices) {
            assert_eq!(confined(&place, &format!("open {device}")).await, DENIED);
        }
        place.confinement.devices = vec![device.into()];
        assert_eq!(confined(&place, &format!("open {device}")).await, "yes");
        if place.closes(OpenPart::ReadFiles) {
            assert_eq!(confined(&place, &format!("open {}", file.display())).await, DENIED);
        }
    }

    #[test]
    fn it_ends_with_the_thread_that_started_it() {
        let mut place = Place::new();
        place.script("echo up\nread -r line");
        let args = place.args();
        let app = std::thread::spawn(move || {
            let mut child = std::process::Command::new(RELAY)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("the relay starts");
            let mut line = String::new();
            let output = child.stdout.take().expect("its output");
            BufReader::new(output).read_line(&mut line).expect("a line");
            assert_eq!(line, "up\n");
            child
        });
        let mut child = app.join().expect("the app's thread");
        // held open, so the script does not end by itself
        let input = child.stdin.take();
        let (sender, ended) = mpsc::channel();
        std::thread::spawn(move || sender.send(child.wait()));
        let status = ended.recv_timeout(HANG_MAX).expect("it ends").expect("its status");
        drop(input);
        assert_eq!(status.signal(), Some(9));
    }
}
