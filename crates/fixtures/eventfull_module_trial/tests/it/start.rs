//! Starting a module (MOD-4).

use std::path::{Path, PathBuf};
use std::time::Duration;

use eventfull_module_api::{
    Contract, DeviceKind, DeviceOwned, GrantedOwned, Module, PermissionKindOwned, PermissionOwned, ReportOwned, ShapeOwned, Unfit, misleads,
};
use eventfull_module_host::{
    AllowList, EndReason, Ended, Grant, Grants, ModuleClient, ModuleFile, PersonsAct, Relay, Running, Standing, StartError, Started,
    Starter, clear_work, closes_files, read_module, start,
};
use eventfull_module_trial::{Mode, TrialClient, link, shape};
use eventfull_module_trial_api::{CONTRACT, Trialled, VERSION};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;
use tempfile::TempDir;
use wire_weaver::CallContext;
use wire_weaver::call::{Error, ItemStream};
use ww_version::WireVersion;

use crate::support::{HANG_MAX, HOSTILE, RELAY, TRIAL, granted, install, shape_file, variables};

/// Shorter than [HANG_MAX], for a module that is meant to be too late.
const SHORT: Duration = Duration::from_millis(300);

/// A module as it was read, and the list of the person who allowed it.
pub struct Allowed {
    list: AllowList,
    file: ModuleFile,
}

/// An installed module, the person's list with it, and an empty folder for the started ones.
pub struct Bench {
    /// Holds the installed module.
    _modules: TempDir,
    /// The installed program.
    pub program: PathBuf,
    work: TempDir,
    pub starter: Starter,
}

impl Bench {
    /// `program` installed, `mode` put in its file, with the shape file of `shape` beside it.
    pub fn new(program: &str, mode: Option<Mode>, shape: &ShapeOwned) -> Self {
        let (modules, program) = install("trial", program);
        if let Some(mode) = mode {
            mode.append(&program).expect("the mode in the program");
        }
        std::fs::write(shape_file(&program), shape.to_ww_bytes_owned().expect("a shape")).expect("the shape file");
        let work = tempfile::tempdir().expect("a folder for the started modules");
        let starter = Starter {
            relay: Relay { program: RELAY.into(), command: "relay".into() },
            work: work.path().to_owned(),
            memory_default: Bytes::new(1 << 30),
            memory_max: Bytes::new(1 << 30),
            start_max: HANG_MAX,
        };
        Self { _modules: modules, program, work, starter }
    }

    /// The module as the person allows it now, with all that the tests grant.
    pub fn allowed(&self) -> Allowed {
        self.allowed_with(granted())
    }

    /// The module as the person allows it now, with `grants`.
    fn allowed_with(&self, grants: Grants) -> Allowed {
        let file = read_module(&self.program).expect("a module");
        let mut list = AllowList::default();
        list.allow(PersonsAct::by_the_person(), &file, grants).expect("it can work with this");
        Allowed { list, file }
    }

    /// Starts `module` for `contract`.
    pub async fn start_as(&self, module: &Allowed, contract: &Contract) -> Result<Started<TrialClient>, StartError> {
        tokio::time::timeout(HANG_MAX * 2, start(&module.list, &module.file, contract, &self.starter, link))
            .await
            .expect("a start ends")
    }

    /// Allows and starts the module.
    pub async fn start(&self) -> Result<Started<TrialClient>, StartError> {
        self.start_as(&self.allowed(), &CONTRACT).await
    }

    /// Allows the module with `grants` and starts it.
    pub async fn start_with(&self, grants: Grants) -> Result<Started<TrialClient>, StartError> {
        self.start_as(&self.allowed_with(grants), &CONTRACT).await
    }

    /// The error of a start that must fail, after which nothing is left of it.
    async fn refused(&self, module: &Allowed, contract: &Contract) -> StartError {
        let error = error_of(self.start_as(module, contract).await);
        assert_eq!(self.left(), Vec::<PathBuf>::new(), "nothing is left after {error}");
        error
    }

    /// The folders of started modules that are there.
    pub fn left(&self) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.work.path()).expect("the work folder");
        entries.map(|entry| entry.expect("an entry").path()).collect()
    }
}

/// The error of a start that must fail.
fn error_of<C>(started: Result<Started<C>, StartError>) -> StartError {
    match started {
        Ok(started) => panic!("it must not start, and yet {:?} runs", started.running),
        Err(error) => error,
    }
}

/// Ends `running`, which must not hang.
pub async fn end(running: Running) -> Ended {
    tokio::time::timeout(HANG_MAX, running.end()).await.expect("an end ends")
}

