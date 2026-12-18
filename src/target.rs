//! Works out what language is being run and how to start it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn kill(process: i32, signal: i32) -> i32;
}
const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const IGNORE: usize = 1;

/// From `--for SECONDS`: stop the program after this long, for servers.
static RUN_FOR: OnceLock<f64> = OnceLock::new();
/// Set once the tool has stopped the program, as `--for` asked.
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Says how the program ended, if not well. Returns whether it failed by
/// itself: one stopped with Ctrl+C or `--for` did not.
pub fn check_end(status: &ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    if status.success() {
        return false;
    }
    // 130 is how Java and shells say Ctrl+C.
    if STOPPED.load(Ordering::Relaxed) || status.signal() == Some(SIGINT) || status.code() == Some(130) {
        eprintln!("slowfinder: the program was stopped. Judging what ran until then.");
        return false;
    }
    eprintln!("slowfinder: the program ended with {status}. Judging what ran before that.");
    true
}

/// Takes `--for SECONDS` and the like from the front of the arguments, before
/// the program, so that the program's own options are left alone.
pub fn leading_options<'a>(mut args: &'a [String], names: &[&str]) -> Result<(Vec<(String, String)>, &'a [String]), String> {
    let mut found = Vec::new();
    while let [name, value, rest @ ..] = args {
        if !names.contains(&name.as_str()) {
            break;
        }
        found.push((name.clone(), value.clone()));
        args = rest;
    }
    if found.iter().any(|(name, _)| name == "--for") {
        set_run_for(found.iter().find(|(n, _)| n == "--for").map_or("", |(_, v)| v))?;
    }
    Ok((found, args))
}

pub fn set_run_for(seconds: &str) -> Result<(), String> {
    let seconds: f64 = seconds.parse().ok().filter(|s: &f64| *s > 0.0).ok_or("--for needs a number of seconds, such as 30")?;
    let _ = RUN_FOR.set(seconds);
    Ok(())
}

/// Runs a program to its end, and returns how it ended and its process id.
/// Ctrl+C stops the program but not this tool, which then reports on what
/// ran. With `--for`, the tool presses Ctrl+C for you after that long.
pub fn run_to_end(command: &mut Command) -> std::io::Result<(ExitStatus, u32)> {
    let mut child = command.spawn()?;
    let id = child.id();
    let card = crate::gpu::watch(id);
    // Only now: a program would keep an ignored Ctrl+C from its parent.
    // SAFETY: changes how this process handles one signal; no memory involved.
    let before = unsafe { signal(SIGINT, IGNORE) };
    let done = Arc::new(AtomicBool::new(false));
    if let Some(&seconds) = RUN_FOR.get() {
        let done = done.clone();
        std::thread::spawn(move || {
            let begin = Instant::now();
            // Politely first, as Ctrl+C does, then firmer.
            for (after, sent) in [(seconds, SIGINT), (seconds + 5.0, SIGTERM), (seconds + 10.0, SIGKILL)] {
                while begin.elapsed().as_secs_f64() < after && !done.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if done.load(Ordering::Relaxed) {
                    return;
                }
                if sent == SIGINT {
                    eprintln!("slowfinder: stopping the program after {seconds} s, as asked.");
                    STOPPED.store(true, Ordering::Relaxed);
                }
                for process in with_children(id) {
                    // SAFETY: sends a signal to a process this tool started.
                    unsafe { kill(process as i32, sent) };
                }
            }
        });
    }
    let status = child.wait();
    done.store(true, Ordering::Relaxed);
    card.finish();
    // SAFETY: puts back how this process handled Ctrl+C before.
    unsafe { signal(SIGINT, before) };
    Ok((status?, id))
}


#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Language {
    /// Compiled ahead of time: C, C++, Rust.
    Native,
    JavaScript,
    Java,
    Python,
}

pub struct Target {
    pub language: Language,
    pub command: Vec<String>,
}

