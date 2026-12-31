//! What a module sends, as bytes nobody vouches for: the bodies of the fuzz targets `module-shape` and `module-answers`, whose
//! seeds are replayed as tests.
//!
//! An input is either the bytes themselves or a list of edits of what the honest module sends. An edit reaches what random bytes
//! never pass, such as the link setup with its token.
//!
//! | Bytes | What they are |
//! |---|---|
//! | 1 | flags: bit 0 the rest is the bytes themselves, bit 1 the module's output stays open after its last byte |
//! | 2 | an edit: how many bytes pass before it, little endian |
//! | 1 | what it does, by its two lowest bits: 0 set, 1 insert, 2 drop, 3 end |
//! | 1 | the byte set, or how many bytes are inserted or dropped |
//! | n | the bytes inserted |
//!
//! Edits follow each other. Bytes can be inserted after the last one too. No input at all is the honest module.

use std::cell::Cell;
use std::future::pending;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use eventfull_module::Described;
use eventfull_module_api::{
    ARGUMENTS_MAX, GrantedOwned, HELP_MAX, LABEL_MAX, MENU_ENTRIES_MAX, Module, REPORT_MAX, ReportOwned, RunsOwned, Shape, ShapeOwned,
    misleads,
};
use eventfull_module_host::{GroupModel, Layer, LayerText, ShownReport, Source, client_config, menu_entries};
use eventfull_module_trial_api::{CONTRACT, TRIAL_FULL_GID, TRIAL_WIRE_VERSION, Taken, Trialled};
use exact_units::{Millis, Ppm};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio_util::compat::TokioAsyncReadCompatExt;
use toml_edit::{DocumentMut, Table};
use wire_weaver::{
    CallContext, Peer,
    call::{Error, ItemSource, ItemStream, next_item},
    shrink_wrap::tail_bytes::TailBytesOwned,
};
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_client::{ClientConfig, WwClient};
use wire_weaver_server::byte_stream::{PreambleFraming, handed_in, listen};
use wire_weaver_server::{Backend, Connection, Pumps, Server, Serves, ServesSinks};
use ww_client_server::COMPACT_VERSION;
use ww_device::LinkConfig;
use ww_self::ValueOwned;

use crate::{Counted, TrialClient, connect, shape, work};

/// The calls made of a module.
const CALLS: usize = 8;
/// The flag of an input that is the bytes themselves.
const RAW: u8 = 1;
/// The flag of an output that stays open.
const STAYS_OPEN: u8 = 2;
/// The bytes a pipe holds.
const PIPE_LEN: usize = 64 << 10;
/// How long the link may take to come up, in the runtime's own time.
const SETUP_MAX: Duration = Duration::from_secs(2);
/// How long the report may take to come, in the runtime's own time. A client can't know that one was lost.
const REPORT_WAIT_MAX: Duration = Duration::from_secs(10);
/// Past every time limit of the client in all its calls, in the runtime's own time: nothing would ever wake it.
const HANG_MAX: Duration = Duration::from_secs(600);
/// The bytes asked of the module.
const FILL_LEN: u32 = 1000;
/// What each of them is.
const FILL: u8 = 0x55;
/// The order that has the module report once.
const REPORTS: &str = "report";
/// What the module reports: as long as a report may be, to give edits room.
const REPORT: &str = match str::from_utf8(&[b'r'; REPORT_MAX]) {
    Ok(text) => text,
    Err(_) => "",
};
/// The steps of the work that is given up, and the time each takes. It ends soon also when nobody gives it up: the runtime's own
/// time stands still while it runs.
const GIVEN_UP: (u16, Millis<u32>) = (50, Millis::new(1));
/// Longer than the kit holds a report back after the one before it, in the runtime's own time.
const REPORT_HELD_MAX: Duration = Duration::from_millis(100);
/// The number the module gives back.
const PING: u32 = 7;
/// Settings laid over whatever group a shape has.
const SETTINGS: &str = r#"{"separator": ";", "digits": 3, "header": null, "ending": "CrLf", "other": {"rows": [1, -2, 0.5]}}"#;

