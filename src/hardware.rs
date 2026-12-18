//! Rules about how the CPU itself works, and which of your code is busy.

use crate::analyze::{display_name, project_class, stride_of, Walk, MIN_TIME_SHARE};
use crate::binary::{self, Code, Location, Segments, Step};
use crate::perf::{Frame, Kind, Sample};
use crate::report::Finding;
use crate::target::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const CACHE_LINE: u64 = 64;
/// Cycles lost when the CPU guesses a branch wrong. Real CPUs lose about 13 to
/// 20, so this errs on the low side.
const GUESS_COST: u64 = 13;
const MIN_GUESS_SHARE: f64 = 0.10;
/// High on purpose: at 20% (in jq), a faster allocator gave no proven gain.
const MIN_ALLOC_SHARE: f64 = 0.30;
const MIN_SHARED_TIME: f64 = 0.10;
const MIN_SAMPLES: usize = 50;

/// Cores slow each other down when one writes to a cache line others use.
pub fn shared_lines(samples: &[&Sample], share: &dyn Fn(&str) -> f64, min: Option<f64>) -> Vec<Finding> {
    let mut lines: BTreeMap<u64, Vec<&Sample>> = BTreeMap::new();
    let mut in_function: HashMap<&str, usize> = HashMap::new();
    for s in samples.iter().filter(|s| s.kind == Kind::Memory && s.addr != 0) {
        lines.entry(s.addr / CACHE_LINE).or_default().push(s);
        *in_function.entry(&s.at.function).or_default() += 1;
    }
    // Function -> (samples on fought-over lines, all threads use the same bytes).
    let mut fights: BTreeMap<&str, (Vec<&Sample>, bool)> = BTreeMap::new();
    for hits in lines.values().filter(|h| h.len() >= MIN_SAMPLES) {
        if let Some(same_bytes) = is_fight(hits) {
            for s in hits {
                let entry = fights.entry(&s.at.function).or_insert((Vec::new(), same_bytes));
                entry.0.push(s);
            }
        }
    }
    let found = fights.into_iter().filter_map(|(function, (hits, same_bytes))| {
        let time_share = share(function) * hits.len() as f64 / in_function[function] as f64;
        if time_share < min.unwrap_or(MIN_SHARED_TIME) {
            return None;
        }
        let threads = hits.iter().map(|s| s.thread_id).collect::<BTreeSet<_>>().len();
        let (why, fix) = if same_bytes {
            (
                "They all update the same value, so only one core can work on it at a time.",
                "let each thread keep its own value, and combine them at the end.",
            )
        } else {
            (
                "They use different values, but those sit side by side in the same 64 bytes.",
                "keep each thread's data at least 64 bytes apart, using padding or alignment.",
            )
        };
        Some(Finding {
            function: display_name(function),
            time_share,
            location: usual_line(hits.iter().map(|s| (&s.at, 1)), 0),
            why: vec![format!("{threads} threads keep fighting over the same piece of memory."), why.into()],
            fix: fix.into(),
        })
    });
    found.collect()
}

/// Whether threads take turns on a cache line and at least one writes to it.
/// Gives `Some(true)` if they use the same bytes.
fn is_fight(hits: &[&Sample]) -> Option<bool> {
    let turns = hits.windows(2).filter(|w| w[0].thread_id != w[1].thread_id).count();
    let loads = hits.iter().filter(|s| s.is_load).count();
    let slow = hits.iter().filter(|s| s.is_slow && s.is_load).count();
    // Handing data from one thread to the next gives few turns, not many.
    if turns * 5 < hits.len() || !hits.iter().any(|s| s.is_store) || slow * 10 < loads.max(1) {
        return None;
    }
    let mut users: BTreeMap<u64, BTreeSet<u32>> = BTreeMap::new();
    for s in hits {
        users.entry(s.addr).or_default().insert(s.thread_id);
    }
    let shared = hits.iter().filter(|s| users[&s.addr].len() > 1).count();
    Some(shared * 2 > hits.len())
}

