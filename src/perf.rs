//! Runs a program under Linux `perf` and parses the samples.

use crate::target::{Language, Target, WorkDir};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Cycles,
    BranchMiss,
    Memory,
}

/// A place in the program: a function, and the exact instruction in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub function: String,
    pub binary: String,
    /// Offset of the instruction in the binary file.
    pub offset: u64,
    /// Where the function begins, or `offset` itself if that is unknown.
    pub start: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub kind: Kind,
    pub thread: String,
    pub thread_id: u32,
    /// How many events (such as CPU cycles) this sample stands for.
    pub weight: u64,
    pub addr: u64,
    pub is_load: bool,
    pub is_store: bool,
    /// The load was served by L3 or RAM, not by the fast L1/L2 caches.
    pub is_slow: bool,
    pub at: Frame,
    /// Who called it, nearest first. Only recorded for `Kind::Cycles`. In
    /// native code only the first caller outside a system library is reliable.
    pub callers: Vec<Frame>,
}

// Bit layout of perf_mem_data_src, from linux/perf_event.h.
const OP_LOAD: u64 = 0x02;
const OP_STORE: u64 = 0x04;
/// Atomic updates are reported as loads that hold a lock, but they also write.
const LOCKED: u64 = 0x02 << 24;
const LVL_SHIFT: u32 = 5;
const LVL_NA: u64 = 0x01;
const LVL_L1: u64 = 0x08;
const LVL_LFB: u64 = 0x10;
const LVL_L2: u64 = 0x20;

const JAVA_AGENTS: [&str; 3] =
    ["/usr/lib/libperf-jvmti.so", "/usr/lib64/libperf-jvmti.so", "/usr/lib/linux-tools/libperf-jvmti.so"];

/// What `Kind::Cycles` samples count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measure {
    Time,
    /// Instructions run. Unlike time, this doesn't change with cache misses.
    Work,
}

/// Also says whether the program ended with an error.
pub fn record(target: &Target, work: &WorkDir, measure: Measure) -> Result<(Vec<Sample>, bool), String> {
    if !Path::new("/sys/bus/event_source/devices/ibs_op").exists() {
        return Err("For this language, only AMD CPUs with IBS memory sampling are supported so far.".into());
    }
    let level: i32 = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(2);
    // Let perf itself decide when running with extra privileges.
    let hint = if level > 2 {
        "\nLinux is blocking the CPU sensors. Unlock them until the next reboot with:\n  \
         sudo sysctl -w kernel.perf_event_paranoid=2"
    } else {
        ""
    };

    // JavaScript and Java create machine code while running. These options
    // make them save it, with line numbers, so samples can be matched to it.
    let mut command = target.command.clone();
    match target.language {
        Language::JavaScript => {
            let path = format!("--perf-prof-path={}", work.0.display());
            // Without these, Node leaves log files in the current folder.
            let log = format!("--logfile={}", work.0.join("v8.log").display());
            let one_log = "--no-logfile-per-isolate".to_string();
            command.splice(1..1, ["--perf-prof".to_string(), path, one_log, log]);
        }
        Language::Java => {
            let agent = JAVA_AGENTS.iter().find(|p| Path::new(p).exists()).ok_or(
                "Java needs perf's libperf-jvmti.so, which was not found on this machine.",
            )?;
            let options = [
                "-XX:+UnlockDiagnosticVMOptions",
                "-XX:+DebugNonSafepoints",
                "-XX:+PreserveFramePointer",
            ];
            command.splice(1..1, options.map(String::from).into_iter().chain([format!("-agentpath:{agent}")]));
        }
        Language::Native | Language::Python => {}
    }

    // Linux lowers this cap by itself when sampling gets expensive, and refuses
    // to record at all if we ask for more.
    let cap: u32 = std::fs::read_to_string("/proc/sys/kernel/perf_event_max_sample_rate")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100_000);
    let frequency = cap.clamp(1, 2999);
    let counter = if measure == Measure::Time { "cycles" } else { "instructions" };

    let mut data = work.0.join("perf.data");
    let mut recorder = perf(work);
    recorder
        .args(["record", "-q", "-d", "-k", "mono", "--user-callchains"])
        .args(["-e", &format!("cpu/{counter},freq={frequency},call-graph=fp/u")])
        .args(["-e", "cpu/branch-misses,period=20011/u"])
        .args(["-e", "ibs_op/swfilt=1,period=200003/u"])
        .arg("-o")
        .arg(&data)
        .arg("--")
        .args(&command)
        .env("JITDUMPDIR", &work.0);
    let status = crate::target::run_computing(&mut recorder)
        .map_err(|e| format!("Could not start perf: {e}"))?;
    // Many tools exit with an error code after doing all their work, such as a
    // compiler that found a type error. Only give up if nothing was recorded.
    let failure = format!("perf or the program failed ({status}).{hint}");
    if !status.success() && std::fs::metadata(&data).map_or(true, |m| m.len() == 0) {
        return Err(failure);
    }
    if target.language != Language::Native {
        let merged = work.0.join("jit.data");
        run_perf(perf(work).args(["inject", "-j", "-i"]).arg(&data).arg("-o").arg(&merged))?;
        data = merged;
    }
    let fields = "comm,tid,period,event,addr,data_src,ip,sym,symoff,dso,dsoff";
    let text = run_perf(perf(work).args(["script", "--no-inline", "-F", fields, "-i"]).arg(&data))?;
    let samples = parse_samples(&text);
    if !status.success() {
        if samples.is_empty() {
            return Err(failure);
        }
        eprintln!("slowfinder: the program ended with {status}. Judging what ran before that.");
    }
    Ok((samples, !status.success()))
}