/// The same in the settings file of a program.
const SETTINGS_TOML: &str =
    "# by hand\nseparator = \";\" # as the other tools\ndigits = 3\nending = \"CrLf\"\nother = { rows = [1, -2, 0.5] }\n";

/// What came of an input as a shape file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    /// It is a shape.
    pub shape: bool,
    /// The settings groups whose model could be read.
    pub models: usize,
    /// The merges that gave settings, two for each model.
    pub merged: usize,
    /// The menu entries, those that are off included.
    pub entries: usize,
    /// The times merged settings were written, three for each merge: anew, over a text and over a table of the person.
    pub written: usize,
    /// The edits done. One past the end of the shape is not done.
    pub edits: usize,
}

/// Reads `input` as a shape file with its menu entries, then the model of each settings group, merges settings over it and writes them
/// back, anew and over what the person has.
///
/// # Panics
///
/// The two readers of a shape differ, a menu entry is not fit to be shown, or an error has no text: what the fuzz target looks
/// for.
pub fn settings(input: &[u8]) -> Settings {
    let (bytes, edits) = shape_bytes(input);
    let mut seen = Settings { edits, ..Settings::default() };
    if let Err(error) = Shape::read(&bytes) {
        assert!(!error.to_string().is_empty(), "{error:?} says nothing");
        return seen;
    }
    seen.shape = true;
    let shape = ShapeOwned::from_ww_bytes_owned(&bytes).expect("a shape the host reads is one for the app too");
    seen.entries = entries(&shape);
    let layer = Layer { source: Source::Use, text: LayerText::Json(SETTINGS) };
    let table = SETTINGS_TOML.parse::<DocumentMut>().expect("the settings are TOML");
    for group in &shape.groups {
        let model = match GroupModel::read(group) {
            Ok(model) => model,
            Err(error) => {
                assert!(!error.to_string().is_empty(), "{error:?} says nothing");
                continue;
            }
        };
        seen.models += 1;
        for layers in [&[][..], &[layer]] {
            match model.merge(layers) {
                Ok(merged) => {
                    seen.merged += 1;
                    seen.written += written(&model, &merged.value, table.as_table());
                }
                Err(error) => assert!(!error.to_string().is_empty(), "{error:?} says nothing"),
            }
        }
    }
    seen
}

/// The number of menu entries of `shape`.
///
/// # Panics
///
/// One is not fit to be shown.
fn entries(shape: &ShapeOwned) -> usize {
    assert!(shape.entries.len() <= MENU_ENTRIES_MAX, "{} menu entries", shape.entries.len());
    for shown in menu_entries(shape) {
        let entry = shown.entry;
        for (text, max) in [(&entry.label, LABEL_MAX), (&entry.help, HELP_MAX)] {
            assert!(!text.trim().is_empty(), "{entry:?} has an empty text");
            assert!(text.len() <= max, "{entry:?} has a text that is too long");
            assert!(!text.contains(misleads), "{entry:?} misleads");
        }
        if let RunsOwned::Host { arguments, .. } = &entry.runs {
            assert!(arguments.len() <= ARGUMENTS_MAX, "{entry:?} has long arguments");
        }
        match shown.off {
            Some(why) => assert!(!why.to_string().is_empty(), "{why:?} says nothing"),
            None => assert!(!shown.places.is_empty(), "{entry:?} is nowhere"),
        }
    }
    shape.entries.len()
}

/// Writes `value` anew, over [SETTINGS] and over `table`. How many of the three worked.
fn written(model: &GroupModel, value: &ValueOwned, table: &Table) -> usize {
    let below = model.defaults();
    let all = [
        model.write_json(None, below, value).map(drop),
        model.write_json(Some(SETTINGS), below, value).map(drop),
        model.write_toml(&mut table.clone(), below, value),
    ];
    for error in all.iter().filter_map(|written| written.as_ref().err()) {
        assert!(!error.to_string().is_empty(), "{error:?} says nothing");
    }
    all.iter().filter(|written| written.is_ok()).count()
}