/// The CPU guesses which way each `if` goes, and loses time when it is wrong.
pub fn bad_guesses(samples: &[&Sample], total: u64, language: Language, min: Option<f64>) -> Vec<Finding> {
    let mut misses: BTreeMap<(&str, &str), Vec<&Sample>> = BTreeMap::new();
    for s in samples.iter().filter(|s| s.kind == Kind::BranchMiss && is_own(&s.at, language)) {
        misses.entry((&s.at.binary, &s.at.function)).or_default().push(s);
    }
    let found = misses.into_iter().filter_map(|((_, function), hits)| {
        let count: u64 = hits.iter().map(|s| s.weight).sum();
        let time_share = (count * GUESS_COST) as f64 / total.max(1) as f64;
        if hits.len() < MIN_SAMPLES || time_share < min.unwrap_or(MIN_GUESS_SHARE) {
            return None;
        }
        // Without a line to point at, there is nothing useful to say.
        let location = usual_line(hits.iter().map(|s| (&s.at, 1)), 0)?;
        Some(Finding {
            function: display_name(function),
            time_share,
            location: Some(condition_near(location)),
            why: vec![
                "the CPU keeps guessing wrong about which way this code will go.".into(),
                "Each wrong guess throws away work it had already started.".into(),
            ],
            fix: "make the choice predictable (sort or group the data first), or compute it without an `if`.".into(),
        })
    });
    found.collect()
}

/// Samples land just after the branch. That is a few lines further down, or
/// back at the top of the loop if the branch was the last thing in it.
fn condition_near(location: Location) -> Location {
    let source = std::fs::read_to_string(&location.file).unwrap_or_default();
    let lines: Vec<&str> = source.lines().collect();
    let is_condition = |l: &str| ["if ", "if(", "else if", " ? ", "match ", "while"].iter().any(|w| l.contains(w));
    let start = location.line.min(lines.len());
    let is_loop = |l: &str| l.trim_start().starts_with("for") || l.trim_start().starts_with("while");
    if start > 0 && is_loop(lines[start - 1]) {
        let mut depth = 0i32;
        for (i, l) in lines.iter().enumerate().skip(start - 1).take(40) {
            if i >= start && is_condition(l) {
                return Location { line: i + 1, text: l.trim().into(), ..location };
            }
            depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
            if depth <= 0 && i >= start {
                break;
            }
        }
    }
    match (start.saturating_sub(3)..start).rev().find(|i| is_condition(lines[*i])) {
        Some(i) => Location { line: i + 1, text: lines[i].trim().into(), ..location },
        None => location,
    }
}

/// Time spent inside malloc and free, charged to the line that called them.
/// Without debug symbols, the C library's inner functions have no name, so a
/// sample there counts if malloc or free called it.
pub fn allocations(samples: &[&Sample], total: u64, min: Option<f64>) -> Option<Finding> {
    let mut weight = 0;
    let mut callers = Vec::new();
    let in_allocator = |s: &Sample| {
        is_system(&s.at)
            && (is_allocator(&s.at.function) || s.callers.iter().take_while(|f| is_system(f)).any(|f| is_allocator(&f.function)))
    };
    for s in samples.iter().filter(|s| s.kind == Kind::Cycles && in_allocator(s)) {
        weight += s.weight;
        callers.extend(s.callers.iter().find(|f| !is_system(f)).map(|f| (f, s.weight)));
    }
    let time_share = weight as f64 / total.max(1) as f64;
    if time_share < min.unwrap_or(MIN_ALLOC_SHARE) {
        return None;
    }
    let location = usual_line(callers.iter().copied(), 1);
    let function = match (&location, callers.first()) {
        (Some(l), Some(_)) => {
            let at_line = callers.iter().find(|(f, _)| {
                let address = Segments::load(&f.binary).address(f.offset).saturating_sub(1);
                binary::own_line(&f.binary, address).is_some_and(|o| o.line == l.line)
            });
            at_line.map_or("the whole program".into(), |(f, _)| f.function.clone())
        }
        _ => "the whole program".into(),
    };
    Some(Finding {
        function,
        time_share,
        location,
        why: vec![
            "it spends this time asking for small pieces of memory and giving them back.".into(),
            "This is only the cost of malloc and free, not the work done with the memory.".into(),
        ],
        fix: "reuse one buffer, or reserve space once instead of once per item.".into(),
    })
}

