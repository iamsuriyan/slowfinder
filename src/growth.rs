//! Finds slow algorithms: code whose work grows much faster than the data.

use crate::json::{self, Json};
use crate::analyze::{display_name, is_background, project_class};
use crate::binary::Location;
use crate::hardware::{is_own, top_line};
use crate::perf::{self, Frame, Kind, Measure};
use crate::target::{self, Language, WorkDir};
use crate::python;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// 1.0 means twice the data takes twice the work, and 2.0 means four times.
/// Sorting is about 1.1, so this leaves room for noise.
const MIN_POWER: f64 = 1.5;
/// Below this, the whole program is growing about as fast as its data.
const MIN_TOTAL_POWER: f64 = 1.2;
/// The same, when measured in time: caches and garbage collection make time
/// grow a little faster than the data, even in a good program.
const MIN_TOTAL_POWER_IN_TIME: f64 = 1.35;
const MIN_SHARE: f64 = 0.05;
/// A run with less than this is too small to compare.
const MIN_SAMPLES: usize = 100;
const MIN_SECONDS: f64 = 0.1;
/// `INTERVAL` in pysample.py.
const SAMPLE_SECONDS: f64 = 0.002;

/// Work done by one function of the program, including libraries it calls.
#[derive(Default)]
struct Cost {
    work: f64,
    location: Option<Location>,
    /// Who mostly calls it, nearest first, such as `bullet (states.py:1383)`.
    callers: Vec<String>,
}

struct Run {
    total: f64,
    /// The work that one sample stands for.
    unit: f64,
    enough: bool,
    /// The program ended with an error, so it may have stopped early.
    failed: bool,
    functions: BTreeMap<String, Cost>,
}

pub struct Grower {
    name: String,
    pub power: f64,
    grew: f64,
    share: f64,
}

const FIX: &str = "it probably goes through all the data again for every item. Look things up in a
       map or set, remember earlier results, or stop as soon as the answer is known.";

pub fn run(args: &[String]) -> Result<(), String> {
    let (run_for, args) = target::take_option(args, "--for");
    if let Some(seconds) = run_for {
        target::set_run_for(&seconds)?;
    }
    let (times, commands) = target::take_option(&args, "--times");
    let times = times.map(|n| n.parse::<f64>().map_err(|_| "--times needs a number, such as 4")).transpose()?;
    let [small, big] = &commands[..] else {
        return Err("grow needs two quoted commands: a small input and a bigger one".into());
    };
    let (small, big) = (split_words(small)?, split_words(big)?);
    let times = times.or_else(|| size_ratio(&small, &big)).ok_or(
        "Can't tell how much bigger the second input is. Say so with --times, for example --times 4",
    )?;
    if times < 1.5 {
        return Err(format!("The second input must be at least 1.5x bigger, but it is {times:.2}x."));
    }
    target::find_target(&small)?;
    let language = target::find_target(&big)?.language;
    let (before, after) = (measure(&small)?, measure(&big)?);

    println!("\n--- slowfinder grow: the data is {times:.1}x bigger ---");
    let mut notes: Vec<String> = Vec::new();
    for (run, name) in [(&before, "small"), (&after, "bigger")] {
        if run.failed {
            notes.push(format!("CAREFUL: the {name} run ended with an error, so it may have stopped early."));
        }
    }
    let grew = after.total / before.total;
    let mut growers = Vec::new();
    if !before.enough {
        notes.push("The small run was too short to compare. Make both inputs bigger.".into());
    } else {
        notes.push(format!("The whole program did {grew:.1}x more work."));
        let in_time = language == Language::Python || perf::sensors().cores.is_empty();
        if in_time && language != Language::Python {
            notes.push("This computer gives no CPU counters, so work was measured as CPU time, which is less exact.".into());
        }
        growers = judge(&before, &after, times, language);
        let min_total = if in_time { MIN_TOTAL_POWER_IN_TIME } else { MIN_TOTAL_POWER };
        if growers.is_empty() && grew < 1.1 {
            notes.push("That is hardly any more, so this says nothing. Does it really use the bigger input?".into());
        } else if growers.is_empty() && grew.ln() / times.ln() >= min_total {
            notes.push("That is more than it should be, but no single function stands out. Try a bigger input.".into());
        } else if growers.is_empty() {
            notes.push("Found nothing that grows much faster than the data.".into());
        }
    }
    for note in &notes {
        println!("{note}");
    }
    let mut findings = Vec::new();
    for g in &growers {
        println!("\nGROWS TOO FAST: {}", g.name);
        let cost = &after.functions[&g.name];
        if let Some(l) = &cost.location {
            println!("  at {}:{}\n     {}", l.file, l.line, l.text);
        }
        if !cost.callers.is_empty() {
            println!("  mostly called from: {}", cost.callers.join(", from "));
        }
        let why = [
            format!("with {times:.1}x more data, it did at least {:.1}x more work.", g.grew),
            format!("If that goes on, 10x more data means about {:.0}x more work.", 10f64.powf(g.power)),
        ];
        println!("  why: {}\n       {}", why[0], why[1]);
        println!("  fix: {FIX}");
        println!("  worth it? this is {:.0}% of the work in the bigger run, and that share keeps rising.", g.share * 100.0);
        let place = cost.location.as_ref().map(|l| (l.file.as_str(), l.line));
        let Json::Object(mut fields) = json::finding(&g.name, place, &cost.callers, &why, FIX, g.share) else { continue };
        fields.push(("grew", g.grew.into()));
        findings.push(Json::Object(fields));
    }
    json::save_result(vec![
        ("times", times.into()),
        ("grew", grew.into()),
        ("enough", before.enough.into()),
        ("notes", notes[..].into()),
        ("findings", Json::List(findings)),
    ]);
    Ok(())
}

