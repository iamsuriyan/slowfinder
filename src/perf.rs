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

/// perf's agent for Java. Some Ubuntu versions keep it in a folder named
/// after the kernel, such as /usr/lib/linux-azure-7.0-tools-7.0.0-1020/.
pub fn java_agent() -> Option<String> {
    if let Some(found) = JAVA_AGENTS.iter().find(|p| Path::new(p).exists()) {
        return Some(found.to_string());
    }
    let folders = std::fs::read_dir("/usr/lib").ok()?.flatten().filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.starts_with("linux-") && name.contains("tools")
    });
    let mut found: Vec<String> = folders
        .flat_map(|f| [f.path().join("libperf-jvmti.so"), f.path().join("lib/libperf-jvmti.so")])
        .chain(std::fs::read_dir("/usr/lib/linux-tools").into_iter().flatten().flatten().map(|f| f.path().join("libperf-jvmti.so")))
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    found.sort();
    found.pop()
}

/// What `Kind::Cycles` samples count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measure {
    Time,
    /// Instructions run. Unlike time, this doesn't change with cache misses.
    Work,
}

/// The perf events this computer offers, as found in /sys.
#[derive(Debug, PartialEq)]
pub struct Sensors {
    /// The CPU's counters: `cpu`, or one per kind of core on Intel CPUs that
    /// have two. None in most virtual machines, where only the timer works.
    pub cores: Vec<String>,
    /// Events that sample memory loads with their addresses.
    pub memory: Vec<String>,
}

/// Memory samples, about one load in every 60,000.
const IBS_PERIOD: u32 = 200_003;
const LOADS_PERIOD: u32 = 50_021;

pub fn sensors() -> Sensors {
    sensors_in(Path::new("/sys/bus/event_source/devices"), &std::env::var("SLOWFINDER_SENSORS").unwrap_or_default())
}

/// `limit` is for testing: "counters" leaves out memory, "timer" all counters.
fn sensors_in(devices: &Path, limit: &str) -> Sensors {
    let has = |p: String| devices.join(p).exists();
    let mut cores: Vec<String> =
        ["cpu", "cpu_core", "cpu_atom", "cpu_lowpower"].iter().filter(|p| has(p.to_string())).map(|p| p.to_string()).collect();
    let mut memory = Vec::new();
    if has("ibs_op".into()) {
        // AMD: samples every kind of instruction, loads among them.
        memory.push(format!("ibs_op/swfilt=1,period={IBS_PERIOD}/u"));
    } else {
        // Intel: a load latency of 3 cycles or more takes in L1 hits too.
        for p in &cores {
            if !has(format!("{p}/events/mem-loads")) {
                continue;
            }
            let loads = format!("{p}/mem-loads,ldlat=3,period={LOADS_PERIOD}/");
            memory.push(if has(format!("{p}/events/mem-loads-aux")) {
                format!("{{{p}/mem-loads-aux/,{loads}}}:Pu")
            } else {
                format!("{loads}Pu")
            });
            if has(format!("{p}/events/mem-stores")) {
                memory.push(format!("{p}/mem-stores,period={LOADS_PERIOD}/Pu"));
            }
        }
    }
    if limit == "counters" || limit == "timer" {
        memory.clear();
    }
    if limit == "timer" {
        cores.clear();
    }
    Sensors { cores, memory }
}

