//! Finds time the program spends waiting instead of computing.

use crate::binary::{self, Location, Segments};
use crate::json::{self, Json};
use crate::target::{self, Language, Target, WorkDir};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

const PYTHON_HOOK: &str = include_str!("pywait.py");
const NODE_HOOK: &str = include_str!("wait_hook.cjs");
const NATIVE_HOOK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/waitlib.so"));
const JAVA_DUMP: &str = include_str!("WaitDump.java");

/// Part of the total run time a line must spend waiting to be reported.
const MIN_SHARE: f64 = 0.10;
const MIN_SECONDS: f64 = 0.05;
/// Shorter waits are normal, and cost too much to look at one by one.
const MIN_WAIT: f64 = 0.0003;
/// From here on, waits on one line are a pattern and not a single event.
const MANY: usize = 5;
/// With this many at the same time, the program already overlaps its waits.
const OVERLAPPED: f64 = 3.0;
const MAX_SHOWN: usize = 6;

/// System calls that can wait. Everything else runs at full speed.
const SYSCALLS: [&str; 33] = [
    "read", "readv", "pread64", "write", "writev", "pwrite64", "recvfrom", "recvmsg", "sendto", "sendmsg",
    "connect", "accept", "accept4", "poll", "ppoll", "select", "pselect6", "epoll_wait", "epoll_pwait",
    "epoll_pwait2", "futex", "nanosleep", "clock_nanosleep", "fsync", "fdatasync", "msync", "sync_file_range",
    "wait4", "waitid", "flock", "io_uring_enter", "restart_syscall", "syncfs",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Network,
    /// More of an answer that already started to arrive.
    Stream,
    Disk,
    /// Making sure that written data is really on the disk.
    Save,
    Database,
    Sleep,
    Lock,
    Process,
    /// A library call that waited for something unknown.
    Other,
    /// Waiting for other threads to finish, or for work to do. That is
    /// normal: the question is what the others are doing.
    Idle,
    /// Reading modules while the program starts. Slow only the first time,
    /// before the computer keeps the files in memory.
    Import,
}

impl Kind {
    fn parse(name: &str) -> Kind {
        match name {
            "network" => Kind::Network,
            "stream" => Kind::Stream,
            "disk" => Kind::Disk,
            "save" => Kind::Save,
            "database" => Kind::Database,
            "sleep" => Kind::Sleep,
            "lock" => Kind::Lock,
            "process" => Kind::Process,
            "other" => Kind::Other,
            "import" => Kind::Import,
            _ => Kind::Idle,
        }
    }