/// The shape file `input` stands for, and the number of edits done.
fn shape_bytes(input: &[u8]) -> (Vec<u8>, usize) {
    let (flags, rest) = input.split_first().unwrap_or((&0, &[]));
    if flags & RAW != 0 {
        return (rest.to_vec(), 0);
    }
    let honest = shape().to_ww_bytes_owned().expect("the honest shape has a wire form");
    let mut edited = vec![];
    let mut tampering = Tampering::new(rest);
    tampering.pass(&honest, &mut edited);
    (edited, tampering.done)
}

/// What came of an input as the output of a module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Answers {
    /// The link came up and a shape was answered.
    pub linked: bool,
    /// The shape was the honest one.
    pub honest: bool,
    /// The calls answered, of eight. One that reports is answered when its report came too, and one given up when the module said
    /// that its work is over.
    pub answered: usize,
    /// The answers that are those of the honest module.
    pub right: usize,
    /// The edits done. One past the last byte the module sent is not done.
    pub edits: usize,
}

/// Takes `input` as the output of a module: connects the client of the trial contract to it in memory and calls.
///
/// No process is started. The runtime's time runs ahead when nothing moves, so a wait takes no time and a hang shows at once. It
/// stands still while the module works on a thread of its own, which is short.
///
/// # Errors
///
/// The client hangs: neither an answer nor an error came.
///
/// # Panics
///
/// The system gives no runtime, or the host would show a report that is not fit for it.
pub fn answers(input: &[u8]) -> Result<Answers, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a runtime of one thread");
    runtime.block_on(async {
        let (flags, rest) = input.split_first().unwrap_or((&0, &[]));
        // the host writes into the first pipe and reads from the second
        let (host_input, module_input) = duplex(PIPE_LEN);
        let (module_output, host_output) = duplex(PIPE_LEN);
        let config = client_config(TrialClient::default_config(), &CONTRACT, "fuzz", host_output, host_input, SETUP_MAX);
        let stays_open = flags & STAYS_OPEN != 0;
        let edits = Cell::new(0);
        let module = async {
            if flags & RAW != 0 {
                say(rest, module_input, module_output, stays_open).await;
            } else {
                let (server_output, tampered) = duplex(PIPE_LEN);
                tokio::join!(serve(module_input, server_output), tamper(rest, tampered, module_output, stays_open, &edits));
            }
            pending::<()>().await;
        };
        tokio::select! {
            seen = tokio::time::timeout(HANG_MAX, call(config)) => seen
                .map(|seen| Answers { edits: edits.get(), ..seen })
                .map_err(|elapsed| format!("the client hangs: {elapsed}")),
            () = module => Err("the module's side ended".into()),
        }
    })
}

/// What a host does with a module: connects, asks for the shape and calls.
async fn call(config: ClientConfig) -> Answers {
    let Ok((client, said)) = connect(config).await else {
        return Answers::default();
    };
    let cx = CallContext::local();
    let filled = vec![FILL; usize::try_from(FILL_LEN).unwrap_or(0)];
    let module = Trialled::module(&client);
    let granted = GrantedOwned {
        permissions: shape().needs.permissions.into_iter().map(|asked| asked.kind).collect(),
    };
    let mut reports = None;
    // whether each answer is the right one, if there is an answer
    let calls: [Option<bool>; CALLS] = [
        Trialled::ping(&client, &cx, PING).await.ok().map(|value| value == PING),
        Module::granted(&module, &cx, granted).await.ok().map(|()| true),
        Trialled::fill(&client, &cx, FILL_LEN).await.ok().map(|bytes| bytes == filled),
        Trialled::act(&client, &cx, "nothing".into()).await.ok().map(|worked| !worked),
        async {
            // one stream for all calls that report
            reports = Some(Module::progress(&module, &cx).await.ok()?);
            reported(&client, &cx, &mut reports).await
        }
        .await,
        Module::settled(&module, &cx).await.ok().map(|()| true),
        async { worked(&client, &cx, &mut reports).await }.await,
        async { given_up(&client, &cx, &mut reports).await }.await,
    ];
    Answers {
        linked: true,
        honest: said == shape(),
        answered: calls.iter().flatten().count(),
        right: calls.iter().flatten().filter(|right| **right).count(),
        edits: 0,
    }
}

