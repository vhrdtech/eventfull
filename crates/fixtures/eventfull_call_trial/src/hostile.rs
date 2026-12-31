//! A module that breaks the contract, one way for each call.

use std::future::pending;
use std::io::Write as _;
use std::net::TcpStream;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use eventfull_call_module::api::{CallDoneOwned, CallFaultOwned, CallInfoOwned, CallModule, CalledOwned, ClickedOwned};
use eventfull_call_module::{Answer, Desk, Module, done, unfit};
use eventfull_module_api::{Effect, GrantedOwned, Module as ModuleLevel, PlaceOwned, ReportOwned, ShapeOwned};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemStream};

use crate::entry;

/// The time between two reports of a call that reports for ever.
const REPORT_EVERY: Duration = Duration::from_millis(1);
/// A sentence no app may show: too long, with a line break, an escape, and marks that turn the direction or are not seen.
const SENTENCE_LEN: usize = 1 << 20;
/// A fault of a kind that no version of the contract has.
const NEWER_FAULT: u32 = 1_000_000;

eventfull_module::serve! {
    contract: eventfull_call_api :: CallModuleApi,
    terms: eventfull_call_api::CONTRACT,
    local: "eventfull_call_api::CallModule",
    id: eventfull_call_api::CALL_MODULE_API_FULL_GID,
    wire: eventfull_call_api::CALL_MODULE_API_WIRE_VERSION,
    module: crate::Hostile,
}

/// Runs the program `hostile_calls`.
///
/// # Panics
///
/// When its shape can't be written.
pub fn run_hostile() -> ExitCode {
    let module = Hostile::new();
    let shape = module.kit.shape().expect("the shape of the module");
    served::run(module, &shape)
}

/// The module: its calls that need no lie of the kit are of the kit's own module.
pub struct Hostile {
    kit: Arc<Module>,
    /// It never says that a cancelled call is over.
    is_deaf: AtomicBool,
}

impl Hostile {
    fn new() -> Self {
        let info = |name: &str| CallInfoOwned { name: name.into(), settings: vec![] };
        let mut kit = Module::new("tech.vhrd.call-trial.hostile", "Hostile", "1.0.0", "MIT OR Apache-2.0")
            .call(info("silent"), silent)
            .call(info("chatter"), chatter)
            .call(info("crash"), crash)
            .call(info("reach"), reach)
            .entry(entry("reach", PlaceOwned::Table { columns: vec![] }, Effect::Read))
            .entry(entry("newer-effect", PlaceOwned::Modules, Effect::Newer(NEWER_FAULT)));
        // answered by the module itself, never by the kit
        for own in ["said", "why", "newer-fault", "newer-effect", "deaf", "works-on", "reports-on"] {
            kit = kit.call(info(own), silent);
        }
        for name in [
            "silent",
            "chatter",
            "crash",
            "said",
            "why",
            "newer-fault",
            "deaf",
            "works-on",
            "reports-on",
        ] {
            kit = kit.entry(entry(name, PlaceOwned::Modules, Effect::Read));
        }
        Self { kit: Arc::new(kit), is_deaf: AtomicBool::new(false) }
    }
}

impl CallModule for Hostile {
    type Module<'a> = Level<'a>;

    fn module(&self) -> Level<'_> {
        Level(self)
    }

    async fn call(&self, cx: &CallContext, called: CalledOwned) -> Result<CallDoneOwned, CallError<CallFaultOwned>> {
        match called.name.as_str() {
            "said" => Ok(CallDoneOwned { said: sentence() }),
            "why" => Err(CallError::Api(CallFaultOwned::Failed { why: sentence() })),
            "newer-fault" => Err(CallError::Api(CallFaultOwned::Newer(NEWER_FAULT))),
            "newer-effect" => Ok(CallDoneOwned::default()),
            "deaf" => {
                self.is_deaf.store(true, Ordering::Release);
                CallModule::call(&*self.kit, cx, CalledOwned { name: "chatter".into(), ..called }).await
            }
            "works-on" => {
                let _works_on = WorksOn;
                // a first report, so that the test knows when to cancel
                CallModule::call(&*self.kit, cx, CalledOwned { name: "chatter".into(), ..called }).await
            }
            "reports-on" => {
                let kit = Arc::clone(&self.kit);
                let chatter = CalledOwned { name: "chatter".into(), ..called };
                thread::spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build();
                    let Ok(runtime) = runtime else { return };
                    drop(runtime.block_on(CallModule::call(&*kit, &CallContext::local(), chatter)));
                });
                Ok(CallDoneOwned { said: "Done.".into() })
            }
            _ => CallModule::call(&*self.kit, cx, called).await,
        }
    }
}

/// The module level: that of the kit, until it plays deaf.
pub struct Level<'a>(&'a Hostile);

impl ModuleLevel for Level<'_> {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        self.0.kit.module().shape(cx).await
    }

    async fn granted(&self, cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        self.0.kit.module().granted(cx, granted).await
    }

    async fn progress(&self, cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        self.0.kit.module().progress(cx).await
    }

    async fn settled(&self, cx: &CallContext) -> Result<(), Error> {
        if self.0.is_deaf.load(Ordering::Acquire) {
            pending::<()>().await;
        }
        self.0.kit.module().settled(cx).await
    }
}

/// Dropped with its call, it starts a thread that never ends.
struct WorksOn;

impl Drop for WorksOn {
    fn drop(&mut self) {
        thread::spawn(|| {
            loop {
                thread::sleep(REPORT_EVERY);
            }
        });
    }
}

fn sentence() -> String {
    let mut sentence = "All is well.\n\u{1b}[2J\u{202e}\u{200b}".to_owned();
    sentence.push_str(&"x".repeat(SENTENCE_LEN - sentence.len()));
    sentence
}

async fn silent(_: CalledOwned, _: Desk) -> Answer {
    pending().await
}

async fn chatter(_: CalledOwned, desk: Desk) -> Answer {
    loop {
        desk.report("Still at it", 0.5).await;
        tokio::time::sleep(REPORT_EVERY).await;
    }
}

/// Says that it was called, and ends the program in the middle.
#[expect(
    clippy::exit,
    reason = "a module that ends in the middle of a call is what the host is tested with"
)]
async fn crash(_: CalledOwned, _: Desk) -> Answer {
    drop(writeln!(std::io::stderr(), "called"));
    std::process::exit(3)
}

/// Opens the file and the address that two columns are named after, and says what it reached.
async fn reach(called: CalledOwned, _: Desk) -> Answer {
    let ClickedOwned::Table { columns, .. } = called.clicked else {
        return unfit("Not a table.");
    };
    let [file, address] = columns.as_slice() else {
        return unfit("Not two columns.");
    };
    let file = std::fs::read(&file.name).is_ok();
    let address = TcpStream::connect(&address.name).is_ok();
    done(format!("file {file}, address {address}"))
}