    /// Whether this kind of wait can be a problem to report.
    fn counts(self) -> bool {
        !matches!(self, Kind::Idle | Kind::Import)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Place {
    file: String,
    line: usize,
    function: String,
}

#[derive(Debug, Clone)]
struct Wait {
    start: f64,
    end: f64,
    /// For Node: whether an `await` or a plain callback. Else "main" for the
    /// main thread.
    source: String,
    kind: Kind,
    detail: String,
    /// The program's own code, nearest first.
    places: Vec<Place>,
}

struct Finding {
    kind: Kind,
    detail: String,
    place: Place,
    callers: Vec<Place>,
    count: usize,
    /// Time with at least one of these waits going on.
    covered: f64,
    /// How many of them go on at the same time, on average.
    overlap: f64,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (_, args) = target::leading_options(args, &["--for"])?;
    let target = target::find_target(args)?;
    let work = WorkDir::new()?;
    let (waits, total) = record(&target, &work)?;
    let findings = judge(&waits, total);
    let all: Vec<(f64, f64)> =
        waits.iter().filter(|w| w.kind.counts() && !w.places.is_empty()).map(|w| (w.start, w.end)).collect();
    let waiting = covered(all).min(total);
    // Waits of the main thread that can't be tied to a line or a cause.
    let unclear =
        waits.iter().filter(|w| w.source == "main" && w.kind != Kind::Import && (w.kind == Kind::Idle || w.places.is_empty()));
    let unclear = covered(unclear.map(|w| (w.start, w.end)).collect()).min(total);
    println!(
        "\n--- slowfinder wait: ran for {}, and waited in {} of that ({:.0}%) ---",
        seconds(total),
        seconds(waiting),
        100.0 * waiting / total
    );
    let card = crate::gpu::last_use();
    let card_busy = card.as_ref().is_some_and(|u| u.share >= crate::gpu::MOSTLY);
    let note = if !findings.is_empty() || card_busy {
        String::new()
    } else if waiting < total * MIN_SHARE && unclear >= total * MIN_SHARE {
        format!(
            "Its main thread spent {} waiting for events or for its other threads.\n\
             That can be normal, or a library is waiting in a way this tool can't see into.",
            seconds(unclear)
        )
    } else if waiting < total * MIN_SHARE {
        "It hardly waits for anything. If it is slow, `slowfinder find` or `grow` can say why.".into()
    } else {
        "Found no single line to blame: the waits are short, spread out, or already overlap.".into()
    };
    if !note.is_empty() {
        println!("{note}");
    }
    let mut notes: Vec<Json> = Vec::new();
    if !note.is_empty() {
        notes.push(note.into());
    }
    let mut shown: Vec<Json> = Vec::new();
    if let Some(card) = card.as_ref().filter(|_| card_busy) {
        println!("\nWAITING: the graphics card\n  why: {}\n  fix: {}", card.why(), crate::gpu::Use::FIX);
        shown.push(json::finding("the graphics card", None, &[], &[card.why()], crate::gpu::Use::FIX, card.share));
    } else if let Some(card) = card.as_ref().and_then(|u| u.note()) {
        println!("{card}");
        notes.push(card.into());
    }
    shown.extend(findings.iter().take(MAX_SHOWN).map(|f| show(f, total, target.language)));
    json::save_result(vec![
        ("total", total.into()),
        ("waiting", waiting.into()),
        ("unclear", unclear.into()),
        ("notes", Json::List(notes)),
        ("findings", Json::List(shown)),
    ]);
    Ok(())
}

/// Prints a finding and returns it for the dashboard.
fn show(f: &Finding, total: f64, language: Language) -> Json {
    println!("\nWAITING: {}", f.place.function);
    let file = source_file(&f.place.file, language);
    let source = std::fs::read_to_string(&file).unwrap_or_default();
    let mut line = f.place.line;
    if language == Language::Java && f.kind == Kind::Lock {
        line = synchronized_line(&source, line);
    }
    println!("  at {file}:{line}");
    if let Some(text) = line.checked_sub(1).and_then(|n| source.lines().nth(n)) {
        println!("     {}", text.trim());
    }
    let list: Vec<String> =
        f.callers.iter().map(|c| format!("{} ({}:{})", c.function, base_name(&c.file), c.line)).collect();
    if !list.is_empty() {
        println!("  mostly called from: {}", list.join(", from "));
    }
    let (why, fix) = explain(f);
    println!("  why: {why}");
    println!("  fix: {fix}");
    println!("  worth it? this is {:.0}% of the total run time.", 100.0 * f.covered / total);
    println!("  next: make the change, then check it with `slowfinder prove`.");
    json::finding(&f.place.function, Some((&file, line)), &list, &[why], fix, f.covered / total)
}

fn explain(f: &Finding) -> (String, &'static str) {
    let what = match f.kind {
        Kind::Network if f.detail.is_empty() => "for the network".to_string(),
        Kind::Network if f.detail.ends_with(" parts") => {
            format!("for the network ({} requests)", f.detail.trim_end_matches(" parts"))
        }
        Kind::Network => format!("for an answer from {}", f.detail),
        Kind::Stream if f.detail.is_empty() => "for the rest of an answer from the network".into(),
        Kind::Stream => format!("for the rest of an answer from {}", f.detail),
        Kind::Disk => "for the disk".into(),
        Kind::Save => "for the disk to confirm a save".into(),
        Kind::Database => "for the database".into(),
        Kind::Sleep => "because the code asks for a pause".into(),
        Kind::Lock => "for a lock that another part of the program was holding".into(),
        Kind::Process => "for another program to finish".into(),
        Kind::Other if f.detail.is_empty() => "for something outside the program".into(),
        Kind::Other => format!("inside `{}`", f.detail),
        Kind::Idle => "for other threads".into(),
        Kind::Import => "while loading modules".into(),
    };
    let many = f.count >= MANY;
    let times = match f.count {
        1 => "once".to_string(),
        n => format!("{n} times"),
    };
    let order = if f.overlap >= 1.5 {
        format!(", about {:.0} at a time", f.overlap)
    } else if f.kind == Kind::Stream {
        String::new()
    } else if many {
        ", one after another".into()
    } else {
        String::new()
    };
    let why = format!("it waited {what} {times}{order}. That took {}.", seconds(f.covered));
    let fix = match (f.kind, many) {
        (Kind::Network, true) if f.overlap >= 1.5 => "allow more requests at the same time, or ask for everything in one request.",
        (Kind::Network, true) => "ask for everything in one request. Or, if the requests don't need each other's answers,\n       send them at the same time.",
        (Kind::Network, false) if f.detail.ends_with(" parts") => "make fewer requests, remember earlier answers, or allow more at the same time.",
        (Kind::Network, false) => "the answer itself is slow. Ask for less, remember the answer, or do other work meanwhile.",
        (Kind::Database, true) => "do it in fewer, bigger queries, and group changes into one transaction.",
        (Kind::Database, false) => "the query itself is slow. Check that it uses an index, or ask for less.",
        (Kind::Save, true) => "save many changes at once instead of one by one. Until then, a crash can lose the latest ones.",
        (Kind::Save, false) => "save less often, or save in the background.",
        (Kind::Stream, _) => "the answer is big, or sent slowly. Ask for less or for compressed data, or fetch several\n       answers at the same time.",
        (Kind::Disk, true) => "read or write in fewer, bigger pieces.",
        (Kind::Disk, false) => "read or write less, or do other work meanwhile.",
        (Kind::Sleep, _) => "wait for the thing itself instead of a fixed time, or make the pause shorter.",
        (Kind::Lock, _) => "hold the lock for less time: do the slow work before taking it. Or give each thread its own data.",
        (Kind::Process, true) => "start the other program once for all the work, or run several at the same time.",
        (Kind::Process, false) => "do other work while it runs, or make that program faster.",
        (Kind::Other, true) => "do it in fewer, bigger calls, or several at the same time if they don't depend on each other.",
        (Kind::Other, false) | (Kind::Idle, _) | (Kind::Import, _) => "do other work meanwhile, or remember the result.",
    };
    (why, fix)
}

fn judge(waits: &[Wait], total: f64) -> Vec<Finding> {
    // A callback inside something that is awaited is the same wait twice.
    let awaited: BTreeSet<(&str, usize)> = waits
        .iter()
        .filter(|w| w.source == "await")
        .filter_map(|w| w.places.first())
        .map(|p| (p.file.as_str(), p.line))
        .collect();
    let repeated = |w: &Wait| {
        w.source == "callback" && w.places.iter().any(|p| awaited.contains(&(p.file.as_str(), p.line)))
    };
    let mut lines: BTreeMap<(&str, usize, Kind), Vec<&Wait>> = BTreeMap::new();
    for w in waits.iter().filter(|w| w.kind.counts() && !repeated(w)) {
        if let Some(p) = w.places.first() {
            lines.entry((&p.file, p.line, w.kind)).or_default().push(w);
        }
    }
    // A few waits on a line can be unclear. They are most likely like the rest.
    let unclear: Vec<_> = lines.keys().filter(|(_, _, k)| *k == Kind::Other).copied().collect();
    for key in unclear {
        let same_line = lines.iter().filter(|((f, l, k), _)| (*f, *l) == (key.0, key.1) && *k != Kind::Other);
        let biggest = same_line.max_by_key(|(_, group)| group.len()).map(|(k, group)| (*k, group.len()));
        if biggest.is_some_and(|(_, n)| n >= lines[&key].len()) {
            let moved = lines.remove(&key).unwrap_or_default();
            lines.entry(biggest.unwrap_or((key, 0)).0).or_default().extend(moved);
        }
    }
    let mut found: Vec<Finding> = Vec::new();
    for ((_, _, kind), group) in lines {
        let sum: f64 = group.iter().map(|w| w.end - w.start).sum();
        let covered = covered(group.iter().map(|w| (w.start, w.end)).collect());
        let overlap = sum / covered.max(1e-9);
        if covered < MIN_SECONDS || covered < total * MIN_SHARE {
            continue;
        }
        // Overlapping is the cure for every wait except one for a lock.
        if overlap >= OVERLAPPED && kind != Kind::Lock {
            continue;
        }
        found.push(Finding {
            kind,
            detail: most_common(group.iter().map(|w| w.detail.as_str())),
            place: group[0].places[0].clone(),
            callers: usual_callers(&group),
            count: group.len(),
            covered,
            overlap,
        });
    }
    found.sort_by(|a, b| b.covered.total_cmp(&a.covered));
    found
}

/// Total time that at least one of the intervals covers.
fn covered(mut intervals: Vec<(f64, f64)>) -> f64 {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut sum, mut reached) = (0.0, f64::MIN);
    for (start, end) in intervals {
        sum += (end - start.max(reached)).max(0.0);
        reached = reached.max(end);
    }
    sum
}

/// The value shared by more than half, or nothing.
fn most_common<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let (mut counts, mut total) = (BTreeMap::new(), 0);
    for v in values {
        *counts.entry(v).or_insert(0) += 1;
        total += 1;
    }
    let top = counts.into_iter().max_by_key(|(_, n)| *n);
    top.filter(|(_, n)| n * 2 > total).map_or(String::new(), |(v, _)| v.to_string())
}

