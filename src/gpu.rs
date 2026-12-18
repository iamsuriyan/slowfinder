//! How much the program used the graphics card. Only programs that open the
//! card are watched, so that a sleeping card is not woken up for nothing.
//! NVIDIA cards are read with `nvidia-smi pmon`, other cards from the time
//! Linux counts for each program (/proc/PID/fdinfo).

use crate::target::with_children;
use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct Use {
    pub name: String,
    /// Seconds during which the card worked for the program.
    pub seconds: f64,
    /// The same, as a share of the time the program ran.
    pub share: f64,
}

/// What the last program that ran used, if it used the card at all.
static LAST: Mutex<Option<Use>> = Mutex::new(None);

pub fn last_use() -> Option<Use> {
    LAST.lock().unwrap().clone()
}

pub struct Watch {
    began: std::time::Instant,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Option<Use>>,
}

/// Starts watching a program that has just started.
pub fn watch(root: u32) -> Watch {
    *LAST.lock().unwrap() = None;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = std::thread::spawn(move || follow(root, &stopped));
    Watch { began: std::time::Instant::now(), stop, thread }
}

impl Watch {
    pub fn finish(self) {
        self.stop.store(true, Ordering::Relaxed);
        let total = self.began.elapsed().as_secs_f64();
        let found = self.thread.join().ok().flatten().map(|u| Use { share: (u.seconds / total.max(1e-9)).min(1.0), ..u });
        *LAST.lock().unwrap() = found.filter(|u| u.seconds > 0.0);
    }
}

fn follow(root: u32, stop: &AtomicBool) -> Option<Use> {
    let mut processes = BTreeSet::new();
    // (process, file number) -> busiest engine's nanoseconds so far
    let mut engines: HashMap<(u32, String), u64> = HashMap::new();
    let mut pmon: Option<(Child, std::thread::JoinHandle<Vec<(u32, f64)>>)> = None;
    while !stop.load(Ordering::Relaxed) {
        for id in with_children(root) {
            processes.insert(id);
            let files = std::fs::read_dir(format!("/proc/{id}/fd")).into_iter().flatten().flatten();
            for file in files {
                let Ok(target) = std::fs::read_link(file.path()) else { continue };
                let target = target.to_string_lossy();
                if target.starts_with("/dev/nvidia") && pmon.is_none() {
                    pmon = start_pmon();
                } else if target.starts_with("/dev/dri/") {
                    let fd = file.file_name().to_string_lossy().into_owned();
                    if let Some(ns) = busiest_engine(id, &fd) {
                        engines.insert((id, fd), ns);
                    }
                }
            }
        }
        std::thread::sleep(EVERY);
    }
    let mut seconds = engines.values().sum::<u64>() as f64 / 1e9;
    let mut name = "the graphics card".to_string();
    if let Some((mut child, reader)) = pmon {
        let _ = child.kill();
        let _ = child.wait();
        // One reading a second; several of the program's processes can share it.
        let mut each: HashMap<usize, f64> = HashMap::new();
        for (i, (id, busy)) in reader.join().unwrap_or_default().into_iter().enumerate() {
            if processes.contains(&id) {
                *each.entry(i).or_default() += busy;
            }
        }
        seconds += each.values().map(|b| b.min(1.0)).sum::<f64>();
        name = nvidia_name().unwrap_or(name);
    }
    Some(Use { name, seconds, share: 0.0 })
}

fn busiest_engine(id: u32, fd: &str) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{id}/fdinfo/{fd}")).ok()?;
    let ns = text.lines().filter(|l| l.starts_with("drm-engine-")).filter_map(|l| {
        l.split_once(':')?.1.trim().strip_suffix("ns")?.trim().parse::<u64>().ok()
    });
    ns.max()
}

/// `nvidia-smi pmon` prints each process's use of the card once a second.
/// Each reading is (process, share of that second); readings of the same
/// second are not told apart, which is close enough for a sum.
fn start_pmon() -> Option<(Child, std::thread::JoinHandle<Vec<(u32, f64)>>)> {
    let mut child = Command::new("nvidia-smi")
        .args(["pmon", "-s", "u", "-d", "1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let lines = BufReader::new(child.stdout.take()?).lines();
    let reader = std::thread::spawn(move || {
        let mut found = Vec::new();
        for line in lines.map_while(Result::ok).filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if let (Some(id), Some(Ok(busy))) = (f.get(1).and_then(|p| p.parse().ok()), f.get(3).map(|s| s.parse::<f64>())) {
                found.push((id, busy / 100.0));
            }
        }
        found
    });
    Some((child, reader))
}

fn nvidia_name() -> Option<String> {
    let out = Command::new("nvidia-smi").args(["--query-gpu=name", "--format=csv,noheader"]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().next().map(|l| l.trim().to_string())
}

/// The card did most of the work.
pub const MOSTLY: f64 = 0.5;

impl Use {
    /// A sentence for the report, or None if the card hardly worked.
    pub fn note(&self) -> Option<String> {
        (self.share >= 0.2).then(|| {
            format!(
                "The graphics card ({}) worked for this program {:.0}% of the time. This tool can't see what it does there.",
                self.name,
                self.share * 100.0
            )
        })
    }

    pub const FIX: &'static str = "give the graphics card less work (for rendering: fewer samples or a smaller image; for AI models: a smaller model or batch), or look inside it with the card maker's tools, such as NVIDIA Nsight Systems.";

    pub fn why(&self) -> String {
        format!("the graphics card ({}) worked for it {:.0}% of the time, so most of the run is work done there.", self.name, self.share * 100.0)
    }
}

/// Adds what the card did to a report of `find`.
pub fn add_note(notes: &mut Vec<String>) {
    notes.extend(last_use().and_then(|u| u.note()));
}