fn judge(before: &Run, after: &Run, times: f64, language: Language) -> Vec<Grower> {
    // Java and Node start out interpreting code and compile it later, which
    // moves work between functions. Only trust growth the whole program shows.
    let compiles_while_running = matches!(language, Language::Java | Language::JavaScript);
    if compiles_while_running && after.total < before.total * times {
        return Vec::new();
    }
    // Interpreted code has no name, so in the small run this work could belong
    // to any function. Counting it makes growth look smaller, never bigger.
    let named: f64 = before.functions.values().map(|c| c.work).sum();
    let unnamed = if compiles_while_running { (before.total - named).max(0.0) } else { 0.0 };
    let mut found: Vec<Grower> = after
        .functions
        .iter()
        .filter_map(|(name, cost)| {
            let old = before.functions.get(name).map_or(0.0, |c| c.work);
            let old = at_most(old, before.unit) + unnamed;
            let grew = cost.work / old;
            let power = grew.ln() / times.ln();
            let share = cost.work / after.total;
            (power >= MIN_POWER && share >= MIN_SHARE).then(|| Grower { name: name.clone(), power, grew, share })
        })
        .collect();
    found.sort_by(|a, b| b.share.total_cmp(&a.share));
    // A function and the one it calls are one problem, so report it once.
    let callers: Vec<Option<String>> =
        found.iter().map(|g| after.functions[&g.name].callers.first().map(|c| base_name(c).to_string())).collect();
    let mut kept = Vec::new();
    for (i, g) in found.into_iter().enumerate() {
        if !callers[..i].iter().flatten().any(|c| c == base_name(&g.name)) {
            kept.push(g);
        }
    }
    kept
}

/// Sampling is random: a count of n is usually within 2 * sqrt(n) of the truth.
/// Taking the high end makes growth look smaller, never bigger.
fn at_most(work: f64, unit: f64) -> f64 {
    let n = (work / unit).max(1.0);
    (n + 2.0 * n.sqrt() + 2.0) * unit
}

/// `find (app.js:10)` becomes `find`.
fn base_name(name: &str) -> &str {
    name.rsplit_once(" (").map_or(name, |(n, _)| n)
}