fn usual_callers(group: &[&Wait]) -> Vec<Place> {
    let mut counts: HashMap<String, (usize, &Wait)> = HashMap::new();
    for w in group {
        let key: String = w.places[1..].iter().map(|p| format!("{}:{} ", p.file, p.line)).collect();
        counts.entry(key).or_insert((0, w)).0 += 1;
    }
    let top = counts.into_values().max_by_key(|(n, _)| *n);
    top.filter(|(n, _)| n * 2 > group.len()).map_or(Vec::new(), |(_, w)| w.places[1..].iter().take(3).cloned().collect())
}

fn seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.2} s")
    }
}

fn base_name(path: &str) -> String {
    Path::new(path).file_name().map_or(path.to_string(), |f| f.to_string_lossy().into_owned())
}

/// Java reports the first line inside a `synchronized` block.
fn synchronized_line(source: &str, line: usize) -> usize {
    let lines: Vec<&str> = source.lines().collect();
    let above = (line.saturating_sub(3)..=line).rev().filter(|n| *n > 0);
    above.into_iter().find(|n| lines.get(n - 1).is_some_and(|l| l.contains("synchronized"))).unwrap_or(line)
}

/// Java only records `app/Main.java`, so look for that file.
fn source_file(file: &str, language: Language) -> String {
    match language {
        Language::Java => binary::find_source(file).unwrap_or_else(|| file.to_string()),
        _ => file.to_string(),
    }
}