fn is_allocator(function: &str) -> bool {
    const NAMES: [&str; 14] = [
        "malloc", "free", "calloc", "realloc", "cfree", "_int_malloc", "_int_free", "_int_realloc",
        "unlink_chunk", "malloc_consolidate", "tcache_", "sysmalloc", "operator new", "operator delete",
    ];
    let name = function.trim_start_matches("__libc_").trim_start_matches("__GI_").trim_start_matches("__libc_");
    let is_word_end = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_lowercase());
    NAMES.iter().any(|n| name.strip_prefix(n).is_some_and(|rest| n.ends_with('_') || is_word_end(rest)))
}

/// Loads that jump far ahead on every turn of the loop, as when walking down
/// the columns of a grid that is stored row by row.
pub fn long_steps(
    bin: &str,
    function: &str,
    time_share: f64,
    walks: &[Walk],
    segments: &Segments,
    code: &Code,
) -> Option<Finding> {
    let hottest = walks.iter().filter(|w| w.slow * 10 >= w.addrs.len() * 3).max_by_key(|w| w.slow)?;
    // A fixed object size means an array of structs, which has its own rule.
    if stride_of(hottest.addrs.clone()).is_some() {
        return None;
    }
    let address = segments.address(hottest.offset);
    let accesses = code.accesses_like(address);
    let used: u64 = accesses.iter().map(|l| l.width).sum();
    let distance = match code.step_at(address)? {
        Step::Bytes(n) if n >= 256 && used * 8 <= n => {
            // An unrolled loop does several jumps per turn, evenly spaced.
            let jumps = accesses.iter().map(|l| l.displacement.abs_diff(hottest.load.displacement));
            let jump = jumps.fold(n, gcd);
            format!("{} bytes", if jump >= 256 { jump } else { n })
        }
        Step::Runtime => "a whole row or more".to_string(),
        Step::Bytes(_) => return None,
    };
    let slow = 100.0 * hottest.slow as f64 / hottest.addrs.len() as f64;
    Some(Finding {
        function: display_name(function),
        time_share,
        location: binary::own_line(bin, address),
        why: vec![
            format!("each step of the loop jumps {distance} ahead in memory."),
            format!("{slow:.0}% of these loads had to wait for L3 cache or RAM."),
        ],
        fix: "swap the loops, so that the inner one moves to the next value in memory.".into(),
    })
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The line behind most of these samples, if one clearly stands out.
/// `back` is 1 for callers, whose address is the instruction after the call.
fn usual_line<'a>(frames: impl Iterator<Item = (&'a Frame, u64)>, back: u64) -> Option<Location> {
    let (share, location) = top_line(frames.map(|(f, weight)| (f, weight, back)))?;
    // Naming the wrong line is worse than naming none.
    (share > 1.0 / 3.0).then_some(location)
}

/// The line with the most weight, and its part of the total.
pub fn top_line<'a>(frames: impl Iterator<Item = (&'a Frame, u64, u64)>) -> Option<(f64, Location)> {
    let mut places: BTreeMap<&str, HashMap<(u64, u64), u64>> = BTreeMap::new();
    let mut total = 0;
    for (f, weight, back) in frames {
        *places.entry(&f.binary).or_default().entry((f.offset, back)).or_default() += weight;
        total += weight;
    }
    let mut lines: BTreeMap<(String, usize), (u64, Location)> = BTreeMap::new();
    for (bin, offsets) in places {
        let segments = Segments::load(bin);
        let mut offsets: Vec<_> = offsets.into_iter().collect();
        offsets.sort_by_key(|&(place, n)| (std::cmp::Reverse(n), place));
        offsets.truncate(200);
        let addresses: Vec<u64> =
            offsets.iter().map(|((o, back), _)| segments.address(*o).saturating_sub(*back)).collect();
        for (line, (_, n)) in binary::own_lines(bin, &addresses).into_iter().zip(offsets) {
            if let Some(l) = line {
                lines.entry((l.file.clone(), l.line)).or_insert((0, l)).0 += n;
            }
        }
    }
    let (n, location) = lines.into_values().max_by_key(|(n, _)| *n)?;
    Some((n as f64 / total.max(1) as f64, location))
}

fn is_system(frame: &Frame) -> bool {
    ["/usr/lib", "/lib", "["].iter().any(|p| frame.binary.starts_with(p))
}