/// Also says whether the program ended with an error.
pub fn record(target: &Target, work: &WorkDir, measure: Measure) -> Result<(Vec<Sample>, bool), String> {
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
            let agent = java_agent().ok_or("Java needs perf's libperf-jvmti.so, which was not found on this machine.")?;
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
    let sensors = sensors();
    let mut events: Vec<String> = Vec::new();
    for p in &sensors.cores {
        events.push(format!("{p}/{counter},freq={frequency},call-graph=fp/u"));
        events.push(format!("{p}/branch-misses,period=20011/u"));
    }
    if sensors.cores.is_empty() {
        // Without counters, the kernel's timer still measures time.
        events.push(format!("cpu-clock/freq={frequency},call-graph=fp/u"));
    }
    events.extend(sensors.memory);

    let mut data = work.0.join("perf.data");
    let mut recorder = perf(work);
    recorder
        .args(["record", "-q", "-d", "-k", "mono", "--user-callchains"])
        .args(events.iter().flat_map(|e| ["-e", e]))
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
    if !status.success() && samples.is_empty() {
        return Err(failure);
    }
    Ok((samples, crate::target::check_end(&status)))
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

/// What an event's samples are, from its name as perf prints it, such as
/// `cpu_core/cycles,freq=2999,call-graph=fp/u:`.
fn kind_of(event: &str) -> Option<Kind> {
    let event = event.strip_suffix(':')?;
    if event.contains("mem-loads-aux") {
        None
    } else if ["ibs_op/", "/mem-loads", "/mem-stores"].iter().any(|e| event.contains(e)) {
        Some(Kind::Memory)
    } else if event.contains("/branch-misses") {
        Some(Kind::BranchMiss)
    } else if ["/cycles", "/instructions"].iter().any(|e| event.contains(e)) || event.starts_with("cpu-clock") {
        Some(Kind::Cycles)
    } else {
        None
    }
}

fn parse_header(line: &str) -> Option<(Sample, &str)> {
    let mut at = 0;
    let (start, kind) = line.split(' ').find_map(|word| {
        let start = at;
        at += word.len() + 1;
        Some((start, kind_of(word)?))
    })?;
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
    fn reads_events_of_other_cpus() {
        let s = parse_samples("a 1 1001001 cpu-clock/freq=999,call-graph=fp/u: 0 1e05080021 |OP N/A|BLK  N/A\n\t 672c24 f+0x4 (/x+0x10)\n");
        assert_eq!((s[0].kind, s[0].weight, s[0].at.function.as_str()), (Kind::Cycles, 1001001, "f"));
        let s = parse_samples("a b 2 7 cpu_atom/branch-misses,period=20011/u: 0 0 |OP N/A|BLK  N/A 1 f (/x+0x10)");
        assert_eq!((s[0].kind, s[0].thread.as_str()), (Kind::BranchMiss, "a b"));
        let s = parse_samples("a 2 7 cpu_core/mem-loads,ldlat=3,period=50021/Pu: 7f00 842 |OP LOAD|LVL L3 hit|BLK  N/A 1 f (/x+0x10)");
        assert!(s[0].kind == Kind::Memory && s[0].is_slow);
        assert!(parse_samples("a 2 7 cpu_core/mem-loads-aux/: 0 0 |OP N/A|BLK  N/A 1 f (/x+0x10)").is_empty());
    }

    #[test]
    fn finds_the_sensors_of_each_cpu() {
        let dir = std::env::temp_dir().join(format!("slowfinder-sensors-{}", std::process::id()));
        let make = |paths: &[&str]| {
            let _ = std::fs::remove_dir_all(&dir);
            for p in paths {
                std::fs::create_dir_all(dir.join(p)).unwrap();
            }
            sensors_in(&dir, "")
        };
        let amd = make(&["cpu", "ibs_op"]);
        assert_eq!((amd.cores, amd.memory), (vec!["cpu".to_string()], vec![format!("ibs_op/swfilt=1,period={IBS_PERIOD}/u")]));
        let hybrid = make(&["cpu_core/events/mem-loads", "cpu_core/events/mem-loads-aux", "cpu_atom/events/mem-loads"]);
        assert_eq!(hybrid.cores, ["cpu_core", "cpu_atom"]);
        assert!(hybrid.memory[0].starts_with("{cpu_core/mem-loads-aux/,cpu_core/mem-loads,ldlat=3,"));
        assert_eq!(hybrid.memory[1], format!("cpu_atom/mem-loads,ldlat=3,period={LOADS_PERIOD}/Pu"));
        assert_eq!(make(&["software"]), Sensors { cores: vec![], memory: vec![] });
        assert_eq!(sensors_in(&dir, "timer").cores.len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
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
