//! A move killed with SIGKILL at every step, in a child process, then recovered: one whole project stays, in the
//! source before its copy is placed and in the target from then on.
//!
//! The test binary runs itself as the mover ([`move_child`], ignored unless started this way). It kills itself once the
//! step it is given is taken, or at the first bytes of the copy (`copying`) or of the read-back (`reading`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eventfull_locations::{LEFTOVER_DEPTH_DEFAULT, Locations, MoveRecords, MoveStep, MoveWatch, NoRecords, Recovered, init_base};
use exact_units::Bytes;

use super::{FileRecords, Shape, Two, held, one_whole, write_project};
use crate::{ANY, NOW};

const ROLE: &str = "EVENTFULL_TEST_MOVE_CHILD";

/// Where the child stops: a step, or the first bytes of the copy or the read-back.
const STOPS: [&str; 9] = [
    "copying", "held", "copied", "reading", "verified", "placed", "switched", "removed", "done",
];

/// Kills this process with SIGKILL: no core dump, no unwinding, nothing of the move runs after.
fn kill_self() -> ! {
    rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::KILL).expect("SIGKILL to itself");
    unreachable!("SIGKILL ends the process before the call returns")
}

/// A watcher that kills the process at `stop`.
struct KillAt {
    stop: String,
    copied: bool,
}

impl MoveWatch for KillAt {
    fn bytes(&mut self, _done: Bytes<u64>, _total: Bytes<u64>) {
        if (self.stop == "copying" && !self.copied) || (self.stop == "reading" && self.copied) {
            kill_self();
        }
    }

    fn cancelled(&self) -> bool {
        false
    }

    fn taken(&mut self, step: MoveStep) {
        self.copied |= step == MoveStep::Copied;
        if step.name() == self.stop {
            kill_self();
        }
    }
}

/// The mover: moves the project of the shape it is given from the base to `ext` and kills itself at its stop.
#[test]
#[ignore = "the child of the crash tests; does nothing when run alone"]
fn move_child() {
    let Some(role) = std::env::var_os(ROLE) else { return };
    let role = role.into_string().expect("the role is text");
    let [base_root, ext_root, shape, stop, records] = role.lines().collect::<Vec<_>>()[..] else {
        panic!("five lines: {role}")
    };
    let base = init_base(&ANY, Path::new(base_root), "base", NOW).expect("the base");
    let locations = Locations::new(ANY, base.clone(), Vec::new()).expect("the locations");
    let ext = locations.add(Path::new(ext_root), "ext", NOW).expect("ext, by its marker");
    let records: Box<dyn MoveRecords> = match records {
        "none" => Box::new(NoRecords),
        path => Box::new(FileRecords(PathBuf::from(path))),
    };
    let project = Shape::parse(shape).project(base.id);
    let planned = locations.plan_move(&project, ext.id).expect("a plan");
    let mut watch = KillAt { stop: stop.to_owned(), copied: false };
    planned.run(&locations, &mut watch, records.as_ref()).expect("the move");
}

/// Runs the mover on `two` until it stops at `stop`.
fn crash(two: &Two, shape: Shape, stop: &str, records: Option<&Path>) {
    use std::os::unix::process::ExitStatusExt;
    let records = records.map_or_else(|| "none".to_owned(), |p| p.display().to_string());
    let role = [
        two.base.root.display().to_string(),
        two.ext.root.display().to_string(),
        shape.name().to_owned(),
        stop.to_owned(),
        records,
    ];
    let mut cmd = Command::new(std::env::current_exe().expect("the test binary"));
    cmd.args([
        "moves::crash::move_child",
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST")) {
            cmd.env_remove(k);
        }
    }
    cmd.env(ROLE, role.join("\n")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let status = cmd.status().expect("the child runs");
    assert_eq!(status.signal(), Some(9), "{shape:?} stopped at {stop}: {status}");
}

#[test]
fn a_crash_at_every_step_leaves_one_whole_project() {
    for across in [false, true] {
        for shape in Shape::ALL {
            for stop in STOPS {
                if stop == "reading" && !across {
                    // a rename reads nothing back
                    continue;
                }
                for keeps_records in [true, false] {
                    let two = Two::of(across);
                    let (project, id) = write_project(&two.base.root, two.base.id, shape);
                    let before = held(&two.base.root);
                    let records = FileRecords::new(two.base.root.join("..").join("records"), two.base.id);
                    crash(&two, shape, stop, keeps_records.then_some(records.0.as_path()));

                    let recovered = if keeps_records {
                        two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT)
                    } else {
                        two.locations.recover_moves(&NoRecords, LEFTOVER_DEPTH_DEFAULT)
                    };
                    let recovered = recovered.unwrap();
                    let case = format!("{shape:?} at {stop} across {across} records {keeps_records}: {recovered:?}");
                    assert!(!recovered.iter().any(|r| matches!(r, Recovered::Kept { .. })), "{case}");
                    let placed = !["copying", "held", "copied", "reading", "verified"].contains(&stop);
                    let whole = if placed { &two.ext } else { &two.base };
                    let at = eventfull_locations::Project { location: whole.id, ..project.clone() };
                    one_whole(&two, &before, whole, id, &at);
                    if keeps_records {
                        assert_eq!(records.at(), whole.id, "{case}");
                    }
                    let again = two.locations.recover_moves(&records, LEFTOVER_DEPTH_DEFAULT).unwrap();
                    assert!(again.is_empty(), "{case}; again: {again:?}");
                }
            }
        }
    }
}
