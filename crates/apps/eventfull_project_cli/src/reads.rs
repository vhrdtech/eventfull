//! `reads`: what an opening of a project reads.

use std::io::Write as _;
use std::num::NonZeroU64;

use clap::ArgMatches;
use eventfull_project_args::ReadsCommand;
use eventfull_query::{ReadRow, ReadsAnswer, reads_of_opening};
use vc_ui::Paint;

use crate::progress::Progress;
use crate::registry::{Failed, Registered, parsed};
use crate::render::table::Table;
use crate::render::{count, size};

/// Rows of a step shown without `--all`.
const LISTED_MAX: usize = 20;

const HELP: &str = "Examples:
  ef reads capture.wwt               opening it, listing its tracks, opening its newest run
  ef reads capture.wwt --run 3f2a    the same with that run
  ef reads capture.wwt --block 4     in blocks of 4 KiB
  ef reads capture.wwt --all --json  everything read, for a program

A block that holds bytes of several kinds counts in the row of each, so the rows of a step may add up to more than its blocks.
What a program reads to draw lanes is not counted: it depends on the program.";

inventory::submit! {
    Registered {
        order: 18,
        command: || <ReadsCommand as clap::Args>::augment_args(clap::Command::new("reads").after_help(HELP)),
        run,
    }
}

fn run(matches: &ArgMatches) -> Result<u8, Failed> {
    let args: ReadsCommand = parsed(matches)?;
    let block = NonZeroU64::from(args.block).saturating_mul(NonZeroU64::new(1024).expect("1024 is not zero"));
    let mut progress = Progress::new();
    let found = reads_of_opening(&args.project, args.run.as_deref(), block, env!("CARGO_BIN_NAME"), &mut |file, at, of| {
        progress.often(|| format!("looking at what was read of {}: {} of {}", file.display(), size(at), size(of)));
    });
    progress.done();
    let found = found.map_err(Failed::Asked)?;
    let mut out = std::io::stdout().lock();
    if args.write.json {
        writeln!(out, "{}", serde_json::to_string(&found).map_err(Failed::Json)?)?;
    } else {
        write!(out, "{}", shown(&found, args.all, Paint::stdout()))?;
    }
    Ok(0)
}

/// The answer as text: the steps, then what each read.
fn shown(found: &ReadsAnswer, all: bool, paint: Paint) -> String {
    let mut out = format!("blocks of {} KiB, each counted in the step that reads it first\n", found.block_bytes / 1024);
    let mut steps = Table::new("step >blocks >project_file >other_files >bytes");
    for s in &found.steps {
        let name = match &found.run {
            Some(run) if s.step == "run" => format!("run {}", paint.id(&run.short)),
            _ => s.step.to_owned(),
        };
        let other = match s.other_files {
            0 => "-".to_owned(),
            files => format!("{} in {}", s.blocks - s.project_blocks, count(files, "file")),
        };
        steps.row([name, s.blocks.to_string(), s.project_blocks.to_string(), other, size(s.bytes)]);
    }
    steps.write(&mut out, paint, true, &mut Vec::new());
    for s in &found.steps {
        let rows: Vec<&ReadRow> = found.rows.iter().filter(|r| r.step == s.step).collect();
        if rows.is_empty() {
            continue;
        }
        out.extend(["\n", s.step, "\n"]);
        let listed = if all { rows.len() } else { rows.len().min(LISTED_MAX) };
        let mut table = Table::new("file >piece whose what >blocks >bytes");
        for r in rows.iter().take(listed) {
            table.row([
                r.run
                    .as_ref()
                    .map_or_else(|| "project".to_owned(), |run| format!("stream of {}", paint.id(&run.short))),
                r.piece.map_or_else(|| "-".to_owned(), |p| p.to_string()),
                r.owner.clone(),
                r.kind.to_owned(),
                r.blocks.to_string(),
                size(r.bytes),
            ]);
        }
        table.write(&mut out, paint, true, &mut Vec::new());
        if listed < rows.len() {
            out.push_str(&paint.dim(&format!("{} more: --all lists them\n", rows.len() - listed)));
        }
    }
    out
}