/// Has the module report once beside a call. Whether the report is the right one. `None` when the call or the report fails.
async fn reported(client: &TrialClient, cx: &CallContext, reports: &mut Option<ItemStream<ReportOwned>>) -> Option<bool> {
    Trialled::act(client, cx, REPORTS.into()).await.ok()?;
    Some(next_shown(reports).await? == ShownReport { text: REPORT.to_owned(), done: None })
}

/// Has the module do long work of one step. Whether its answer and its report are the right ones. `None` when one of them fails.
async fn worked(client: &TrialClient, cx: &CallContext, reports: &mut Option<ItemStream<ReportOwned>>) -> Option<bool> {
    let steps = Trialled::work(client, cx, 1, Millis::new(0)).await.ok()?;
    let right = ShownReport { text: "Step 1 of 1".into(), done: Some(Ppm::new(1_000_000)) };
    Some(next_shown(reports).await? == right && steps == 1)
}

/// Gives up long work after its first report, and asks whether it is over. Whether the report is one of that work. `None` when the
/// report or that answer fails.
async fn given_up(client: &TrialClient, cx: &CallContext, reports: &mut Option<ItemStream<ReportOwned>>) -> Option<bool> {
    // so that the first report goes out at once
    tokio::time::sleep(REPORT_HELD_MAX).await;
    let (steps, pause) = GIVEN_UP;
    let report = {
        // dropped with this block, which cancels it
        let mut work = pin!(Trialled::work(client, cx, steps, pause));
        tokio::select! {
            biased;
            report = next_report(reports) => shown(report?),
            // the report was lost
            _ = &mut work => return None,
        }
    };
    Module::settled(&Trialled::module(client), cx).await.ok()?;
    Some(report.text.starts_with("Step ") && report.text.ends_with(&format!(" of {steps}")) && report.done.is_some())
}

/// The next report as the host shows it. `None` when none comes.
async fn next_shown(reports: &mut Option<ItemStream<ReportOwned>>) -> Option<ShownReport> {
    let report = tokio::time::timeout(REPORT_WAIT_MAX, next_report(reports)).await;
    Some(shown(report.ok()??))
}

/// The next report. `None` once the stream ended or failed: as in the host it is dropped then, for it must not be asked again.
async fn next_report(reports: &mut Option<ItemStream<ReportOwned>>) -> Option<ReportOwned> {
    let report = next_item(reports.as_mut()?).await;
    if let Some(Ok(report)) = report {
        return Some(report);
    }
    *reports = None;
    None
}

/// `report` as the host shows it.
///
/// # Panics
///
/// It is not fit to be shown.
fn shown(report: ReportOwned) -> ShownReport {
    let shown = ShownReport::of(report);
    assert!(shown.text.len() <= REPORT_MAX, "{shown:?} is too long");
    assert!(!shown.text.contains(|c: char| c.is_control() || misleads(c)), "{shown:?} misleads");
    assert!(shown.done.is_none_or(|done| done <= Ppm::new(1_000_000)), "{shown:?} is more than all");
    shown
}

/// Writes `bytes` whatever the host says.
async fn say(bytes: &[u8], mut input: DuplexStream, mut output: DuplexStream, stays_open: bool) {
    // a host that had enough closes its end
    drop(output.write_all(bytes).await);
    if stays_open {
        // reads on, so the host is never held up, until the host leaves
        drop(tokio::io::copy(&mut input, &mut tokio::io::sink()).await);
    }
}

/// Passes what comes from `from` on to `to`, with the edits of `edits`, and counts those in `done`.
async fn tamper(edits: &[u8], mut from: DuplexStream, mut to: DuplexStream, stays_open: bool, done: &Cell<usize>) {
    let mut tampering = Tampering::new(edits);
    let (mut read, mut passed) = (vec![0; PIPE_LEN], vec![]);
    while let Ok(len @ 1..) = from.read(&mut read).await {
        passed.clear();
        tampering.pass(read.get(..len).unwrap_or_default(), &mut passed);
        done.set(tampering.done);
        if to.write_all(&passed).await.is_err() {
            return;
        }
        if tampering.ended {
            break;
        }
    }
    if stays_open {
        pending::<()>().await;
    }
}

