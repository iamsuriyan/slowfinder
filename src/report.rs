//! What the tool found, and how it is shown.

use crate::binary::Location;
use crate::json::{self, Json};

const MAX_SHOWN: usize = 10;

pub struct Finding {
    pub function: String,
    pub time_share: f64,
    pub location: Option<Location>,
    pub why: Vec<String>,
    pub fix: String,
}

#[derive(Default)]
pub struct Report {
    pub evidence: String,
    /// Share of all CPU time used by compiler and memory-cleanup threads.
    pub background: f64,
    pub too_short: bool,
    pub findings: Vec<Finding>,
    /// Busiest places, to show when there is nothing to fix.
    pub busiest: Vec<(String, f64)>,
    /// What could not be checked on this computer.
    pub notes: Vec<String>,
}

fn save(report: &Report) {
    let findings = report.findings.iter().take(MAX_SHOWN).map(|f| {
        let place = f.location.as_ref().map(|l| (l.file.as_str(), l.line));
        json::finding(&f.function, place, &[], &f.why, &f.fix, f.time_share)
    });
    let busiest = report.busiest.iter().map(|(name, share)| {
        let (name, from) = name.split_once('\n').unwrap_or((name, ""));
        let from = from.trim().trim_start_matches("called from ");
        Json::Object(vec![("name", name.into()), ("from", from.into()), ("share", (*share).into())])
    });
    json::save_result(vec![
        ("evidence", report.evidence.as_str().into()),
        ("background", report.background.into()),
        ("too_short", report.too_short.into()),
        ("findings", Json::List(findings.collect())),
        ("busiest", Json::List(busiest.collect())),
        ("notes", report.notes[..].into()),
    ]);
}

pub fn print(report: &Report) {
    save(report);
    println!("\n--- slowfinder: {} ---", report.evidence);
    for note in &report.notes {
        println!("{note}");
    }
    if report.background >= 0.10 {
        println!(
            "Not counted below: {:.0}% of CPU time went to background compiling and memory cleanup.",
            report.background * 100.0
        );
    }
    if report.too_short {
        println!("The program ran too briefly to judge. Give it a bigger input (1 second or more).");
        return;
    }
    if report.findings.is_empty() {
        println!("Found no problem that its rules cover. Most time is spent in:");
        for (name, share) in &report.busiest {
            println!("  {:>3.0}%  {name}", share * 100.0);
        }
        println!("(It only knows a few rules so far, so other problems may exist.)");
    }
    if report.findings.len() > MAX_SHOWN {
        println!("Showing the {MAX_SHOWN} biggest of {} problems.", report.findings.len());
    }
    for f in report.findings.iter().take(MAX_SHOWN) {
        println!("\nSLOW: {}", f.function);
        if let Some(l) = &f.location {
            println!("  at {}:{}\n     {}", l.file, l.line, l.text);
        }
        for (i, line) in f.why.iter().enumerate() {
            println!("  {} {line}", if i == 0 { "why:" } else { "    " });
        }
        println!("  fix: {}", f.fix);
        // No speedup estimate: a fix can also cut garbage collection or the
        // cost of nearby code, so a limit worked out from this share is wrong.
        println!("  worth it? this is {:.0}% of the program's CPU time.", f.time_share * 100.0);
        println!("  next: make the change, then check it with `slowfinder prove`.");
    }
}