/// Keeps perf's cache of binaries out of the user's home folder.
fn perf(work: &WorkDir) -> Command {
    let mut command = Command::new("perf");
    command.arg("--buildid-dir").arg(work.0.join("cache"));
    command
}

fn run_perf(command: &mut Command) -> Result<String, String> {
    let out = command.output().map_err(|e| format!("Could not start perf: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Node marks each function with its optimization level: `JS:*name file:1:2`.
fn clean_name(name: &str) -> &str {
    name.strip_prefix("JS:").map_or(name, |n| n.trim_start_matches(['*', '+', '^', '~', '\'']))
}

/// Each sample starts with `thread id period event: addr data_src |OP ..|BLK x`. The place
/// follows on the same line, or on lines of its own if callers were recorded.
pub fn parse_samples(text: &str) -> Vec<Sample> {
    let mut samples = Vec::new();
    let mut pending: Option<(Sample, bool)> = None;
    for line in text.lines().chain([""]) {
        if let Some((sample, place)) = parse_header(line) {
            finish(&mut pending, &mut samples);
            let frame = parse_frame(place);
            let found = frame.is_some();
            pending = Some((Sample { at: frame.unwrap_or(sample.at.clone()), ..sample }, found));
        } else if line.trim().is_empty() {
            finish(&mut pending, &mut samples);
        } else if let (Some((sample, found)), Some(frame)) = (&mut pending, parse_frame(line)) {
            if *found {
                sample.callers.push(frame);
            } else {
                sample.at = frame;
                *found = true;
            }
        }
    }
    samples
}

fn finish(pending: &mut Option<(Sample, bool)>, samples: &mut Vec<Sample>) {
    if let Some((sample, true)) = pending.take() {
        samples.push(sample);
    }
}

fn parse_header(line: &str) -> Option<(Sample, &str)> {
    let events = [
        ("cpu/cycles", Kind::Cycles),
        ("cpu/instructions", Kind::Cycles),
        ("cpu/branch-misses", Kind::BranchMiss), ("ibs_op/", Kind::Memory)];
    let (start, kind) = events.iter().find_map(|(name, kind)| Some((line.find(name)?, *kind)))?;
    let (rest, weight) = line[..start].trim_end().rsplit_once(' ')?;
    let (thread, thread_id) = rest.trim_end().rsplit_once(' ')?;
    let mut head = line[start..].split_whitespace();
    head.next()?;
    let addr = u64::from_str_radix(head.next()?, 16).ok()?;
    let src = u64::from_str_radix(head.next()?, 16).ok()?;
    let tail = line[line.find("|BLK")? + 4..].trim_start();
    let place = tail.split_once(' ').map_or("", |(_, rest)| rest);
    let level = src >> LVL_SHIFT;
    let sample = Sample {
        kind,
        thread: thread.trim().to_string(),
        thread_id: thread_id.parse().ok()?,
        weight: weight.parse().ok()?,
        addr,
        is_load: src & OP_LOAD != 0,
        is_store: src & (OP_STORE | LOCKED) != 0,
        is_slow: level & (LVL_NA | LVL_L1 | LVL_LFB | LVL_L2) == 0,
        at: Frame { function: String::new(), binary: String::new(), offset: 0, start: 0 },
        callers: Vec::new(),
    };
    Some((sample, place))
}

/// Parses `ip function+0xinside (binary+0xoffset)`.
fn parse_frame(text: &str) -> Option<Frame> {
    let text = text.trim();
    let open = text.rfind(" (")?;
    let (binary, offset) = text[open + 2..].strip_suffix(')')?.rsplit_once("+0x")?;
    let (ip, function) = text[..open].split_once(' ')?;
    let inside = |(f, n)| Some((f, u64::from_str_radix(n, 16).ok()?));
    let (function, inside) = function.rsplit_once("+0x").and_then(inside).unwrap_or((function, 0));
    let offset = u64::from_str_radix(offset, 16).ok()?;
    u64::from_str_radix(ip, 16).ok()?;
    Some(Frame {
        function: clean_name(function).to_string(),
        binary: binary.to_string(),
        offset,
        start: offset.saturating_sub(inside),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ram_load_with_spaces_in_names() {
        let s = &parse_samples(
            "C2 CompilerThre  77   200003 ibs_op/swfilt=1,period=200003/u:     7ed3c7a9ca08      1a29081042 |OP LOAD|LVL RAM hit|SNP N/A|TLB L1 hit|LCK N/A|BLK  N/A           401470 sum(std::vector<P, A> const&, float) (/tmp/a b+0x1470)",
        )[0];
        assert!(s.is_load && s.is_slow && s.kind == Kind::Memory);
        assert_eq!((s.thread_id, s.weight), (77, 200003));
        assert_eq!((s.thread.as_str(), s.addr), ("C2 CompilerThre", 0x7ed3c7a9ca08));
        assert_eq!(s.at.function, "sum(std::vector<P, A> const&, float)");
        assert_eq!((s.at.binary.as_str(), s.at.offset), ("/tmp/a b", 0x1470));
    }

    #[test]
    fn l1_hit_is_not_slow() {
        let s = &parse_samples("x 1 9 ibs_op//u: 7ed3c7e144c8 229080142 |OP LOAD|LVL L1 hit|BLK  N/A 401470 f (/x+0x10)")[0];
        assert!(s.is_load && !s.is_slow && !s.is_store);
    }

    #[test]
    fn reads_function_start() {
        let f = parse_frame("401470 total(long)+0x40 (/x+0x1300)").unwrap();
        assert_eq!((f.function.as_str(), f.offset, f.start), ("total(long)", 0x1300, 0x12c0));
        assert_eq!(parse_frame("401470 f (/x+0x1300)").unwrap().start, 0x1300);
    }

    #[test]
    fn atomic_update_counts_as_a_write() {
        let s = &parse_samples("x 1 9 ibs_op//u: 651588266020 8162a088842 |OP LOAD|LVL Any cache hit|BLK  N/A 401470 f (/x+0x10)")[0];
        assert!(s.is_load && s.is_store);
    }

    #[test]
    fn reads_callers_and_unnamed_script_functions() {
        let text = "java 5 1000 cpu/cycles,freq=2999/u: 0 1e05080021 |OP N/A|BLK  N/A \n\t 7f01 java.util.regex.Matcher.find() (/j1.so+0x10)\n\t 7f02 app.Filter.test(int) (/j2.so+0x20)\n\nnode 6 1000 cpu/cycles/u: 0 1e05080021 |OP N/A|BLK  N/A  7f03 JS:* /a/b.js:1:1 (/j3.so+0x30)\n";
        let s = parse_samples(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].at.function, "java.util.regex.Matcher.find()");
        assert_eq!(s[0].callers[0].function, "app.Filter.test(int)");
        assert_eq!(s[1].at.function, " /a/b.js:1:1");
    }
}