fn record(target: &Target, work: &WorkDir) -> Result<(Vec<Wait>, f64), String> {
    match target.language {
        Language::Python => {
            let script = target.command.get(1).filter(|a| !a.starts_with('-'));
            if script.is_none() {
                return Err("For Python, give a script: slowfinder wait app.py [args]".into());
            }
            let (hook, out) = (work.0.join("pywait.py"), work.0.join("waits"));
            save(&hook, PYTHON_HOOK)?;
            let mut command = Command::new(&target.command[0]);
            let total = start(command.arg(&hook).arg(&out).args(&target.command[1..]))?;
            Ok((rows(&out, 1.0)?, total))
        }
        Language::JavaScript => {
            let (hook, out) = (work.0.join("wait_hook.cjs"), work.0.join("waits"));
            save(&hook, NODE_HOOK)?;
            let mut command = Command::new(&target.command[0]);
            command.arg("--require").arg(&hook).args(&target.command[1..]).env("SLOWFINDER_WAITS", &out);
            let total = start(&mut command)?;
            let mut waits = Vec::new();
            for entry in std::fs::read_dir(&work.0).map_err(|e| e.to_string())?.flatten() {
                if entry.file_name().to_string_lossy().starts_with("waits.") {
                    waits.extend(rows(&entry.path(), 1000.0)?);
                }
            }
            Ok((waits, total))
        }
        Language::Java => java(target, work),
        Language::Native => native(target, work),
    }
}

fn save(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Runs the program and returns how long it took.
fn start(command: &mut Command) -> Result<f64, String> {
    start_with_id(command).map(|(total, _)| total)
}

/// Also returns the process id.
fn start_with_id(command: &mut Command) -> Result<(f64, u32), String> {
    let begin = Instant::now();
    let (status, id) = target::run_to_end(command)
        .map_err(|e| format!("Could not start {}: {e}", command.get_program().to_string_lossy()))?;
    crate::target::check_end(&status);
    Ok((begin.elapsed().as_secs_f64(), id))
}

/// Reads `start end source kind detail (file line function)...`.
fn rows(path: &Path, per_second: f64) -> Result<Vec<Wait>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|_| "The program ended before its waits could be saved.".to_string())?;
    Ok(text.lines().filter_map(|l| parse_row(l, per_second)).collect())
}

