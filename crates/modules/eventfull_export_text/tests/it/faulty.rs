//! Modules that answer against the contract: the export ends, and no file of it stays.

use eventfull_export_host::{ExportError, Exporter, Source};
use eventfull_export_module::{Module, NoFeed};
use eventfull_export_module::api::{
    BlockOwned, ExportErrorOwned, ExportModule, FilePlanOwned, JobId, LossKind, LossOwned, NextOwned, PieceOwned, Place, RequestOwned,
    SENTENCE_MAX, STEP_BYTES_MAX, StepOwned, VerdictOwned,
};
use eventfull_export_testkit::{every_kind, on};
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::{csv, module};

/// The text module with its answers changed.
struct Twisted {
    honest: Module,
    verdict: fn(&mut VerdictOwned),
    written: fn(&mut StepOwned),
    finished: fn(&mut StepOwned),
    taken: Option<fn() -> StepOwned>,
}

type Answer<T> = Result<T, CallError<ExportErrorOwned>>;

impl ExportModule for Twisted {
    type Module<'a> = <Module as ExportModule>::Module<'a>;
    type Feed<'a> = NoFeed;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }
    fn feed(&self) -> NoFeed {
        NoFeed
    }
    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        let mut verdict = self.honest.check(cx, request).await?;
        (self.verdict)(&mut verdict);
        Ok(verdict)
    }
    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.honest.begin(cx, request).await
    }
    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        let mut step = self.honest.write(cx, job, block).await?;
        (self.written)(&mut step);
        Ok(step)
    }
    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        let mut step = self.honest.finish(cx, job).await?;
        (self.finished)(&mut step);
        Ok(step)
    }
    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        match self.taken {
            Some(taken) => Ok(taken()),
            None => self.honest.take(cx, job).await,
        }
    }
    async fn give(&self, cx: &CallContext, job: JobId, nth: u32) -> Answer<StepOwned> {
        self.honest.give(cx, job, nth).await
    }
    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), wire_weaver::call::Error> {
        self.honest.cancel(cx, job).await
    }
}

fn twisted() -> Twisted {
    Twisted {
        honest: module(),
        verdict: |_| {},
        written: |_| {},
        finished: |_| {},
        taken: None,
    }
}

/// Why the export through `module` ended.
fn fault(module: &Twisted) -> String {
    let folder = tempfile::tempdir().unwrap();
    let cx = CallContext::local();
    let mut sources: [Box<dyn Source>; 1] = [Box::new(every_kind())];
    let ended = block_on(Exporter::new(module, &cx).export(&csv(), &mut sources, &[folder.path().join("x.csv")], &on));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    let Err(ExportError::Answer(how)) = ended else {
        panic!("{ended:?}")
    };
    how
}

fn piece(file: u16, at: u64, len: usize) -> Vec<PieceOwned> {
    vec![PieceOwned { file, at, bytes: vec![0; len] }]
}

#[test]
fn bytes_go_only_where_the_verdict_said() {
    let other = Twisted { written: |step| step.pieces = piece(1, 0, 1), ..twisted() };
    assert_eq!(fault(&other), "it writes to file 1, which it did not name");
    let hole = Twisted { written: |step| step.pieces = piece(0, 1 << 40, 1), ..twisted() };
    assert_eq!(fault(&hole), "it leaves a hole in file 0");
    let large = Twisted {
        written: |step| step.pieces = piece(0, 0, STEP_BYTES_MAX + 1),
        ..twisted()
    };
    assert!(fault(&large).starts_with("it gives 1048577 bytes at once"), "{}", fault(&large));
}

#[test]
fn an_export_ends_when_its_blocks_do() {
    let early = Twisted {
        written: |step| step.next = NextOwned::Done { losses: vec![] },
        ..twisted()
    };
    assert_eq!(fault(&early), "it ends before its last block");
    let late = Twisted { finished: |step| step.next = NextOwned::Block, ..twisted() };
    assert_eq!(fault(&late), "it asks for a block after the last one");
}

#[test]
fn a_module_that_never_ends_does_not_fill_the_disk() {
    let more = || StepOwned {
        pieces: piece(0, 0, STEP_BYTES_MAX),
        next: NextOwned::Take { done_permille: None },
    };
    let endless = "it writes far more than its rows can need";
    let in_a_block = Twisted {
        written: |step| step.next = NextOwned::Take { done_permille: None },
        taken: Some(more),
        ..twisted()
    };
    assert_eq!(fault(&in_a_block), endless);
    let at_the_end = Twisted {
        finished: |step| step.next = NextOwned::Take { done_permille: None },
        taken: Some(more),
        ..twisted()
    };
    assert_eq!(fault(&at_the_end), endless);
}

/// The verdict of `module` as the host gives it on.
fn verdict(module: &Twisted) -> Result<VerdictOwned, ExportError> {
    let sources: [Box<dyn Source>; 1] = [Box::new(every_kind())];
    block_on(Exporter::new(module, &CallContext::local()).check(&csv(), &sources))
}

#[test]
fn the_names_of_files_cannot_leave_the_folder() {
    fn plan(suffix: &str, extension: &str) -> FilePlanOwned {
        FilePlanOwned { suffix: suffix.into(), extension: extension.into() }
    }
    let twists: [fn(&mut VerdictOwned); 9] = [
        |verdict| verdict.files.clear(),
        |verdict| verdict.files = vec![plan("", "csv"); 17],
        |verdict| verdict.files = vec![plan("/../x", "csv")],
        |verdict| verdict.files = vec![plan("", "../x")],
        |verdict| verdict.files = vec![plan("-a", "csv")],
        |verdict| verdict.files.push(plan("", "CSV")),
        |verdict| verdict.files = vec![plan("", "EXE")],
        |verdict| verdict.files.push(plan("-a", "csv.desktop")),
        |verdict| verdict.files.extend([plan("-a", "txt"), plan("-A", "TXT")]),
    ];
    for (n, twist) in twists.into_iter().enumerate() {
        let answered = verdict(&Twisted { verdict: twist, ..twisted() });
        assert!(matches!(answered, Err(ExportError::Answer(_))), "{n}: {answered:?}");
    }
}

#[test]
fn texts_are_shown_without_what_misleads() {
    let twist = |verdict: &mut VerdictOwned| {
        let loss = |place, text: String| LossOwned { place, kind: LossKind::NotHeld, text };
        verdict.losses = vec![
            loss(Place::Track(9), "a\u{202e}b\nc".into()),
            loss(Place::Part { track: 0, part: 99 }, "é".repeat(SENTENCE_MAX)),
        ];
    };
    let verdict = verdict(&Twisted { verdict: twist, ..twisted() }).unwrap();
    assert_eq!((verdict.losses[0].place, verdict.losses[0].text.as_str()), (Place::Export, "a b c"));
    assert_eq!(verdict.losses[1].place, Place::Track(0));
    let long = &verdict.losses[1].text;
    assert!(long.ends_with("é…") && (SENTENCE_MAX - 1..=SENTENCE_MAX).contains(&long.len()), "{}", long.len());
}
