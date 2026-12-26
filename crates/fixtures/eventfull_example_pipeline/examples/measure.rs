//! What a pipeline costs as a program, against the same one in the app: `cargo run --release --example measure -- FOLDER`,
//! where FOLDER holds the two built programs `example_pipeline` and `pipeline_relay`. Linux only: it reads `/proc`.

#![expect(clippy::print_stdout, reason = "it prints what it measured")]
#![forbid(unsafe_code)]

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eventfull_example_pipeline::{BurstSettings, Pulse, module};
use eventfull_pipeline_client::PipelineProgram;
use eventfull_pipeline_testkit::{Recording, Tape, job, time_in, time_linked};
use eventfull_program_testkit::Bench;
use eventfull_time::Tick;

/// The items of the long recording: pulses 20 us apart.
const ITEMS: i64 = 2_000_000;
const MANY: usize = 32;

fn pulses(count: i64) -> Recording {
    let pulse = |n: i64| {
        let start = n * 20_000 + n / 10 * 200_000;
        (Tick(start)..Tick(start + 5_000), Pulse { height: 7 })
    };
    Tape::long().items("pulses", (0..count).map(pulse)).closed()
}

fn main() {
    let folder = std::env::args().nth(1).expect("the folder of the built programs");
    let path = |name: &str| Path::new(&folder).join(name).to_string_lossy().into_owned();
    let (program, relay) = (path("example_pipeline"), path("pipeline_relay"));
    let start = || Bench::new(&program, &relay, PipelineProgram::start);
    let settings = BurstSettings::default();
    let (one, long) = (pulses(1), pulses(ITEMS));
    let short_job = job("bursts", &settings, (&one, &[1]), &[true, true]);
    let long_job = job("bursts", &settings, (&long, &[1]), &[true, true]);

    for _ in 0..3 {
        let begun = Instant::now();
        let bench = start();
        let started = begun.elapsed();
        println!("idle module: {} KiB resident, {} KiB of its own", memory("VmRSS").0, memory("RssAnon").0);
        let short = time_in(&bench, &short_job, &one).expect("the short job");
        println!("start of the program {started:?} (its copy and shape file too), one item through a job {short:?}");
        bench.end(PipelineProgram::end);
    }

    for _ in 0..3 {
        rate("linked", time_linked(&module(), &long_job, &long).expect("the long job"));
        let bench = start();
        rate("a program", time_in(&bench, &long_job, &long).expect("the long job"));
        println!("  after the job: {} KiB resident, at most {} KiB", memory("VmRSS").0, memory("VmHWM").0);
        bench.end(PipelineProgram::end);
    }

    let begun = Instant::now();
    let many: Vec<_> = (0..MANY).map(|_| start()).collect();
    let ((resident, count), (own, _)) = (memory("VmRSS"), memory("RssAnon"));
    println!("{count} programs started in {:?}: {resident} KiB resident, {own} KiB of their own", begun.elapsed());
    let begun = Instant::now();
    thread::scope(|scope| {
        let jobs: Vec<_> = many.iter().map(|bench| scope.spawn(|| time_in(bench, &long_job, &long))).collect();
        thread::sleep(Duration::from_millis(500));
        println!("  at work: {} KiB resident, {} KiB of their own", memory("VmRSS").0, memory("RssAnon").0);
        for job in jobs {
            job.join().expect("a job").expect("the long job");
        }
    });
    println!("{MANY} programs: their jobs {:?}", begun.elapsed());
    for bench in many {
        bench.end(PipelineProgram::end);
    }
    let begun = Instant::now();
    thread::scope(|scope| {
        for _ in 0..MANY {
            scope.spawn(|| time_linked(&module(), &long_job, &long).expect("the long job"));
        }
    });
    println!("{MANY} linked: {:?}", begun.elapsed());
}

fn rate(what: &str, time: Duration) {
    let items = f64::from(i32::try_from(ITEMS).expect("small"));
    println!("{what}: {:.2} million items/s in {time:?}", items / time.as_secs_f64() / 1e6);
}

/// The sum of the field `name` over the programs that run, in KiB, and how many run.
fn memory(name: &str) -> (u64, usize) {
    let mut sum = (0, 0);
    for process in std::fs::read_dir("/proc").expect("/proc").flatten() {
        // a process that is not ours or has just ended says nothing
        let Ok(status) = std::fs::read_to_string(process.path().join("status")) else {
            continue;
        };
        if !status.starts_with("Name:\texample_pipelin") {
            continue;
        }
        let field = status.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
        if let Some(value) = field.and_then(|value| value.split_whitespace().next()?.parse::<u64>().ok()) {
            sum = (sum.0 + value, sum.1 + 1);
        }
    }
    sum
}
