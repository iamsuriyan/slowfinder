//! Python: the cost is the interpreter itself, so sample lines, not memory.

use crate::binary::Location;
use crate::report::{Finding, Report};
use crate::target::{Target, WorkDir};
use std::collections::BTreeMap;
use std::process::Command;

const SAMPLER: &str = include_str!("pysample.py");
const MIN_LOOP_SHARE: f64 = 0.20;
const MIN_SECONDS: f64 = 0.2;
/// A function run this often, for this share of the time, is worth calling less.
const MIN_CALLS: f64 = 100_000.0;
const MIN_CALLS_SHARE: f64 = 0.10;
const MAX_CALL_COST: f64 = 50e-6;
/// Work done again for an input it already had.
const MIN_REPEAT_SHARE: f64 = 0.05;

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
    let rows = sample(target, work)?.0;
    let mut report = judge(&rows, min_share.unwrap_or(MIN_LOOP_SHARE));
    let total: f64 = rows.iter().map(|r| r.python + r.library).sum();
    report.findings.extend(often(&calls(work), total, min_share));
    report.findings.sort_by(|a, b| b.time_share.total_cmp(&a.time_share));
    if let Ok(version) = std::fs::read_to_string(work.0.join("lines.tsv.old")) {
        report.notes.push(format!(
            "Python {version} can't count calls, so small functions called very often and work done twice were not checked. Python 3.12 or newer can."
        ));
    }
    Ok(report)
}

/// How often a busy function ran, and whether it got the same input again.
#[derive(Debug, Default)]
pub struct Calls {
    file: String,
    first_line: usize,
    function: String,
    own: f64,
    inclusive: f64,
    /// Estimated from counting for a while. 0 if unknown.
    calls: f64,
    each: f64,
    /// Calls whose input could be compared, out of the first 1000.
    checked: u64,
    repeats: u64,
    /// Repeated inputs that gave the same or a different answer than before.
    same: u64,
    different: u64,
    /// Repeated calls that returned nothing: they run for what they do.
    nothing: u64,
    repeat_caller: String,
    hot_line: usize,
    is_own: bool,
    /// For library code: the program's own line that led there.
    user: String,
}

fn calls(work: &WorkDir) -> Vec<Calls> {
    let text = std::fs::read_to_string(work.0.join("lines.tsv.calls")).unwrap_or_default();
    let parse = |line: &str| {
        let f: Vec<&str> = line.split('\t').collect();
        let [file, first, function, own, inclusive, calls, each, checked, repeats, same, different, nothing, caller, hot, own_code, user] =
            f[..]
        else {
            return None;
        };
        Some(Calls {
            file: file.into(),
            first_line: first.parse().ok()?,
            function: function.into(),
            own: own.parse().ok()?,
            inclusive: inclusive.parse().ok()?,
            calls: calls.parse().ok()?,
            each: each.parse().ok()?,
            checked: checked.parse().ok()?,
            repeats: repeats.parse().ok()?,
            same: same.parse().ok()?,
            different: different.parse().ok()?,
            nothing: nothing.parse().ok()?,
            repeat_caller: caller.into(),
            hot_line: hot.parse().ok()?,
            is_own: own_code == "1",
            user: user.into(),
        })
    };
    text.lines().filter_map(parse).collect()
}

/// `file:line` as a place, with the code on that line.
fn place(text: &str) -> Option<Location> {
    let (file, line) = text.rsplit_once(':')?;
    let line: usize = line.parse().ok()?;
    let source = std::fs::read_to_string(file).ok()?;
    let code = source.lines().nth(line.checked_sub(1)?)?.trim().to_string();
    Some(Location { file: file.into(), line, text: code })
}