/// Asks the module to do `order`.
pub async fn act(client: &TrialClient, order: &str) -> bool {
    Trialled::act(client, &CallContext::local(), order.into()).await.expect("an answer")
}

#[tokio::test]
async fn an_allowed_module_answers() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    let answer = running.call("ping", HANG_MAX, Trialled::ping(&client, &cx, 7)).await.expect("it runs");
    assert_eq!(answer.expect("an answer"), 7);
}

#[tokio::test]
async fn only_what_the_person_allows_now_is_started() {
    let mut needs = shape();
    for permission in &mut needs.needs.permissions {
        permission.required = matches!(permission.kind, PermissionKindOwned::TemporaryFiles(_));
    }
    let bench = Bench::new(TRIAL, None, &needs);
    let mut allowed = bench.allowed();
    // what an app looked at before says nothing about now
    assert!(matches!(allowed.list.standing(&allowed.file), Standing::Allowed(_)));
    allowed.list.take_back(&needs.module, &Grant::TemporaryFiles);
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::NotAllowed(standing) if matches!(**standing, Standing::Lacking { .. })),
        "{error:?}"
    );
    allowed.list.forget(&needs.module);
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::NotAllowed(standing) if matches!(**standing, Standing::New)),
        "{error:?}"
    );
    // read again after a change, it is refused before anything of it is copied
    let mut allowed = bench.allowed();
    Mode::Started.append(&bench.program).expect("another program");
    allowed.file = read_module(&bench.program).expect("a module");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::NotAllowed(standing) if matches!(**standing, Standing::Changed { .. })),
        "{error:?}"
    );
}

/// An app may keep its list behind a lock and let go of it before it waits.
#[tokio::test]
async fn the_list_is_asked_when_the_start_is_called() {
    let bench = Bench::new(TRIAL, None, &shape());
    let mut allowed = bench.allowed();
    let before = start(&allowed.list, &allowed.file, &CONTRACT, &bench.starter, link);
    allowed.list.forget(&shape().module);
    let after = start(&allowed.list, &allowed.file, &CONTRACT, &bench.starter, link);
    allowed
        .list
        .allow(PersonsAct::by_the_person(), &allowed.file, granted())
        .expect("it can work with this");
    drop(allowed);
    let after = tokio::time::timeout(HANG_MAX * 2, after).await.expect("a start ends");
    assert!(matches!(error_of(after), StartError::NotAllowed(_)));
    let before = tokio::time::timeout(HANG_MAX * 2, before).await.expect("a start ends");
    before.expect("it was allowed when it was called");
}

/// The trial module asks for 256 MiB.
const ASKED: Bytes<u64> = Bytes::new(256 << 20);

#[tokio::test]
async fn a_module_that_needs_more_memory_than_the_app_gives_is_not_started() {
    let mut needs = shape();
    for permission in &mut needs.needs.permissions {
        permission.required = matches!(permission.kind, PermissionKindOwned::Memory(_));
    }
    let mut bench = Bench::new(TRIAL, None, &needs);
    bench.starter.memory_max = Bytes::new(ASKED.get() - 1);
    let allowed = bench.allowed_with(Grants { memory: Some(ASKED), ..granted() });
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::TooLittle { missing } if *missing == [PermissionKindOwned::Memory(ASKED)]),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_module_is_told_only_the_memory_it_gets() {
    for (memory_max, is_told) in [(ASKED, true), (Bytes::new(ASKED.get() - 1), false)] {
        let mut bench = Bench::new(HOSTILE, None, &shape());
        bench.starter.memory_max = memory_max;
        let grants = Grants { memory: Some(ASKED), ..granted() };
        let Started { client, running, .. } = bench.start_with(grants).await.expect("it starts");
        assert!(act(&client, "granted").await);
        drop(client);
        let said = end(running).await.said;
        assert!(said.contains("granted TemporaryFiles"), "{said}");
        assert_eq!(said.contains("granted Memory"), is_told, "{memory_max:?}: {said}");
    }
}

#[tokio::test]
async fn a_program_changed_since_it_was_allowed_is_not_started() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let allowed = bench.allowed();
    // the same path, now with a program that would tell that it ran
    Mode::Started.append(&bench.program).expect("another program");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::Changed { program, cause: None } if *program == bench.program),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_shape_changed_since_it_was_allowed_is_not_started() {
    let bench = Bench::new(TRIAL, None, &shape());
    let allowed = bench.allowed();
    let mut other = shape();
    other.needs.permissions.clear();
    std::fs::write(shape_file(&bench.program), other.to_ww_bytes_owned().expect("a shape")).expect("the shape file");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(matches!(error, StartError::Changed { cause: None, .. }), "{error:?}");
}