pub fn detect(args: &[String]) -> Target {
    let path = Path::new(&args[0]);
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let runner = match extension {
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => Some(("node", Language::JavaScript)),
        "py" => Some(("python3", Language::Python)),
        "java" => Some(("java", Language::Java)),
        _ => None,
    };
    if let Some((runner, language)) = runner {
        let command = std::iter::once(runner.to_string()).chain(args.iter().cloned()).collect();
        return Target { language, command };
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let language = match name {
        "node" | "nodejs" => Language::JavaScript,
        "java" => Language::Java,
        n if n.trim_start_matches("python").chars().all(|c| c.is_ascii_digit() || c == '.')
            && n.starts_with("python") =>
        {
            Language::Python
        }
        _ => Language::Native,
    };
    Target { language, command: args.to_vec() }
}

/// Like `detect`, but a script that isn't there is an error. Otherwise only
/// Python or Node itself would be measured, failing to open it.
pub fn find_target(args: &[String]) -> Result<Target, String> {
    let target = detect(args);
    let script = target.command.get(1).filter(|a| target.language != Language::Native && !a.starts_with('-'));
    let is_file = |s: &&String| [".py", ".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".java"].iter().any(|e| s.ends_with(e));
    match script.filter(is_file) {
        Some(s) if !Path::new(s).exists() => Err(format!("There is no file {s}")),
        _ => Ok(target),
    }
}

/// Splits `--name VALUE` from the quoted commands, wherever it stands.
pub fn take_option(args: &[String], name: &str) -> (Option<String>, Vec<String>) {
    let mut rest = args.to_vec();
    let Some(at) = rest.iter().position(|a| a == name) else { return (None, rest) };
    rest.remove(at);
    let value = if at < rest.len() { rest.remove(at) } else { String::new() };
    (Some(value), rest)
}

/// The process and everything it started, itself first.
pub fn with_children(process: u32) -> Vec<u32> {
    let parent = |id: u32| -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
        stat.rsplit(')').next()?.split_whitespace().nth(1)?.parse().ok()
    };
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let pairs: Vec<(u32, u32)> =
        all.filter_map(|e| e.file_name().to_str()?.parse().ok()).filter_map(|id| Some((id, parent(id)?))).collect();
    let mut found = vec![process];
    let mut seen = BTreeSet::from([process]);
    let mut next = 0;
    while next < found.len() {
        let of = found[next];
        found.extend(pairs.iter().filter(|(id, p)| *p == of && seen.insert(*id)).map(|(id, _)| *id));
        next += 1;
    }
    found
}

/// CPU seconds used so far by programs this tool started and that have ended.
fn cpu_of_children() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap_or("").split_whitespace().collect();
    let ticks = |i: usize| fields.get(i).and_then(|f| f.parse::<f64>().ok()).unwrap_or(0.0);
    (ticks(13) + ticks(14)) / 100.0
}

/// Runs a command, and says so if it mostly waited: the other commands of this
/// tool only look at time spent computing.
pub fn run_computing(command: &mut std::process::Command) -> std::io::Result<std::process::ExitStatus> {
    let (begin, before) = (std::time::Instant::now(), cpu_of_children());
    let status = run_to_end(command).map(|(status, _)| status);
    let (total, used) = (begin.elapsed().as_secs_f64(), cpu_of_children() - before);
    if total > 0.5 && used < total * 0.5 && RUN_FOR.get().is_none() {
        eprintln!("slowfinder: the program mostly waited: it ran for {total:.1} s but only computed for {used:.1} s.");
        eprintln!("slowfinder: `slowfinder wait` can show what it waited for.");
    }
    status
}

/// A private temporary folder, deleted when the tool finishes.
pub struct WorkDir(pub PathBuf);

impl WorkDir {
    pub fn new() -> Result<Self, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("slowfinder-{}-{count}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        Ok(WorkDir(dir))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_may_stand_anywhere() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        for line in ["--times 4 a b", "a --times 4 b", "a b --times 4"] {
            assert_eq!(take_option(&args(line), "--times"), (Some("4".into()), args("a b")));
        }
        assert_eq!(take_option(&args("a b --times"), "--times").0, Some(String::new()));
        assert_eq!(take_option(&args("a b"), "--times"), (None, args("a b")));
    }

    #[test]
    fn stops_programs_when_asked() {
        set_run_for("0.3").unwrap();
        let begin = Instant::now();
        let (status, _) = run_to_end(Command::new("sleep").arg("30")).unwrap();
        assert!(!status.success() && begin.elapsed() < Duration::from_secs(3));
        let args: Vec<String> = ["--for", "5", "app.py", "--for", "x"].iter().map(|s| s.to_string()).collect();
        let (options, rest) = leading_options(&args, &["--for", "--min-share"]).unwrap();
        assert_eq!((options.len(), rest.len()), (1, 3));
    }

    #[test]
    fn detects_language() {
        let lang = |a: &[&str]| detect(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).language;
        assert_eq!(lang(&["./app"]), Language::Native);
        assert_eq!(lang(&["src/app.ts"]), Language::JavaScript);
        assert_eq!(lang(&["/usr/bin/python3.14", "x.py"]), Language::Python);
        assert_eq!(lang(&["java", "-cp", "out", "Main"]), Language::Java);
        assert_eq!(lang(&["./python-tool"]), Language::Native);
        assert_eq!(detect(&["a.js".into(), "5".into()]).command, ["node", "a.js", "5"]);
    }
}