fn parse_row(line: &str, per_second: f64) -> Option<Wait> {
    let f: Vec<&str> = line.split('\t').collect();
    let [start, end, source, kind, detail, places @ ..] = &f[..] else { return None };
    let places = places.chunks_exact(3).filter_map(|p| {
        Some(Place { file: p[0].into(), line: p[1].parse().ok()?, function: p[2].into() })
    });
    let (start, end): (f64, f64) = (start.parse().ok()?, end.parse().ok()?);
    let (start, end) = (start / per_second, end / per_second);
    (end - start >= MIN_WAIT).then(|| Wait {
        start,
        end,
        source: source.to_string(),
        kind: Kind::parse(kind),
        detail: detail.to_string(),
        places: places.collect(),
    })
}

fn java(target: &Target, work: &WorkDir) -> Result<(Vec<Wait>, f64), String> {
    let (settings, recording, dump) =
        (work.0.join("waits.jfc"), work.0.join("waits.jfr"), work.0.join("WaitDump.java"));
    let events = [
        "SocketRead", "SocketWrite", "SocketConnect", "FileRead", "FileWrite", "FileForce", "ThreadSleep",
        "JavaMonitorEnter", "JavaMonitorWait", "ThreadPark",
    ];
    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<configuration version=\"2.0\">\n");
    for e in events {
        // Even quick sends matter: they tell a new answer from more of the same.
        let threshold = if matches!(e, "SocketWrite" | "SocketConnect") { "0 ns" } else { "300 us" };
        text += &format!("<event name=\"jdk.{e}\"><setting name=\"enabled\">true</setting><setting name=\"stackTrace\">true</setting><setting name=\"threshold\">{threshold}</setting><setting name=\"throttle\">off</setting></event>\n");
    }
    save(&settings, &(text + "</configuration>\n"))?;
    save(&dump, JAVA_DUMP)?;
    let mut command = target.command.clone();
    let record = format!("-XX:StartFlightRecording=filename={},settings={}", recording.display(), settings.display());
    let quiet = ["-Xlog:jfr*=off", "-Xlog:jfr+startup=off", "-XX:FlightRecorderOptions=stackdepth=256"];
    command.splice(1..1, quiet.map(String::from).into_iter().chain([record]));
    let total = start(Command::new(&command[0]).args(&command[1..]))?;
    let output = Command::new(&command[0])
        .arg(&dump)
        .arg(&recording)
        .output()
        .map_err(|e| format!("Could not read Java's recording: {e}"))?;
    if !output.status.success() {
        return Err(format!("Could not read Java's recording:\n{}", String::from_utf8_lossy(&output.stderr)));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok((text.lines().filter_map(|l| parse_row(l, 1.0)).collect(), total))
}

/// One system call that waited, as strace saw it.
struct Call {
    start: f64,
    end: f64,
    name: String,
    args: String,
    /// Binary, function and file offset, nearest first.
    frames: Vec<(String, String, u64)>,
}

/// Adds a small library to the program that times the calls that can wait.
fn native(target: &Target, work: &WorkDir) -> Result<(Vec<Wait>, f64), String> {
    if binary::is_static(&target.command[0]) {
        return native_static(target, work);
    }
    let (library, out) = (work.0.join("waitlib.so"), work.0.join("waits"));
    std::fs::write(&library, NATIVE_HOOK).map_err(|e| e.to_string())?;
    save(&out, "")?;
    let mut command = Command::new(&target.command[0]);
    command.args(&target.command[1..]).env("LD_PRELOAD", &library).env("SLOWFINDER_WAITS", &out);
    let (total, id) = start_with_id(&mut command)?;
    let text = std::fs::read(&out).map_err(|e| e.to_string())?;
    Ok((locate_native(&String::from_utf8_lossy(&text), id), total))
}