#[tokio::test]
async fn a_shape_file_that_is_none_any_more_is_a_change_with_its_reason() {
    let bench = Bench::new(TRIAL, None, &shape());
    let allowed = bench.allowed();
    std::fs::write(shape_file(&bench.program), [0xFF; 9]).expect("the shape file");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(matches!(error, StartError::Changed { cause: Some(_), .. }), "{error:?}");
}

#[tokio::test]
async fn a_module_that_is_gone_is_not_started() {
    let bench = Bench::new(TRIAL, None, &shape());
    let allowed = bench.allowed();
    std::fs::remove_file(&bench.program).expect("the program removed");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(
        matches!(&error, StartError::Io { cause, .. } if cause.kind() == std::io::ErrorKind::NotFound),
        "{error:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_in_the_place_of_the_program_is_not_followed() {
    let bench = Bench::new(TRIAL, None, &shape());
    let allowed = bench.allowed();
    std::fs::remove_file(&bench.program).expect("the program removed");
    std::os::unix::fs::symlink(TRIAL, &bench.program).expect("a link");
    let error = bench.refused(&allowed, &CONTRACT).await;
    assert!(matches!(error, StartError::Io { .. }), "{error:?}");
}

#[tokio::test]
async fn a_contract_the_module_does_not_serve_starts_nothing() {
    let bench = Bench::new(TRIAL, None, &shape());
    let other = Contract::new("eventfull_other_api", VERSION, CONTRACT.answer_max);
    let error = bench.refused(&bench.allowed(), &other).await;
    assert!(
        matches!(error, StartError::Unfit(Unfit::NotServed { contract: "eventfull_other_api" })),
        "{error:?}"
    );
}

#[tokio::test]
async fn another_wire_line_names_the_side_to_update() {
    let line = VERSION.line.0;
    let newer = WireVersion::new(line + 1, 0);
    // the module is newer
    let mut said = shape();
    for served in &mut said.serves {
        served.wire = newer;
    }
    let bench = Bench::new(TRIAL, None, &said);
    let error = bench.refused(&bench.allowed(), &CONTRACT).await;
    assert!(
        matches!(error, StartError::Unfit(Unfit::WireLine { module, app }) if module == newer && app == VERSION),
        "{error:?}"
    );
    assert!(error.to_string().ends_with("update the app"), "{error}");
    // the app is newer
    let bench = Bench::new(TRIAL, None, &shape());
    let contract = Contract::new(CONTRACT.id, newer, CONTRACT.answer_max);
    let error = bench.refused(&bench.allowed(), &contract).await;
    assert!(
        matches!(error, StartError::Unfit(Unfit::WireLine { module, app }) if module == VERSION && app == newer),
        "{error:?}"
    );
    assert!(error.to_string().ends_with("update the module"), "{error}");
}

#[tokio::test]
async fn devices_need_a_contract_that_gives_them() {
    let mut asks = shape();
    asks.needs.permissions = vec![PermissionOwned {
        kind: PermissionKindOwned::Device(DeviceOwned { kind: DeviceKind::Serial, label: "Printer".into() }),
        required: false,
        reason: "To print".into(),
    }];
    let bench = Bench::new(TRIAL, None, &asks);
    let error = bench.refused(&bench.allowed(), &CONTRACT).await;
    assert!(
        matches!(error, StartError::Unfit(Unfit::Devices { contract }) if contract == CONTRACT.id),
        "{error:?}"
    );
    // with one, it is started: the honest program then says that it asks for none
    let error = bench.refused(&bench.allowed(), &CONTRACT.with_devices()).await;
    assert!(matches!(&error, StartError::Ended(ended) if ended.reason == EndReason::OtherShape), "{error:?}");
}

/// Linux ends a module with the thread that started it, so that must not be the caller's.
#[test]
fn a_module_outlives_the_thread_that_asked_for_it() {
    let bench = Bench::new(TRIAL, None, &shape());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
    let handle = runtime.handle();
    let started = std::thread::scope(|scope| scope.spawn(|| handle.block_on(bench.start())).join());
    let Started { client, running, .. } = started.expect("the thread ended well").expect("it starts");
    runtime.block_on(async {
        let cx = CallContext::local();
        let answer = running.call("ping", HANG_MAX, Trialled::ping(&client, &cx, 7)).await.expect("it still runs");
        assert_eq!(answer.expect("an answer"), 7);
        drop(client);
        let ended = end(running).await;
        assert_eq!(ended.reason, EndReason::Asked);
        assert!(ended.status.is_some_and(|status| status.success()), "no signal ended it: {ended:?}");
    });
}

#[tokio::test]
async fn a_module_gets_no_environment_and_an_empty_folder_of_its_own() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let folders = bench.left();
    let [folder] = folders.as_slice() else {
        panic!("one folder for one module: {folders:?}")
    };
    let work = folder.join("work");
    assert_eq!(std::fs::read_dir(&work).expect("its working folder").count(), 0);
    assert!(act(&client, "env").await);
    drop(client);
    let said = end(running).await.said;
    assert_eq!(variables(&said), Vec::<&str>::new());
    let at = said.lines().find_map(|line| line.strip_prefix("folder ")).expect("its folder");
    assert!(Path::new(at).ends_with(work.strip_prefix(bench.work.path()).expect("inside")), "{at}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_folders_of_a_module_are_closed_to_other_persons() {
    use std::os::unix::fs::PermissionsExt;

    let bench = Bench::new(TRIAL, None, &shape());
    let started = bench.start().await.expect("it starts");
    for folder in bench.left() {
        let mode = std::fs::metadata(&folder).expect("its folder").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    drop(started);
}

#[tokio::test]
async fn a_library_beside_the_program_is_not_taken_along() {
    let bench = Bench::new(TRIAL, None, &shape());
    let beside = bench.program.with_file_name("planted.dll");
    std::fs::write(&beside, "a planted library").expect("a file beside the program");
    let _started = bench.start().await.expect("it starts");
    let folders = bench.left();
    let [folder] = folders.as_slice() else {
        panic!("one folder for one module: {folders:?}")
    };
    let mut copied: Vec<_> = std::fs::read_dir(folder.join("program"))
        .expect("the folder of the copy")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    copied.sort();
    let name = bench.program.file_name().expect("a name").to_owned();
    let shape_name = shape_file(&bench.program).file_name().expect("a name").to_owned();
    assert_eq!(copied, [name, shape_name]);
}

#[tokio::test]
async fn an_app_that_starts_leaves_the_folders_of_a_running_one() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let folders = bench.left();
    // what a second app with the same folder does at its start
    assert_eq!(clear_work(&bench.starter.work).expect("the folder is read"), 0);
    assert_eq!(bench.left(), folders);
    let cx = CallContext::local();
    let answer = running.call("ping", HANG_MAX, Trialled::ping(&client, &cx, 7)).await.expect("it runs");
    assert_eq!(answer.expect("an answer"), 7);
}

#[tokio::test]
async fn a_program_that_ends_at_once_tells_why() {
    let bench = Bench::new(HOSTILE, Some(Mode::Exit), &shape());
    let error = bench.refused(&bench.allowed(), &CONTRACT).await;
    let StartError::Ended(ended) = &error else { panic!("{error:?}") };
    assert_eq!(ended.reason, EndReason::ByItself);
    assert!(ended.status.is_some_and(|status| !status.success()), "{ended:?}");
    assert!(ended.said.contains("asked to end before it serves"), "{ended:?}");
}

#[tokio::test]
async fn a_module_that_never_answers_is_ended_in_time() {
    let mut bench = Bench::new(HOSTILE, Some(Mode::Silent), &shape());
    bench.starter.start_max = SHORT;
    let error = bench.refused(&bench.allowed(), &CONTRACT).await;
    let expected = EndReason::OutOfTime { call: "shape", limit: SHORT };
    assert!(matches!(&error, StartError::Ended(ended) if ended.reason == expected), "{error:?}");
}

#[tokio::test]
async fn a_module_that_says_something_else_than_its_file_is_ended() {
    let bench = Bench::new(HOSTILE, Some(Mode::OtherShape), &shape());
    let error = bench.refused(&bench.allowed(), &CONTRACT).await;
    assert!(matches!(&error, StartError::Ended(ended) if ended.reason == EndReason::OtherShape), "{error:?}");
}

#[tokio::test]
async fn a_client_that_fails_is_told_with_the_end_of_its_module() {
    let bench = Bench::new(TRIAL, None, &shape());
    let failing = |config| async move {
        let connected = link(config).await?;
        drop(connected);
        Err::<TrialClient, _>("no such client".into())
    };
    let allowed = bench.allowed();
    let error = error_of(start(&allowed.list, &allowed.file, &CONTRACT, &bench.starter, failing).await);
    let StartError::Connect { cause, ended } = &error else {
        panic!("{error:?}")
    };
    assert_eq!(cause.to_string(), "no such client");
    assert_eq!(ended.reason, EndReason::Asked);
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn what_a_client_fails_with_is_shown_cleaned_and_cut() {
    let bench = Bench::new(TRIAL, None, &shape());
    let raw = format!("fine\u{1b}[2J\r\n\u{202e}exe.\u{200b}{}", "x".repeat(10_000));
    let failing = |config| async move {
        drop(link(config).await?);
        Err::<TrialClient, _>(std::io::Error::other(raw).into())
    };
    let allowed = bench.allowed();
    let error = error_of(start(&allowed.list, &allowed.file, &CONTRACT, &bench.starter, failing).await);
    let cause = std::error::Error::source(&error).expect("what the client said");
    assert!(cause.source().is_none(), "the raw error is not handed out");
    for text in [cause.to_string(), format!("{cause:?}"), error.to_string(), format!("{error:?}")] {
        assert!(!text.chars().any(misleads), "{text:?}");
        assert!(text.len() < 2_000, "{} bytes", text.len());
    }
    assert!(cause.to_string().starts_with("fine [2J"), "{cause}");
}

/// Linux and Windows close the person's files, macOS does not.
#[tokio::test]
async fn a_module_the_system_does_not_confine_needs_the_word_of_the_person() {
    let bench = Bench::new(TRIAL, None, &shape());
    let unasked = bench.allowed_with(Grants { unprotected: false, ..granted() });
    assert!(closes_files() || !cfg!(windows), "a container closes them");
    if closes_files() {
        assert_ne!(std::env::consts::OS, "macos");
        bench.start_as(&unasked, &CONTRACT).await.expect("the system confines it");
        return;
    }
    bench.start().await.expect("the person said so");
    // refused before a file of it is read
    std::fs::remove_file(&bench.program).expect("the program removed");
    let error = error_of(bench.start_as(&unasked, &CONTRACT).await);
    assert!(matches!(&error, StartError::Unprotected { open } if !open.is_empty()), "{error:?}");
}

/// A client whose module does not take what it was granted.
struct Refusing {
    client: TrialClient,
    /// It says so. Else it never answers.
    answers: bool,
}

impl ModuleClient for Refusing {
    type Level<'a> = &'a Self;

    fn level(&self) -> &Self {
        self
    }
}

impl Module for Refusing {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        Module::shape(&self.client.level(), cx).await
    }

    async fn granted(&self, _cx: &CallContext, _granted: GrantedOwned) -> Result<(), Error> {
        if !self.answers {
            std::future::pending::<()>().await;
        }
        Err(Error::denied("not these"))
    }

    async fn progress(&self, cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        Module::progress(&self.client.level(), cx).await
    }

    async fn settled(&self, cx: &CallContext) -> Result<(), Error> {
        Module::settled(&self.client.level(), cx).await
    }
}

/// Starts the honest module with a client that is [Refusing].
async fn start_refusing(bench: &Bench, answers: bool) -> StartError {
    let connect = |config| async move { Ok(Refusing { client: link(config).await?, answers }) };
    let allowed = bench.allowed();
    let started = start(&allowed.list, &allowed.file, &CONTRACT, &bench.starter, connect);
    let error = error_of(tokio::time::timeout(HANG_MAX * 2, started).await.expect("a start ends"));
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
    error
}

#[tokio::test]
async fn a_module_that_refuses_its_grants_is_ended() {
    let bench = Bench::new(TRIAL, None, &shape());
    let error = start_refusing(&bench, true).await;
    assert!(matches!(&error, StartError::Connect { ended, .. } if ended.reason == EndReason::Asked), "{error:?}");
}

#[tokio::test]
async fn a_module_that_never_takes_its_grants_is_ended_in_time() {
    let mut bench = Bench::new(TRIAL, None, &shape());
    let mut limit = SHORT;
    let named = loop {
        bench.starter.start_max = limit;
        let error = start_refusing(&bench, false).await;
        let StartError::Ended(ended) = &error else { panic!("{error:?}") };
        match ended.reason {
            // a busy PC: it needs longer to say its shape
            EndReason::OutOfTime { call: "shape", .. } if limit < HANG_MAX => limit *= 2,
            _ => break ended.reason.clone(),
        }
    };
    assert_eq!(named, EndReason::OutOfTime { call: "granted", limit });
}

#[test]
fn an_error_shows_no_character_of_a_path_that_misleads() {
    let error = StartError::Changed { program: "folder/a\u{202e}exe.txt\u{1b}[2J".into(), cause: None };
    let text = error.to_string();
    assert!(!text.contains(['\u{202e}', '\u{1b}']), "{text:?}");
}