/// Small functions that run millions of times, and work done twice.
fn often(found: &[Calls], total: f64, min_share: Option<f64>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for c in found.iter().filter(|_| total > 0.0) {
        let (own, inclusive) = (c.own / total, c.inclusive / total);
        let repeated = c.checked >= 2 && c.repeats * 5 >= c.checked && c.nothing * 2 < c.repeats.max(1);
        let answer = match (c.same, c.different) {
            (0, _) | (_, 1..) => "",
            _ => ", and gave the same answer again",
        };
        let checked = format!(
            "{:.0}% of the {} calls checked had an input it was already given{answer}.",
            100.0 * c.repeats as f64 / c.checked as f64,
            thousands(c.checked)
        );
        let remember = if c.different > 0 {
            "remember its answers only if the same input always gives the same answer; here it did not always."
        } else {
            "remember its answers, for example with @functools.cache, so that each input is worked out once."
        };
        // A program that makes a million objects needs a million constructor calls.
        let builds = ["__init__", "__new__", "__post_init__"].contains(&c.function.as_str());
        let often = c.calls >= MIN_CALLS && c.each <= MAX_CALL_COST && own >= min_share.unwrap_or(MIN_CALLS_SHARE) && !builds;
        if often {
            let location = if c.is_own { place(&format!("{}:{}", c.file, c.hot_line)) } else { place(&c.user) };
            let mut why = vec![
                format!("`{}` ran over {} times, at about {} per call.", c.function, over(c.calls), duration(c.each)),
                format!("Each call is quick, but together they take {:.0}% of the time.", own * 100.0),
            ];
            let fix = if repeated && c.checked >= 50 && c.repeats * 2 >= c.checked {
                why.push(checked.clone());
                remember.to_string()
            } else if c.is_own {
                "call it less often: move the call out of the loop it is in, or handle many items in one call.".into()
            } else {
                "call it less often from this line: move the call out of the loop, or handle many items in one call.".into()
            };
            let function = if c.is_own { c.function.clone() } else { format!("{} (called from your code)", c.function) };
            findings.push(Finding { function, time_share: own, location, why, fix });
            continue;
        }
        let wasted = inclusive * c.repeats as f64 / c.checked.max(1) as f64;
        if c.is_own && repeated && wasted >= min_share.unwrap_or(MIN_REPEAT_SHARE) {
            let location = place(&c.repeat_caller).or_else(|| place(&format!("{}:{}", c.file, c.first_line)));
            let why = vec![
                format!(
                    "`{}` was given the same input again: {} of its {} calls checked repeated an earlier one{answer}.",
                    c.function, c.repeats, c.checked
                ),
                format!("Working it out again took about {:.0}% of the time.", wasted * 100.0),
            ];
            let fix = if c.different > 0 { remember.to_string() } else {
                "keep the answer from the first time and reuse it (for example with @functools.cache or a dict).".into()
            };
            findings.push(Finding { function: c.function.clone(), time_share: wasted, location, why, fix });
        }
    }
    findings
}

/// `10 million`, `200,000`: rounded down to one digit. Counting in bursts
/// tends to give a little less than the real number, so this stays true.
fn over(n: f64) -> String {
    let step = 10f64.powi(n.max(1.0).log10().floor() as i32);
    let n = (n / step).floor() * step;
    if n >= 1e9 {
        format!("{} billion", n / 1e9)
    } else if n >= 1e6 {
        format!("{} million", n / 1e6)
    } else {
        thousands(n as u64)
    }
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn duration(seconds: f64) -> String {
    let (value, unit) = if seconds >= 1e-3 { (seconds * 1e3, "ms") } else { (seconds * 1e6, "µs") };
    if value < 10.0 { format!("{value:.1} {unit}") } else { format!("{value:.0} {unit}") }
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
    if !status.success() && rows.is_empty() {
        return Err(format!("The program failed ({status})."));
    }
    Ok((rows, crate::target::check_end(&status)))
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

    #[test]
    fn explains_small_functions_run_often_and_repeated_work() {
        let tiny = Calls { function: "clean".into(), own: 0.3, inclusive: 0.3, calls: 1.5e7, each: 4e-7,
            checked: 1000, repeats: 990, same: 990, is_own: true, ..Default::default() };
        let f = &often(&[tiny], 1.0, None)[0];
        assert!(f.why[0].contains("over 10 million times, at about 0.4 µs"), "{:?}", f.why);
        assert!(f.why[2].contains("99% of the 1,000 calls") && f.why[2].contains("same answer"));
        assert!(f.fix.contains("functools.cache"));
        let twice = Calls { function: "read".into(), own: 0.1, inclusive: 0.8, calls: 80.0, each: 0.01,
            checked: 80, repeats: 40, same: 40, is_own: true, ..Default::default() };
        let f = &often(&[twice], 1.0, None)[0];
        assert!((f.time_share - 0.4).abs() < 1e-9 && f.why[0].contains("40 of its 80"));
        // Different answers: caching would change what the program does.
        let changing = Calls { different: 3, same: 0, ..Calls { function: "now".into(), inclusive: 0.8, checked: 80,
            repeats: 40, is_own: true, ..Default::default() } };
        assert!(often(&[changing], 1.0, None)[0].fix.contains("only if"));
        let side_effect = Calls { nothing: 40, ..Calls { function: "log".into(), inclusive: 0.8, checked: 80,
            repeats: 40, is_own: true, ..Default::default() } };
        assert!(often(&[side_effect], 1.0, None).is_empty());
        assert_eq!(over(123_456.0), "100,000");
        assert_eq!(over(2_345_678.0), "2 million");
        assert_eq!(over(1.5e10), "10 billion");
    }
}