/// Serves the honest module on one connection until it ends.
async fn serve(input: DuplexStream, output: DuplexStream) {
    let (mut streams, incoming) = handed_in(1);
    let stream = tokio::io::join(input, output).compat();
    streams.serve_stream(stream, Peer::Unknown).await.expect("the listener is there");
    // one connection, no more
    drop(streams);
    let clock = TokioClock::new();
    let listener = listen(incoming, PreambleFraming::new("fuzz", CONTRACT.message_max()), clock);
    let link = LinkConfig::new(TRIAL_FULL_GID, TRIAL_WIRE_VERSION, api_impl::api_hash(), api_impl::image_facts(), COMPACT_VERSION);
    let module = Arc::new(Honest { module: Described::new(shape()), counted: Counted::default() });
    let make = move |connection: &Connection| Served { module: Arc::clone(&module), pumps: connection.pumps.clone() };
    let Ok(()) = Server::new(clock).serve(link, listener, make, pending::<()>()).await;
}

/// A module that does what it should.
pub struct Honest {
    module: Described,
    counted: Counted,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and these answers are at hand"
)]
impl Trialled for Honest {
    type Module<'a> = &'a Described;

    fn module(&self) -> &Described {
        &self.module
    }

    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, Error> {
        Ok(value)
    }

    async fn act(&self, _cx: &CallContext, order: String) -> Result<bool, Error> {
        if order == REPORTS {
            self.module.report(ReportOwned { text: REPORT.to_owned(), done: None });
        }
        Ok(false)
    }

    async fn fill(&self, _cx: &CallContext, len: u32) -> Result<Vec<u8>, Error> {
        Ok(vec![FILL; usize::try_from(len).unwrap_or(0)])
    }

    async fn work(&self, _cx: &CallContext, steps: u16, pause: Millis<u32>) -> Result<u16, Error> {
        work(&self.module, steps, pause).await;
        Ok(steps)
    }

    async fn take(&self, _cx: &CallContext, items: ItemSource<TailBytesOwned>) -> Result<(), Error> {
        self.counted.take(items).await;
        Ok(())
    }

    async fn taken(&self, _cx: &CallContext) -> Result<Taken, Error> {
        Ok(self.counted.taken())
    }
}

/// The server of the one connection.
pub struct Served {
    module: Arc<Honest>,
    pumps: Pumps,
}

impl Serves for Served {
    type Service = Honest;
    type Pumps = Pumps;

    fn service(&self) -> &Honest {
        &self.module
    }

    fn pumps(&self) -> &Pumps {
        &self.pumps
    }
}

impl ServesSinks for Served {
    type Handle = Arc<Honest>;

    fn service_handle(&self) -> Arc<Honest> {
        Arc::clone(&self.module)
    }
}

impl Backend for Served {}

/// The generated server.
#[expect(clippy::unused_async_trait_impl, reason = "generated: a call without an answer waits for nothing")]
mod api_impl {
    wire_weaver::ww_codegen!(
        eventfull_module_trial_api :: Trial for super::Served,
        server = true,
        serve_trait = "eventfull_module_trial_api::Trialled",
    );
}

/// What an edit does.
#[derive(Debug, Clone, Copy)]
enum Does<'d> {
    /// The next byte becomes this one.
    Set(u8),
    /// These bytes come before the next one.
    Insert(&'d [u8]),
    /// So many bytes are left out.
    Drop(u8),
    /// Nothing comes any more.
    End,
}

/// The edits of an input, applied as the bytes pass.
struct Tampering<'d> {
    /// The edits not read yet.
    rest: &'d [u8],
    /// The next edit, and how many bytes pass before it.
    next: Option<(u16, Does<'d>)>,
    /// Bytes still to leave out.
    dropping: u8,
    /// Nothing passes any more.
    ended: bool,
    /// The edits done.
    done: usize,
}

impl<'d> Tampering<'d> {
    /// The edits of `edits`.
    fn new(edits: &'d [u8]) -> Self {
        let mut tampering = Self { rest: edits, next: None, dropping: 0, ended: false, done: 0 };
        tampering.next = tampering.read();
        tampering
    }