pub fn is_own(frame: &Frame, language: Language) -> bool {
    match language {
        Language::Java => project_class(&frame.function).is_some(),
        Language::JavaScript => frame.function.contains(" /") || frame.function.contains(" file://"),
        _ => !is_system(frame) && frame.function != "[unknown]",
    }
}

/// The program's own functions by time, including the libraries they call.
pub fn busiest_own_code(samples: &[&Sample], total: u64, language: Language) -> Vec<(String, f64)> {
    let mut functions: HashMap<&str, (u64, Vec<(&Frame, u64, u64)>)> = HashMap::new();
    for s in samples.iter().filter(|s| s.kind == Kind::Cycles) {
        let mut frames = std::iter::once(&s.at).chain(&s.callers).enumerate();
        let own = frames.find(|(_, f)| is_own(f, language));
        let entry = functions.entry(own.map_or("(outside your code)", |(_, f)| &f.function)).or_default();
        entry.0 += s.weight;
        // A caller's address is the instruction after the call, so step back.
        entry.1.extend(own.map(|(depth, f)| (f, s.weight, depth.min(1) as u64)));
    }
    let total = total.max(1) as f64;
    let mut list: Vec<_> = functions.into_iter().map(|(f, (n, frames))| (f, n as f64 / total, frames)).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    list.retain(|(_, share, _)| *share >= MIN_TIME_SHARE / 5.0);
    list.truncate(5);
    let describe = |(name, share, frames): (&str, f64, Vec<(&Frame, u64, u64)>)| {
        let mut label = display_name(name).trim().to_string();
        if let Some((part, l)) = top_line(frames.into_iter()) {
            label += &format!("\n        busiest line ({:.0}%): {}:{}\n        {}", part * share * 100.0, l.file, l.line, l.text);
        }
        (label, share)
    };
    list.into_iter().map(describe).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(thread_id: u32, addr: u64, is_store: bool) -> Sample {
        Sample {
            kind: Kind::Memory,
            thread: "t".into(),
            thread_id,
            weight: 1,
            addr,
            is_load: !is_store,
            is_store,
            is_slow: true,
            at: Frame { function: "work".into(), binary: "/none".into(), offset: 0, start: 0 },
            callers: vec![],
        }
    }

    fn fight(hits: Vec<Sample>) -> Option<bool> {
        is_fight(&hits.iter().collect::<Vec<_>>())
    }

    #[test]
    fn tells_kinds_of_sharing_apart() {
        let neighbours = (0..100).map(|i| hit(i % 4, 64 + 8 * (i % 4) as u64, i % 3 == 0)).collect();
        assert_eq!(fight(neighbours), Some(false));
        assert_eq!(fight((0..100).map(|i| hit(i % 4, 64, i % 3 == 0)).collect()), Some(true));
        // Read-only data, and data handed over once, are both fine.
        assert_eq!(fight((0..100).map(|i| hit(i % 4, 64, false)).collect()), None);
        assert_eq!(fight((0..100).map(|i| hit(i / 50, 64, i % 3 == 0)).collect()), None);
    }

    #[test]
    fn counts_unnamed_code_inside_malloc() {
        let libc = "/usr/lib/x86_64-linux-gnu/libc.so.6";
        let frame = |function: &str, binary: &str| Frame { function: function.into(), binary: binary.into(), offset: 0, start: 0 };
        let inner = Sample {
            kind: Kind::Cycles,
            at: frame("[unknown]", libc),
            callers: vec![frame("free", libc), frame("main", "/none")],
            ..hit(1, 0, false)
        };
        let elsewhere = Sample { callers: vec![frame("qsort", libc), frame("main", "/none")], ..inner.clone() };
        let found = allocations(&[&inner, &inner, &elsewhere], 3, None).expect("malloc and free");
        assert!((found.time_share - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn knows_allocator_functions() {
        for f in ["malloc", "cfree@GLIBC_2.2.5", "__libc_malloc2", "_int_free_merge_chunk", "operator new(unsigned long)"] {
            assert!(is_allocator(f), "{f}");
        }
        for f in ["freeze", "mallocate", "main", "handle"] {
            assert!(!is_allocator(f), "{f}");
        }
    }
}
