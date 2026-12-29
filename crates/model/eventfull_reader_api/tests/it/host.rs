//! A host that trusts no module: it alone has the file, checks every answer, bounds every call and drops what goes wrong.

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;

use eventfull_reader_api::{
    CONTRACT, FileHeadOwned, FileInfoOwned, FoundOwned, HEAD_BYTES_MAX, JobCheck, NextOwned, ReadBreach, ReaderModuleDyn, RecognisedOwned,
    RequestOwned, RestOwned, StepOwned, WantedOwned,
};
use eventfull_table_api::{BlockOwned, Breach, JobErrorOwned, JobId};
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

/// What came of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub found: FoundOwned,
    pub blocks: Vec<BlockOwned>,
    pub rest: RestOwned,
    /// The bytes the module asked for.
    pub asked: u64,
}

/// Why a host stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum Stopped {
    /// The module refuses.
    Refused(JobErrorOwned),
    /// The module broke the contract.
    Broke(ReadBreach),
    /// A call did not answer in the contract's time.
    Overdue,
}

impl From<ReadBreach> for Stopped {
    fn from(breach: ReadBreach) -> Self {
        Self::Broke(breach)
    }
}

impl From<Breach> for Stopped {
    fn from(breach: Breach) -> Self {
        Self::Broke(breach.into())
    }
}

/// `value` as it is on the other side of the wire.
fn sent<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned>(value: &T) -> T {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    assert!(bytes.len() <= CONTRACT.message_max(), "a message of {} bytes", bytes.len());
    T::from_ww_bytes_owned(&bytes).expect("decodes")
}

/// The answer of a call. Each time it is not there yet, a second passes on the host's clock.
fn answer<T>(call: impl Future<Output = Result<T, CallError<JobErrorOwned>>>) -> Result<T, Stopped> {
    let (mut call, mut waited) = (pin!(call), Duration::ZERO);
    while waited < CONTRACT.answer_max {
        match call.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Ok(answer)) => return Ok(answer),
            Poll::Ready(Err(CallError::Api(e))) => return Err(Stopped::Refused(sent(&e))),
            Poll::Ready(Err(e)) => panic!("not an answer of the contract: {e:?}"),
            Poll::Pending => waited += Duration::from_secs(1),
        }
    }
    Err(Stopped::Overdue)
}

fn file_info(file: &[u8]) -> FileInfoOwned {
    FileInfoOwned { name: "sample 7.made".to_owned(), size: file.len() as u64 }
}

/// What the readers of `module` take `file` for.
pub fn recognise(module: &dyn ReaderModuleDyn, file: &[u8]) -> Result<RecognisedOwned, Stopped> {
    let head = FileHeadOwned {
        file: file_info(file),
        head: file[..file.len().min(HEAD_BYTES_MAX)].to_vec(),
    };
    head.check()?;
    let recognised = sent(&answer(module.recognise(&CallContext::local(), sent(&head)))?);
    recognised.check(1)?;
    Ok(recognised)
}

/// Reads the parts of `file` that `choose` takes from what was found; none at all: it only looks. A job that was begun is
/// over afterwards, whatever happens.
pub fn read(module: &dyn ReaderModuleDyn, file: &[u8], choose: impl Fn(&FoundOwned) -> Vec<u16>) -> Result<Read, Stopped> {
    let cx = CallContext::local();
    let request = RequestOwned {
        reader: "made".to_owned(),
        file: file_info(file),
        settings: Vec::new(),
    };
    let job = answer(module.begin(&cx, sent(&request)))?;
    let read = steps(module, &cx, job, file, choose);
    // a job that is over is no error, so the host need not know
    futures_lite::future::block_on(module.cancel(&cx, job)).expect("cancel is always taken");
    read
}

fn steps(
    module: &dyn ReaderModuleDyn,
    cx: &CallContext,
    job: JobId,
    file: &[u8],
    choose: impl Fn(&FoundOwned) -> Vec<u16>,
) -> Result<Read, Stopped> {
    let mut check = JobCheck::new(file.len() as u64);
    let (mut blocks, mut asked) = (Vec::new(), 0);
    check.take()?;
    let mut call = module.take(cx, job);
    loop {
        let step: StepOwned = sent(&answer(call)?);
        check.step(&step)?;
        blocks.extend(step.block);
        call = match step.next {
            NextOwned::Give(ask) => {
                asked += u64::from(ask.len);
                let bytes = &file[ask.at as usize..][..ask.len as usize];
                check.give(bytes.len())?;
                module.give(cx, job, bytes.to_vec())
            }
            NextOwned::Take { .. } => {
                check.take()?;
                module.take(cx, job)
            }
            NextOwned::Choose(found) => {
                let parts = choose(&found);
                if parts.is_empty() {
                    return Ok(Read { found, blocks, rest: RestOwned::default(), asked });
                }
                let wanted = WantedOwned { parts, ..WantedOwned::default() };
                check.read(&wanted)?;
                module.read(cx, job, wanted)
            }
            NextOwned::Done(rest) => {
                let found = check.found().expect("it was chosen from").clone();
                return Ok(Read { found, blocks, rest, asked });
            }
            NextOwned::Open { .. } | NextOwned::Room { .. } | NextOwned::Unknown(_) => unreachable!("the check refuses it"),
        };
    }
}