    /// The next edit of the input. `None` at its end, a last edit cut short among it.
    fn read(&mut self) -> Option<(u16, Does<'d>)> {
        let ([low, high, does, value], rest) = self.rest.split_first_chunk::<4>()?;
        self.rest = rest;
        let does = match does % 4 {
            0 => Does::Set(*value),
            1 => {
                let (inserted, rest) = rest.split_at(rest.len().min(usize::from(*value)));
                self.rest = rest;
                Does::Insert(inserted)
            }
            2 => Does::Drop(*value),
            _ => Does::End,
        };
        Some((u16::from_le_bytes([*low, *high]), does))
    }

    /// Passes `bytes` on to `out`. What is to be inserted after the last of them, or an end there, does not wait for another byte:
    /// none may come.
    fn pass(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        for byte in bytes {
            if let Some(byte) = self.pass_byte(*byte, out) {
                out.push(byte);
            }
        }
        while !self.ended
            && self.dropping == 0
            && let Some((0, does)) = self.next
        {
            match does {
                Does::Insert(inserted) => out.extend_from_slice(inserted),
                Does::End => self.ended = true,
                // these need a byte
                Does::Set(_) | Does::Drop(_) => return,
            }
            self.did();
        }
    }

    /// Counts the edit just done and takes the next one.
    fn did(&mut self) {
        self.done += 1;
        self.next = self.read();
    }

    /// Does the edits due before `byte`. Gives what becomes of it.
    fn pass_byte(&mut self, mut byte: u8, out: &mut Vec<u8>) -> Option<u8> {
        while !self.ended {
            if self.dropping > 0 {
                self.dropping -= 1;
                return None;
            }
            match &mut self.next {
                None => return Some(byte),
                Some((skip @ 1.., _)) => {
                    *skip -= 1;
                    return Some(byte);
                }
                Some((0, does)) => {
                    match does {
                        Does::Set(value) => byte = *value,
                        Does::Insert(inserted) => out.extend_from_slice(inserted),
                        Does::Drop(count) => self.dropping = *count,
                        Does::End => self.ended = true,
                    }
                    self.did();
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edit of the input: after `skip` bytes, what it does and its value.
    fn edit(skip: usize, does: u8, value: u8) -> Vec<u8> {
        let [low, high] = u16::try_from(skip).expect("a shape is short").to_le_bytes();
        vec![0, low, high, does, value]
    }

    #[test]
    fn bytes_can_be_added_after_the_last_one() {
        let (honest, none) = shape_bytes(&[]);
        assert_eq!(none, 0);
        let mut input = edit(honest.len(), 1, 2);
        input.extend([0xAB, 0xCD]);
        let longer = [&honest[..], &[0xAB, 0xCD]].concat();
        assert_eq!(shape_bytes(&input), (longer, 1));
    }

    #[test]
    fn an_edit_past_the_end_is_not_counted() {
        let (honest, _) = shape_bytes(&[]);
        for does in 0..4 {
            assert_eq!(shape_bytes(&edit(honest.len() + 1, does, 1)), (honest.clone(), 0), "{does}");
        }
        // there is no byte to set or to leave out
        for does in [0, 2] {
            assert_eq!(shape_bytes(&edit(honest.len(), does, 1)), (honest.clone(), 0), "{does}");
        }
    }

    #[test]
    fn edits_do_not_depend_on_how_the_bytes_are_split() {
        // set and insert at the third byte, drop the next but one and its follower, insert after another
        let edits = [2, 0, 0, b'S', 0, 0, 1, 1, b'I', 1, 0, 2, 2, 1, 0, 1, 1, b'E'];
        let bytes = b"abcdefg";
        let mut whole = vec![];
        Tampering::new(&edits).pass(bytes, &mut whole);
        for at in 0..=bytes.len() {
            let (mut tampering, mut split) = (Tampering::new(&edits), vec![]);
            let (before, after) = bytes.split_at(at);
            tampering.pass(before, &mut split);
            tampering.pass(after, &mut split);
            assert_eq!(split, whole, "split at {at}");
        }
    }
}