fn measure(command: &[String]) -> Result<Run, String> {
    let target = target::detect(command);
    let work = WorkDir::new()?;
    if target.language == Language::Python {
        let (rows, failed) = python::sample(&target, &work)?;
        return Ok(Run { failed, ..python_run(&rows, &python::paths(&work)) });
    }
    let (samples, failed) = perf::record(&target, &work, Measure::Work)?;
    let samples: Vec<_> = samples
        .iter()
        .filter(|s| s.kind == Kind::Cycles && !is_background(s, target.language))
        .collect();
    let total: u64 = samples.iter().map(|s| s.weight).sum();
    // Java merges small functions into others, so compare whole classes.
    let group = |f: &Frame| match target.language {
        Language::Java => project_class(&f.function).unwrap_or(&f.function).to_string(),
        _ => f.function.clone(),
    };
    let mut functions: HashMap<String, Vec<(&Frame, u64, u64)>> = HashMap::new();
    for s in &samples {
        let mut frames = std::iter::once(&s.at).chain(&s.callers).enumerate();
        if let Some((depth, f)) = frames.find(|(_, f)| is_own(f, target.language)) {
            functions.entry(group(f)).or_default().push((f, s.weight, depth.min(1) as u64));
        }
    }
    let cost = |frames: Vec<(&Frame, u64, u64)>| {
        let work = frames.iter().map(|(_, w, _)| *w).sum::<u64>() as f64;
        // Looking up lines is slow, so only do it for functions that matter.
        let matters = work >= MIN_SHARE * total as f64;
        Cost { work, location: if matters { top_line(frames.into_iter()).map(|(_, l)| l) } else { None }, callers: Vec::new() }
    };
    let mut functions: BTreeMap<String, Cost> =
        functions.into_iter().map(|(n, f)| (short_name(&n), cost(f))).collect();
    for (name, cost) in functions.iter_mut().filter(|(_, c)| c.work >= MIN_SHARE * total as f64) {
        let chains = samples.iter().filter_map(|s| {
            let mut own = std::iter::once(&s.at).chain(&s.callers).filter(|f| is_own(f, target.language));
            let first = own.next().filter(|f| short_name(&group(f)) == *name)?;
            Some((own.filter(|f| f.function != first.function).take(3).collect::<Vec<_>>(), s.weight as f64))
        });
        let usual = usual_path(chains.collect(), |f| &f.function);
        cost.callers = usual.into_iter().map(|f| describe_caller(f)).collect();
    }
    Ok(Run {
        total: total as f64,
        unit: total as f64 / samples.len().max(1) as f64,
        enough: samples.len() >= MIN_SAMPLES,
        failed,
        functions,
    })
}

/// Follows the callers from the nearest one out, for as long as one of them
/// clearly stands out.
fn usual_path<T: Copy>(mut chains: Vec<(Vec<T>, f64)>, key: impl Fn(&T) -> &str) -> Vec<T> {
    let total: f64 = chains.iter().map(|(_, w)| w).sum();
    let mut path = Vec::new();
    for depth in 0.. {
        let mut weights: BTreeMap<String, (f64, T)> = BTreeMap::new();
        for (chain, w) in &chains {
            if let Some(c) = chain.get(depth) {
                weights.entry(key(c).to_string()).or_insert((0.0, *c)).0 += w;
            }
        }
        let Some((name, (w, caller))) = weights.into_iter().max_by(|a, b| a.1 .0.total_cmp(&b.1 .0)) else { break };
        if w < total * 0.4 {
            break;
        }
        path.push(caller);
        chains.retain(|(chain, _)| chain.get(depth).is_some_and(|c| key(c) == name));
    }
    path
}

fn describe_caller(frame: &Frame) -> String {
    let name = plain_name(&display_name(&frame.function));
    // A caller's address is the instruction after the call, so step back.
    let place = top_line(std::iter::once((frame, 1, 1)));
    if let Some((_, l)) = place {
        return format!("{name} ({}:{})", file_name(&l.file), l.line);
    }
    // Scripts at least say where the function starts.
    let script = frame.function.contains(" /") || frame.function.contains(" file://");
    match frame.function.rsplit('/').next().and_then(|f| f.split(':').next()) {
        Some(file) if script => format!("{name} ({file}:{})", line_of(&frame.function)),
        _ => name,
    }
}

/// `app::run(std::string const&)` becomes `app::run`.
fn plain_name(function: &str) -> String {
    let name = function.replace("(anonymous namespace)::", "");
    name.split('(').next().unwrap_or(&name).trim().to_string()
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned())
}

/// Keeps the file for scripts, since two of them can have the same function.
fn short_name(function: &str) -> String {
    let name = display_name(function);
    match function.rsplit('/').next().and_then(|f| f.split(':').next()) {
        Some(file) if name != function => format!("{} ({file}:{})", name.trim(), line_of(function)),
        _ => name,
    }
}

fn line_of(function: &str) -> &str {
    function.rsplit(':').nth(1).unwrap_or("?")
}

fn python_run(rows: &[python::Row], paths: &[python::Path]) -> Run {
    let total: f64 = rows.iter().map(|r| r.python + r.library).sum();
    let mut functions: BTreeMap<String, Cost> = BTreeMap::new();
    let mut top: HashMap<String, f64> = HashMap::new();
    for r in rows {
        let spent = r.python + r.library;
        let name = format!("{} ({})", r.function, file_name(&r.file));
        let cost = functions.entry(name.clone()).or_default();
        cost.work += spent;
        if spent > *top.get(&name).unwrap_or(&0.0) {
            top.insert(name, spent);
            let source = std::fs::read_to_string(&r.file).unwrap_or_default();
            let text = source.lines().nth(r.line.saturating_sub(1)).unwrap_or("").trim().to_string();
            cost.location = Some(Location { file: r.file.clone(), line: r.line, text });
        }
    }
    for (name, cost) in &mut functions {
        let own = paths.iter().filter(|p| format!("{} ({})", p.function, file_name(&p.file)) == *name);
        let chains = own.map(|p| (p.callers.iter().collect(), p.spent)).collect();
        let usual = usual_path(chains, |c: &&(String, usize, String)| &c.2);
        cost.callers = usual.iter().map(|(file, line, f)| format!("{f} ({}:{line})", file_name(file))).collect();
    }
    Run { total, unit: SAMPLE_SECONDS, enough: total >= MIN_SECONDS, failed: false, functions }
}

