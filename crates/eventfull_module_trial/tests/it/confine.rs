//! What a confined program can reach (MOD-5).
//!
//! What a system can't close it says itself, in [stays_open]: each refusal is asserted only where that says closed.
#![cfg(unix)]

use std::ffi::OsString;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use eventfull_module_host::{Confinement, OpenPart, client_config, stays_open};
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
        let (modules, program) = install("trial", HOSTILE);
        // a rule holds for the real folder, and a temporary one may be behind a link
        let program = program.canonicalize().expect("the program's path");
        let person = tempfile::tempdir().expect("the person's folder");
        let work = tempfile::tempdir().expect("a working folder");
        let confinement = Confinement {
            memory: Some(MEMORY),
            read: vec![program.parent().expect("its folder").to_owned()],
            write: vec![work.path().to_owned()],
            network: false,
            devices: false,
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
        if self.confinement.network {
            args.push("--network".into());
        }
        if self.confinement.devices {
            args.push("--devices".into());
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
    assert!(!String::from_utf8_lossy(&text).contains("f00d-token"));
}

#[tokio::test]
async fn an_unknown_argument_is_refused_before_anything_starts() {
    let place = Place::new();
    let mut args = place.args();
    args.insert(1, "--gpu".into());
    let (code, said) = refused(args).await;
    assert_eq!(code, Some(1));
    assert!(said.contains("--gpu"), "{said}");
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
    use std::os::unix::process::ExitStatusExt;
    use std::sync::mpsc;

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
        let id = module.child.id().expect("it runs");
        let limits = std::fs::read_to_string(format!("/proc/{id}/limits")).expect("its limits");
        let limit = |name: &str| {
            let line = limits.lines().find_map(|line| line.strip_prefix(name)).expect("the limit");
            line.split_whitespace().take(2).map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(limit("Max core file size"), ["0", "0"]);
        assert_eq!(limit("Max open files"), ["256", "256"]);
    }

    #[tokio::test]
    async fn a_program_it_starts_is_confined_too_in_a_session_of_its_own_as_well() {
        let mut place = Place::new();
        let secret = place.secret();
        let try_read = format!("if read -r line < '{}'; then echo \\$0 read; else echo \\$0 refused; fi", secret.display());
        place.script(&format!("sh -c \"{try_read}\" child\nsetsid -w sh -c \"{try_read}\" detached"));
        let said = place.output().await;
        if place.closes(OpenPart::ReadFiles) {
            assert!(said.contains("child refused") && !said.contains("read"), "{said}");
            assert!(place.closes(OpenPart::Detached) || said.contains("detached refused"), "{said}");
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

    #[tokio::test]
    async fn devices_do_not_open_shared_memory_of_other_programs() {
        let mut place = Place::new();
        place.confinement.devices = true;
        let shared = tempfile::tempdir_in("/dev/shm").expect("a folder in shared memory");
        let file = shared.path().join("shared");
        std::fs::write(&file, "dear").expect("a shared file");
        let module = place.start().await;
        if place.closes(OpenPart::ReadFiles) {
            assert!(!module.act_on("read", &file).await);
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