/// Reads `start end process thread kind detail (binary address)...`.
fn locate_native(text: &str, main: u32) -> Vec<Wait> {
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).filter(|r: &Vec<&str>| r.len() >= 6).collect();
    // The address is the instruction after the call, so step back.
    let frame = |f: &[&str]| Some((f[0].to_string(), u64::from_str_radix(f.get(1)?, 16).ok()?.saturating_sub(1)));
    let mut wanted: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for (bin, address) in rows.iter().flat_map(|r| r[6..].chunks(2)).filter_map(frame).filter(|(b, _)| !is_library(b)) {
        wanted.entry(bin).or_default().insert(address);
    }
    let mut calls = HashMap::new();
    for (bin, addresses) in wanted {
        let addresses: Vec<u64> = addresses.into_iter().collect();
        for (address, call) in addresses.iter().zip(binary::own_calls(&bin, &addresses)) {
            calls.insert((bin.clone(), *address), call);
        }
    }
    let to_wait = |r: &Vec<&str>| {
        let frames: Vec<_> = r[6..].chunks(2).filter_map(frame).filter_map(|f| calls.get(&f)).collect();
        let kind = match r[4] {
            // Rust: the names of its own library tell a lock from the rest.
            "futex" => {
                let inside = frames.iter().take_while(|(_, own)| own.is_none());
                let names: Vec<&String> = inside.flat_map(|(names, _)| names).collect();
                let has = |words: &[&str]| names.iter().any(|n| words.iter().any(|w| n.contains(w)));
                let lock = has(&["Mutex", "mutex", "RwLock", "rwlock"]) && !has(&["Condvar", "condvar", "park", "Once", "join"]);
                if lock { Kind::Lock } else { Kind::Idle }
            }
            name => Kind::parse(name),
        };
        let places = frames.iter().filter_map(|(_, own)| own.as_ref()).map(|(function, l)| Place {
            file: l.file.clone(),
            line: l.line,
            function: function.split('(').next().unwrap_or(function).to_string(),
        });
        Some(Wait {
            start: r[0].parse().ok()?,
            end: r[1].parse().ok()?,
            source: if r[2] == r[3] && r[2] == main.to_string() { "main".into() } else { String::new() },
            kind,
            detail: r[5].to_string(),
            places: places.take(4).collect(),
        })
    };
    rows.iter().filter_map(to_wait).collect()
}

fn is_library(binary: &str) -> bool {
    ["/usr/", "/lib", "["].iter().any(|p| binary.starts_with(p))
}

/// For programs that can't load a library. Reading the call stack is slow
/// here, so run twice: first to see which system calls really wait, then to
/// see where those are called from.
fn native_static(target: &Target, work: &WorkDir) -> Result<(Vec<Wait>, f64), String> {
    let found = Command::new("strace").arg("-V").stdout(Stdio::null()).stderr(Stdio::null()).status();
    if found.is_err() {
        return Err("This program is statically linked, so this needs `strace`. Install it with: sudo apt install strace".into());
    }
    let trace = |folder: &str, stacks: bool, calls: &[&str]| -> Result<(Vec<Call>, f64), String> {
        let folder = work.0.join(folder);
        std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
        let mut command = Command::new("strace");
        command.args(["-f", "-ff", "-qq", "--seccomp-bpf", "-T", "-ttt", "-yy", "-s", "0"]);
        command.arg(format!("-etrace={}", calls.join(","))).arg("-esignal=none");
        if stacks {
            command.args(["-k", "--stack-trace-frame-limit=64"]);
        }
        let total = start(command.arg("-o").arg(folder.join("t")).args(&target.command))?;
        let mut list = Vec::new();
        for (i, entry) in std::fs::read_dir(&folder).map_err(|e| e.to_string())?.flatten().enumerate() {
            let text = std::fs::read(entry.path()).map_err(|e| e.to_string())?;
            list.extend(parse_strace(&String::from_utf8_lossy(&text)).into_iter().map(|c| (i, c)));
        }
        Ok((list.into_iter().map(|(_, c)| c).collect(), total))
    };
    eprintln!("slowfinder: running the program twice: first to see what waits, then to see where.");
    let (calls, total) = trace("first", false, &SYSCALLS)?;
    let mut by_name: BTreeMap<&str, f64> = BTreeMap::new();
    for c in &calls {
        *by_name.entry(SYSCALLS.iter().find(|s| **s == c.name).unwrap_or(&"restart_syscall")).or_default() += c.end - c.start;
    }
    by_name.retain(|_, time| *time >= (total * MIN_SHARE / 3.0).min(MIN_SECONDS));
    if by_name.is_empty() {
        return Ok((Vec::new(), total));
    }
    let names: Vec<&str> = by_name.into_keys().collect();
    let (mut again, _) = trace("second", true, &names)?;
    undo_slowdown(&calls, &mut again);
    Ok((locate(again), total))
}

/// Reading call stacks slows the program, but not what it waits for, so the
/// second run sees shorter waits. Stretch them to what the first run saw.
fn undo_slowdown(first: &[Call], second: &mut [Call]) {
    let sum = |calls: &[Call], name: &str| calls.iter().filter(|c| c.name == name).map(|c| c.end - c.start).sum::<f64>();
    let names: BTreeSet<String> = second.iter().map(|c| c.name.clone()).collect();
    for name in names {
        let stretch = (sum(first, &name) / sum(second, &name)).clamp(1.0, 10.0);
        for c in second.iter_mut().filter(|c| c.name == name) {
            c.start = c.end - (c.end - c.start) * stretch;
        }
    }
}

