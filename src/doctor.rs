//! `slowfinder doctor`: what works on this computer, and how to fix the rest.

use crate::perf;
use std::path::Path;
use std::process::Command;

/// The first line a program prints about its version, or None if it is missing.
fn version(program: &str, flag: &str) -> Option<String> {
    let out = Command::new(program).arg(flag).output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    text.lines().next().map(|l| l.trim().to_string())
}

fn line(name: &str, status: Result<String, String>) {
    match status {
        Ok(text) => println!("  {name:<16}yes, {text}"),
        Err(fix) => println!("  {name:<16}no\n  {:<16}{fix}", ""),
    }
}

pub fn run() -> Result<(), String> {
    println!("slowfinder doctor: what works on this computer\n");
    let perf_found = version("perf", "--version");
    line(
        "perf",
        perf_found.clone().ok_or(
            "needed by `find` and `grow` for all but Python. Install it with:\n                  \
             sudo apt install linux-tools-common linux-tools-$(uname -r)"
                .into(),
        ),
    );
    let level: i32 = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(4);
    line(
        "CPU sensors",
        if level <= 2 {
            Ok("unlocked".into())
        } else {
            Err("Linux blocks them. Unlock them until the next reboot with:\n                  \
                 sudo sysctl -w kernel.perf_event_paranoid=2"
                .into())
        },
    );
    let sensors = perf::sensors();
    line(
        "CPU counters",
        match sensors.cores.len() {
            0 => Err("only the timer works (as in most virtual machines): `find` checks no wrong guesses at `if`s.".into()),
            1 => Ok(sensors.cores[0].clone()),
            _ => Ok(format!("one per kind of core ({})", sensors.cores.join(", "))),
        },
    );
    let memory = if Path::new("/sys/bus/event_source/devices/ibs_op").exists() {
        "AMD IBS"
    } else {
        "Intel load sampling"
    };
    line(
        "memory sensor",
        if sensors.memory.is_empty() {
            Err("this CPU has none that slowfinder knows, so `find` can't check memory problems.".into())
        } else {
            Ok(memory.into())
        },
    );
    let python = version("python3", "--version");
    let modern: Option<u32> = python.as_deref().and_then(|v| v.strip_prefix("Python 3.")).and_then(|v| v.split('.').next()?.parse().ok());
    line(
        "Python",
        match (python.clone(), modern) {
            (Some(v), Some(minor)) if minor >= 12 => Ok(v),
            (Some(v), Some(minor)) if minor >= 8 => Ok(format!("{v}. With 3.12 or newer, `find` also counts calls, and `wait` slows the program less.")),
            (Some(v), _) => Err(format!("{v} is too old. Use Python 3.8 or newer.")),
            _ => Err("not found. Needed only for Python programs.".into()),
        },
    );
    line("Node", version("node", "--version").ok_or("not found. Needed only for JavaScript and TypeScript.".into()));
    let java = version("java", "-version");
    let agent = perf::java_agent().is_some();
    line(
        "Java",
        match java {
            Some(v) if agent => Ok(v),
            Some(v) => Err(format!("{v}, but `find` also needs perf's libperf-jvmti.so, which comes with perf.")),
            None => Err("not found. Needed only for Java.".into()),
        },
    );
    line("strace", version("strace", "-V").ok_or("needed only by `wait` for programs built without shared libraries.".into()));
    Ok(())
}
