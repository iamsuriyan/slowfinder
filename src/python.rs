//! Python: the cost is the interpreter itself, so sample lines, not memory.

use crate::binary::Location;
use crate::report::{Finding, Report};
use crate::target::{Target, WorkDir};
use std::collections::BTreeMap;
use std::process::Command;

const SAMPLER: &str = include_str!("pysample.py");
const MIN_LOOP_SHARE: f64 = 0.20;
const MIN_SECONDS: f64 = 0.2;

pub struct Row {
    pub file: String,
    pub line: usize,
    pub function: String,
    pub python: f64,
    pub library: f64,
    loop_line: usize,
    summed_field: String,
    /// For library code: the line of the program's own code that mostly led there.
    user: String,
}

pub fn find(target: &Target, work: &WorkDir, min_share: Option<f64>) -> Result<Report, String> {
    Ok(judge(&sample(target, work)?.0, min_share.unwrap_or(MIN_LOOP_SHARE)))
}

/// One way a function was reached: the time spent, then its nearest callers.
pub struct Path {
    pub file: String,
    pub function: String,
    pub spent: f64,
    pub callers: Vec<(String, usize, String)>,
}

/// Only valid after `sample`, which writes the file.
pub fn paths(work: &WorkDir) -> Vec<Path> {
    let text = std::fs::read_to_string(work.0.join("lines.tsv.paths")).unwrap_or_default();
    let parse = |line: &str| {
        let f: Vec<&str> = line.split('\t').collect();
        let [spent, file, function, rest @ ..] = &f[..] else { return None };
        let callers = rest.chunks_exact(3).filter_map(|c| Some((c[0].into(), c[1].parse().ok()?, c[2].into())));
        Some(Path {
            file: file.to_string(),
            function: function.to_string(),
            spent: spent.parse().ok()?,
            callers: callers.collect(),
        })
    };
    text.lines().filter_map(parse).collect()
}

/// Also says whether the program ended with an error.
pub fn sample(target: &Target, work: &WorkDir) -> Result<(Vec<Row>, bool), String> {
    let script = target.command.get(1).filter(|a| !a.starts_with('-'));
    if script.is_none() {
        return Err("For Python, give a script: slowfinder find app.py [args]".into());
    }
    let (sampler, out) = (work.0.join("pysample.py"), work.0.join("lines.tsv"));
    std::fs::write(&sampler, SAMPLER).map_err(|e| e.to_string())?;
    let mut command = Command::new(&target.command[0]);
    command
        .arg(&sampler)
        .arg(&out)
        .args(&target.command[1..]);
    let status = crate::target::run_computing(&mut command)
        .map_err(|e| format!("Could not start {}: {e}", target.command[0]))?;
    let rows: Vec<Row> =
        std::fs::read_to_string(&out).unwrap_or_default().lines().filter_map(parse).collect();
    if !status.success() {
        if rows.is_empty() {
            return Err(format!("The program failed ({status})."));
        }
        eprintln!("slowfinder: the program ended with {status}. Judging what ran before that.");
    }
    Ok((rows, !status.success()))
}

fn parse(line: &str) -> Option<Row> {
    let f: Vec<&str> = line.split('\t').collect();
    let [file, line, function, python, library, loop_line, field, user] = f[..] else { return None };
    Some(Row {
        file: file.into(),
        line: line.parse().ok()?,
        function: function.into(),
        python: python.parse().ok()?,
        library: library.parse().ok()?,
        loop_line: loop_line.parse().ok()?,
        summed_field: field.into(),
        user: user.into(),
    })
}

fn judge(rows: &[Row], min_share: f64) -> Report {
    let total: f64 = rows.iter().map(|r| r.python + r.library).sum();
    let mut report = Report {
        evidence: format!("{total:.1} s of Python CPU time sampled"),
        too_short: total < MIN_SECONDS,
        ..Default::default()
    };
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by(|a, b| (b.python + b.library).total_cmp(&(a.python + a.library)));
    report.busiest = sorted
        .iter()
        .take(3)
        .map(|r| {
            let from = if r.user.is_empty() { String::new() } else { format!("\n        called from {}", r.user) };
            (format!("{}:{} ({}){from}", r.file, r.line, r.function), (r.python + r.library) / total)
        })
        .collect();

    let mut loops: BTreeMap<(&str, usize), Vec<&Row>> = BTreeMap::new();
    for r in sorted.iter().filter(|r| r.loop_line > 0) {
        loops.entry((&r.file, r.loop_line)).or_default().push(r);
    }
    for ((file, _), rows) in loops {
        let share = rows.iter().map(|r| r.python).sum::<f64>() / total;
        if share < min_share {
            continue;
        }
        let hot = rows[0];
        let source = std::fs::read_to_string(file).unwrap_or_default();
        let text = source.lines().nth(hot.line.saturating_sub(1)).unwrap_or("").trim().to_string();
        let fix = match hot.summed_field.as_str() {
            "" => "do less work per step, or use NumPy if this is number work.".into(),
            f => format!("keep `{f}` in its own list, then call `sum()` on that list."),
        };
        report.findings.push(Finding {
            function: hot.function.clone(),
            time_share: share,
            location: Some(Location { file: file.into(), line: hot.line, text }),
            why: vec![
                "this loop runs in plain Python, one value at a time.".into(),
                "Each step costs many CPU instructions just to run the Python code.".into(),
            ],
            fix,
        });
    }
    report.findings.sort_by(|a, b| b.time_share.total_cmp(&a.time_share));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_python_loops_but_not_library_calls() {
        let row = |line: &str| parse(line).unwrap();
        let r = judge(&[row("a.py\t3\tf\t0.9\t0\t2\thealth\t"), row("a.py\t9\tg\t0\t0.6\t8\t\t")], 0.2);
        assert_eq!(r.findings.len(), 1);
        assert!(r.findings[0].fix.contains("`health` in its own list"));
        assert!((r.findings[0].time_share - 0.6).abs() < 1e-9);
    }
}