/// How much bigger the input is, from the one argument that differs.
fn size_ratio(small: &[String], big: &[String]) -> Option<f64> {
    if small.len() != big.len() {
        return None;
    }
    let mut ratios = small.iter().zip(big).filter(|(a, b)| a != b).map(|(a, b)| {
        if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
            return (a > 0.0).then(|| b / a);
        }
        let size = |p: &str| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len() as f64);
        Some(size(b)? / size(a)?.max(1.0))
    });
    let first = ratios.next()??;
    // With several differences there is no single answer.
    ratios.next().is_none().then_some(first)
}

/// Splits a command into words, like a shell does for simple quotes.
pub fn split_words(command: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    match (quote, words.is_empty()) {
        (Some(_), _) => Err(format!("Unclosed quote in: {command}")),
        (None, true) => Err("Empty command".into()),
        (None, false) => Ok(words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_of(functions: &[(&str, f64)]) -> Run {
        let functions: BTreeMap<_, _> =
            functions.iter().map(|(n, w)| (n.to_string(), Cost { work: *w, ..Default::default() })).collect();
        Run { total: functions.values().map(|c| c.work).sum(), unit: 0.001, enough: true, failed: false, functions }
    }

    #[test]
    fn flags_square_growth_but_not_sorting() {
        let before = run_of(&[("search", 100.0), ("sort", 100.0), ("tiny", 0.0)]);
        let after = run_of(&[("search", 1590.0), ("sort", 460.0), ("tiny", 7.0)]);
        let found = judge(&before, &after, 4.0, Language::Native);
        assert_eq!(found.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["search"]);
        assert!((found[0].power - 2.0).abs() < 0.01);
    }

    #[test]
    fn ignores_work_that_only_moved_after_compiling() {
        let before = run_of(&[("f", 10.0), ("interpreter", 390.0)]);
        let after = run_of(&[("f", 700.0), ("interpreter", 400.0)]);
        assert!(judge(&before, &after, 4.0, Language::Java).is_empty());
    }

    #[test]
    fn unnamed_java_work_does_not_inflate_growth() {
        let mut before = run_of(&[("Unique", 1.0)]);
        before.total = 100.0;
        let after = run_of(&[("Unique", 900.0)]);
        let found = judge(&before, &after, 3.0, Language::Java);
        assert!((8.5..=9.0).contains(&found[0].grew));
    }

    #[test]
    fn follows_the_usual_callers() {
        let chains = vec![(vec!["get", "bullet"], 50.0), (vec!["get", "links"], 45.0), (vec!["other"], 5.0)];
        assert_eq!(usual_path(chains, |c| c), ["get", "bullet"]);
        let spread = (0..5).map(|i| (vec![["a", "b", "c", "d", "e"][i]], 1.0)).collect();
        assert!(usual_path(spread, |c: &&str| c).is_empty());
    }

    #[test]
    fn a_few_stray_samples_are_not_growth() {
        // A steady 4x growth, but the small run happened to catch only 6 of 12.
        let mut before = run_of(&[("f", 6.0), ("rest", 240.0)]);
        before.unit = 1.0;
        let after = run_of(&[("f", 50.0), ("rest", 940.0)]);
        assert!(judge(&before, &after, 4.0, Language::Native).is_empty());
    }

    #[test]
    fn shortens_c_plus_plus_names() {
        assert_eq!(plain_name("(anonymous namespace)::Check::run(Token const*, int)"), "Check::run");
        assert_eq!(plain_name("find"), "find");
    }

    #[test]
    fn reads_commands() {
        assert_eq!(split_words("app 'a b' \"\" c").unwrap(), ["app", "a b", "", "c"]);
        assert!(split_words("app 'a").is_err());
        let words = |s: &str| split_words(s).unwrap();
        assert_eq!(size_ratio(&words("app 100 x"), &words("app 400 x")), Some(4.0));
        assert_eq!(size_ratio(&words("app 1 2"), &words("app 2 4")), None);
        assert_eq!(size_ratio(&words("app x"), &words("app y")), None);
    }
}
