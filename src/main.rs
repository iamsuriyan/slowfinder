mod analyze;
mod binary;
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

  slowfinder find [--min-share PERCENT] <program or script> [args...]
      Run it, find the slow line, explain why, and suggest a fix.
      Works with C, C++, Rust, JavaScript, TypeScript, Java and Python:
        slowfinder find ./app          (build with -O2 -g, or rustc -O -g)
        slowfinder find app.js         (also .ts, .py and .java)
        slowfinder find java -cp out Main
      --min-share 1 also shows small problems, from 1% of CPU time up.

  slowfinder grow [--times N] <small-command> <big-command>
      Run the same program on a small and a bigger input, and find the code
      whose work grows much faster than the data. The size difference is read
      from the files or numbers in the commands, or given with --times.
        slowfinder grow 'python3 app.py small.csv' 'python3 app.py big.csv'

  slowfinder wait <program or script> [args...]
      Find the lines that wait for the network, the disk, a lock or another
      program instead of working. The program has to end by itself.
        slowfinder wait app.js

  slowfinder prove [--runs N] <before-command> <after-command>
      Time two versions against each other and say if the fix really helped.
      Quote each command: slowfinder prove 'node old.js' 'node new.js'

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
    let (min_share, args) = match args {
        [flag, percent, rest @ ..] if flag == "--min-share" && !rest.is_empty() => {
            let percent: f64 = percent
                .parse()
                .ok()
                .filter(|p| (0.1..=100.0).contains(p))
                .ok_or("--min-share needs a percentage from 0.1 to 100")?;
            (Some(percent / 100.0), rest)
        }
        _ => (None, args),
    };
    let target = target::find_target(args)?;
    let work = target::WorkDir::new()?;
    let report = if target.language == target::Language::Python {
        python::find(&target, &work, min_share)?
    } else {
        analyze::analyze(&perf::record(&target, &work, perf::Measure::Time)?.0, target.language, min_share)
    };
    report::print(&report);
    Ok(())
}
