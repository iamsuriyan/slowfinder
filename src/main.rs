mod analyze;
mod binary;
mod doctor;
mod gpu;
mod growth;
mod hardware;
mod json;
mod perf;
mod prove;
mod python;
mod report;
mod target;
mod ui;
mod wait;

use std::process::ExitCode;

const USAGE: &str = "slowfinder: finds out why a program is slow, and proves the fix

  slowfinder find [--min-share PERCENT] [--for SECONDS] <program or script> [args...]
      Run it, find the slow line, explain why, and suggest a fix.
      Works with C, C++, Rust, JavaScript, TypeScript, Java and Python:
        slowfinder find ./app          (build with -O2 -g, or rustc -O -g)
        slowfinder find app.js         (also .ts, .py and .java)
        slowfinder find java -cp out Main
      --min-share 1 also shows small problems, from 1% of CPU time up.
      --for 30 stops the program after 30 seconds, for servers. Ctrl+C
      also stops it, and slowfinder still reports.

  slowfinder grow [--times N] [--for SECONDS] <small-command> <big-command>
      Run the same program on a small and a bigger input, and find the code
      whose work grows much faster than the data. The size difference is read
      from the files or numbers in the commands, or given with --times.
        slowfinder grow 'python3 app.py small.csv' 'python3 app.py big.csv'

  slowfinder wait [--for SECONDS] <program or script> [args...]
      Find the lines that wait for the network, the disk, a lock or another
      program instead of working. For a server, stop it with Ctrl+C after
      sending it some work, or give --for 30 to stop it after 30 seconds.
        slowfinder wait app.js

  slowfinder prove [--runs N] <before-command> <after-command>
      Time two versions against each other and say if the fix really helped.
      Quote each command: slowfinder prove 'node old.js' 'node new.js'

  slowfinder doctor
      Say what works on this computer, and how to fix what doesn't.

  slowfinder ui [--port N] [--no-open]
      Open a dashboard in the browser that runs all of these and keeps the
      results. Only this computer can reach it.";

fn main() -> ExitCode {
    json::take_result_path();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("find") if args.len() > 1 => find(&args[1..]),
        Some("grow") => growth::run(&args[1..]),
        Some("wait") if args.len() > 1 => wait::run(&args[1..]),
        Some("prove") => prove::run(&args[1..]),
        Some("ui") => ui::run(&args[1..]),
        Some("doctor") => doctor::run(),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn find(args: &[String]) -> Result<(), String> {
    let (options, args) = target::leading_options(args, &["--min-share", "--for"])?;
    let min_share = match options.iter().find(|(name, _)| name == "--min-share") {
        Some((_, percent)) => Some(
            percent
                .parse::<f64>()
                .ok()
                .filter(|p| (0.1..=100.0).contains(p))
                .ok_or("--min-share needs a percentage from 0.1 to 100")?
                / 100.0,
        ),
        None => None,
    };
    if args.is_empty() {
        return Err(USAGE.to_string());
    }
    let target = target::find_target(args)?;
    let work = target::WorkDir::new()?;
    let report = if target.language == target::Language::Python {
        python::find(&target, &work, min_share)?
    } else {
        analyze::analyze(&perf::record(&target, &work, perf::Measure::Time)?.0, target.language, min_share)
    };
    let mut report = report;
    gpu::add_note(&mut report.notes);
    report::print(&report);
    Ok(())
}
