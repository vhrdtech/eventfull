//! Recordings of a process that the test started itself (MOD-28).

use eventfull_feed_api::AttachOwned;
use eventfull_module_host::EndReason;
use eventfull_program_testkit::Bench;
use eventfull_table_client::ReaderProgram;
use eventfull_table_trial::{takes, takes_file};
use wire_weaver::CallContext;

use super::host::{Got, read};
use super::{LEVELS, PROGRAM, RELAY, job, made};
use crate::own;

/// The file read by `program`, twice: the attaches to a program are counted over all its jobs.
async fn twice(program: &ReaderProgram, file: &[u8]) -> [Got; 2] {
    let cx = CallContext::local();
    let mut attaches = 0;
    let mut once = async |batch| {
        let attach = async |request: AttachOwned| {
            attaches += 1;
            let request = AttachOwned { number: attaches, ..request };
            program.attach(&cx, request).await.map_err(|e| format!("{e:?}"))
        };
        read(program, attach, &job(file, batch, 64 << 10)).await.unwrap().0
    };
    [once(4096).await, once(300_000).await]
}

#[test]
fn an_own_process_gives_the_recordings_that_a_started_module_gives() {
    let file = takes_file(&LEVELS, &made());
    let bench = Bench::new(PROGRAM, RELAY, ReaderProgram::start);
    let there = bench.run(async |program| twice(program, &file).await);
    let runtime = own::runtime();
    let shape = takes().shape().unwrap();
    let (program, gone) = runtime.block_on(async {
        let (process, gone) = own::started(PROGRAM);
        (ReaderProgram::over(process, &shape).await.unwrap(), gone)
    });
    let got = runtime.block_on(twice(&program, &file));
    assert!(got == there, "not as from the started module");
    assert!(!there[0].tracks.is_empty());
    assert_eq!(runtime.block_on(program.end()).reason, EndReason::Asked);
    assert!(*gone.borrow());
    assert_eq!(bench.end(ReaderProgram::end).reason, EndReason::Asked);
}