fn parse_strace(text: &str) -> Vec<Call> {
    let mut calls: Vec<Call> = Vec::new();
    let mut keep = false;
    for line in text.lines() {
        if let Some(frame) = line.strip_prefix(" > ") {
            if let (true, Some(call), Some(frame)) = (keep, calls.last_mut(), parse_strace_frame(frame)) {
                call.frames.push(frame);
            }
            continue;
        }
        let call = parse_strace_call(line).filter(|c| c.end - c.start >= MIN_WAIT);
        keep = call.is_some();
        calls.extend(call);
    }
    calls
}

/// `1734.5 recvfrom(3<TCP:[...]>, ...) = 12 <0.005012>`
fn parse_strace_call(line: &str) -> Option<Call> {
    let (start, rest) = line.split_once(' ')?;
    let start: f64 = start.parse().ok()?;
    let (name, args) = rest.split_once('(')?;
    let time: f64 = rest.strip_suffix('>')?.rsplit_once('<')?.1.parse().ok()?;
    Some(Call { start, end: start + time, name: name.into(), args: args.into(), frames: Vec::new() })
}

/// `/app/s(save+0x51) [0x12f1]`
fn parse_strace_frame(text: &str) -> Option<(String, String, u64)> {
    let (place, offset) = text.strip_suffix(']')?.rsplit_once(" [0x")?;
    let (binary, function) = place.strip_suffix(')')?.split_once('(')?;
    let function = function.rsplit_once("+0x").map_or(function, |(f, _)| f);
    Some((binary.into(), function.into(), u64::from_str_radix(offset, 16).ok()?))
}

fn syscall_kind(call: &Call) -> Kind {
    let fd = call.args.split(',').next().unwrap_or("");
    let on_socket = |s: &str| ["TCP", "UDP", "UNIX", "socket:"].iter().any(|k| s.contains(k));
    match call.name.as_str() {
        "nanosleep" | "clock_nanosleep" => Kind::Sleep,
        "fsync" | "fdatasync" | "msync" | "sync_file_range" | "syncfs" => Kind::Save,
        "wait4" | "waitid" => Kind::Process,
        "connect" | "recvfrom" | "recvmsg" | "sendto" | "sendmsg" => Kind::Network,
        "flock" => Kind::Lock,
        // A client library waits for one answer. A server waits on many.
        "poll" | "ppoll" | "select" | "pselect6" if on_socket(&call.args) && call.args.matches("events=").count() <= 1 => Kind::Network,
        "read" | "readv" | "pread64" | "write" | "writev" | "pwrite64" => {
            if on_socket(fd) {
                Kind::Network
            } else if fd.contains("</") && !fd.contains("</dev/") {
                Kind::Disk
            } else {
                Kind::Idle
            }
        }
        "futex" => {
            let lock = ["mutex_lock", "lll_lock_wait", "rwlock", "lock_contended", "Mutex"];
            let wait = ["cond", "Condvar", "join", "sem_", "park"];
            // Look at the library part only, not at the program's own names.
            let names = || call.frames.iter().take(8).map(|(_, f, _)| f);
            if names().any(|f| lock.iter().any(|l| f.contains(l))) && !names().any(|f| wait.iter().any(|w| f.contains(w))) {
                Kind::Lock
            } else {
                Kind::Idle
            }
        }
        _ => Kind::Idle,
    }
}

/// `3<TCP:[127.0.0.1:5000->10.0.0.1:5432]>` becomes `10.0.0.1:5432`.
fn peer(args: &str) -> String {
    let inside = args.split_once("->").and_then(|(_, r)| r.split_once(']'));
    inside.filter(|(p, _)| p.contains(':')).map_or(String::new(), |(p, _)| p.to_string())
}

