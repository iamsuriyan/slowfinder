//! Works out what language is being run and how to start it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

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
    let status = command.status();
    let (total, used) = (begin.elapsed().as_secs_f64(), cpu_of_children() - before);
    if total > 0.5 && used < total * 0.5 {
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