/// Finds the source line of every call that the program's own code made.
fn locate(calls: Vec<Call>) -> Vec<Wait> {
    let mut wanted: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    for (bin, _, offset) in calls.iter().flat_map(|c| &c.frames).filter(|(b, _, _)| !is_library(b)) {
        wanted.entry(bin).or_default().insert(*offset);
    }
    let mut lines: HashMap<(String, u64), Location> = HashMap::new();
    for (bin, offsets) in wanted {
        let segments = Segments::load(bin);
        let offsets: Vec<u64> = offsets.into_iter().collect();
        // The address is the instruction after the call, so step back.
        let addresses: Vec<u64> = offsets.iter().map(|o| segments.address(*o).saturating_sub(1)).collect();
        for (offset, line) in offsets.into_iter().zip(binary::own_lines(bin, &addresses)) {
            lines.extend(line.map(|l| ((bin.to_string(), offset), l)));
        }
    }
    calls
        .iter()
        .map(|c| Wait {
            start: c.start,
            end: c.end,
            source: String::new(),
            kind: syscall_kind(c),
            detail: if syscall_kind(c) == Kind::Network { peer(&c.args) } else { String::new() },
            places: c
                .frames
                .iter()
                .filter_map(|(bin, function, offset)| {
                    let l = lines.get(&(bin.clone(), *offset))?;
                    let function = function.split('(').next().unwrap_or(function).to_string();
                    Some(Place { file: l.file.clone(), line: l.line, function })
                })
                .take(4)
                .collect(),
        })
        .filter(|w| !w.places.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(start: f64, end: f64, kind: Kind, line: usize) -> Wait {
        let place = |line| Place { file: "a".into(), line, function: "f".into() };
        Wait { start, end, source: "await".into(), kind, detail: String::new(), places: vec![place(line), place(99)] }
    }

    #[test]
    fn counts_overlapping_time_once() {
        assert_eq!(covered(vec![(5.0, 6.0), (0.0, 2.0), (1.0, 3.0), (1.5, 1.6)]), 4.0);
        assert_eq!(covered(Vec::new()), 0.0);
    }

    #[test]
    fn reports_waits_in_a_row_but_not_overlapping_ones() {
        let row: Vec<Wait> = (0..20).map(|i| wait(i as f64, i as f64 + 0.9, Kind::Network, 3)).collect();
        let found = judge(&row, 20.0);
        assert_eq!((found.len(), found[0].count, found[0].callers.len()), (1, 20, 1));
        assert!(explain(&found[0]).0.contains("20 times, one after another"));
        let together: Vec<Wait> = (0..20).map(|_| wait(0.0, 5.0, Kind::Network, 3)).collect();
        assert!(judge(&together, 10.0).is_empty());
        // Threads that queue for a lock overlap too, but that is the problem.
        let queue: Vec<Wait> = (0..20).map(|_| wait(0.0, 5.0, Kind::Lock, 3)).collect();
        assert_eq!(judge(&queue, 10.0).len(), 1);
    }

    #[test]
    fn idle_threads_are_not_a_problem() {
        assert!(judge(&[wait(0.0, 10.0, Kind::Idle, 3)], 10.0).is_empty());
    }

    #[test]
    fn a_callback_inside_an_await_counts_once() {
        let mut timer = wait(0.0, 5.0, Kind::Sleep, 1);
        timer.source = "callback".into();
        timer.places[1].line = 3;
        let found = judge(&[timer, wait(0.0, 5.0, Kind::Sleep, 3)], 10.0);
        assert_eq!(found.iter().map(|f| f.place.line).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn unclear_waits_join_the_rest_of_their_line() {
        let mut waits: Vec<Wait> = (0..20).map(|i| wait(i as f64, i as f64 + 0.9, Kind::Network, 3)).collect();
        waits[4].kind = Kind::Other;
        let found = judge(&waits, 20.0);
        assert_eq!((found.len(), found[0].count, found[0].kind), (1, 20, Kind::Network));
    }

    #[test]
    fn stretches_the_second_run() {
        let call = |start, end| Call { start, end, name: "read".into(), args: String::new(), frames: Vec::new() };
        let mut second = [call(0.0, 1.0), call(8.0, 11.0)];
        undo_slowdown(&[call(0.0, 8.0)], &mut second);
        assert_eq!((second[0].start, second[1].start), (-1.0, 5.0));
    }

    #[test]
    fn reads_strace() {
        let text = "1.5 recvfrom(3<TCP:[127.0.0.1:5000->10.0.0.1:5432]>, \"\"..., 64, 0, NULL, NULL) = 12 <0.005000>\n \
                    > /usr/lib/libc.so.6(recv+0x10) [0x99]\n > /app/s(ns::ask(int)+0x51) [0x12f1]\n\
                    1.6 futex(0x7f, FUTEX_WAIT_PRIVATE, 2, NULL) = 0 <0.000001>\n > /app/s(fast+0x1) [0x1]\n";
        let calls = parse_strace(text);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].frames[1], ("/app/s".into(), "ns::ask(int)".into(), 0x12f1));
        assert_eq!(syscall_kind(&calls[0]), Kind::Network);
        assert_eq!(peer(&calls[0].args), "10.0.0.1:5432");
    }
}
