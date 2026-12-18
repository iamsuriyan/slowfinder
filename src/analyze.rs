//! The rules. No AI: each verdict is a threshold on measured numbers.

use crate::binary::{self, Code, Load, Location, Segments};
use crate::perf::{Frame, Kind, Sample};
use crate::hardware;
use crate::report::{Finding, Report};
use crate::target::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const CACHE_LINE: u64 = 64;
/// Fewer samples than this per instruction is too little to see a pattern.
const MIN_SAMPLES: usize = 50;
pub const MIN_TIME_SHARE: f64 = 0.05;
const MIN_SLOW_LOADS: f64 = 0.10;
const MAX_USED: f64 = 0.50;
const MAX_STRIDE: u64 = 1 << 12;
/// Garbage collectors store objects in blocks. This is the size Node uses.
const BLOCK: u64 = 1 << 18;
const MIN_ITERATOR_SHARE: f64 = 0.10;
/// Threads where Java and Node compile code and clean up memory. The program
/// mostly doesn't wait for them, and they can hide what it does wait for.
const BACKGROUND: [&str; 8] =
    ["C1 Comp", "C2 Comp", "GC Thread", "G1 ", "VM Thread", "VM Periodic", "V8Worker", "Sweeper"];

/// One load instruction, or several that read the same field.
pub struct Walk {
    pub offset: u64,
    pub load: Load,
    pub addrs: Vec<u64>,
    pub slow: usize,
}

pub fn analyze(samples: &[Sample], language: Language, min_share: Option<f64>) -> Report {
    let min_time = min_share.unwrap_or(MIN_TIME_SHARE);
    let (background, samples): (Vec<&Sample>, Vec<&Sample>) =
        samples.iter().partition(|s| is_background(s, language));
    let weigh = |list: &[&Sample]| -> u64 {
        list.iter().filter(|s| s.kind == Kind::Cycles).map(|s| s.weight).sum()
    };
    let (background, total) = (weigh(&background), weigh(&samples));

    let mut time: HashMap<&str, u64> = HashMap::new();
    // First and last sampled instruction of each function.
    let mut extent: HashMap<(&str, &str), (u64, u64)> = HashMap::new();
    let mut starts: HashMap<(&str, &str), u64> = HashMap::new();
    let mut loads: BTreeMap<(&str, &str), BTreeMap<u64, Vec<&Sample>>> = BTreeMap::new();
    for s in &samples {
        let function = (s.at.binary.as_str(), s.at.function.as_str());
        let range = extent.entry(function).or_insert((s.at.offset, s.at.offset));
        *range = (range.0.min(s.at.offset), range.1.max(s.at.offset));
        let start = starts.entry(function).or_insert(s.at.start);
        *start = s.at.start.min(*start);
        if s.kind == Kind::Cycles {
            *time.entry(&s.at.function).or_default() += s.weight;
        } else if s.kind == Kind::Memory && s.is_load && s.addr != 0 {
            loads.entry(function).or_default().entry(s.at.offset).or_default().push(s);
        }
    }
    let cycles = samples.iter().filter(|s| s.kind == Kind::Cycles).count();
    let share = |f: &str| *time.get(f).unwrap_or(&0) as f64 / total.max(1) as f64;
    let count: usize = loads.values().flat_map(|f| f.values()).map(Vec::len).sum();
    let mut busiest: Vec<_> = time.keys().map(|f| (f.to_string(), share(f))).collect();
    busiest.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut findings = hardware::shared_lines(&samples, &share, min_share);
    let contended: BTreeSet<String> = findings.iter().map(|f| f.function.clone()).collect();
    findings.extend(hardware::bad_guesses(&samples, total, language, min_share));
    if language == Language::Native {
        findings.extend(hardware::allocations(&samples, total, min_share));
    }
    for ((bin, function), by_offset) in loads {
        let time_share = share(function);
        if time_share < min_time || contended.contains(&display_name(function)) {
            continue;
        }
        let segments = Segments::load(bin);
        let (first, last) = extent[&(bin, function)];
        let start = segments.address(starts[&(bin, function)]);
        let code = Code::load(bin, start, segments.address(first), segments.address(last));
        let mut walks = Vec::new();
        for (offset, hits) in by_offset.into_iter().filter(|(_, h)| h.len() >= MIN_SAMPLES) {
            let address = segments.address(offset);
            let Some(load) = code.load_at(address) else {
                if !code.contains(address) {
                    eprintln!("slowfinder: skipped a load in {function}: can't read the instruction at {address:#x}");
                }
                continue;
            };
            let addrs = hits.iter().map(|s| s.addr).collect();
            walks.push(Walk { offset, load, addrs, slow: hits.iter().filter(|s| s.is_slow).count() });
        }
        if language == Language::Native {
            findings.extend(hardware::long_steps(bin, function, time_share, &walks, &segments, &code));
        }
        for (stride, walks) in group_by_stride(walks) {
            findings.extend(judge(bin, function, time_share, stride, walks, language, &segments, &code));
        }
    }
    if language == Language::JavaScript {
        findings.extend(slow_iterator(&busiest, min_share.unwrap_or(MIN_ITERATOR_SHARE), min_time));
    }
    if language == Language::Java {
        findings.extend(heavy_regex(&samples, total, min_time));
    }
    findings.sort_by(|a, b| b.time_share.total_cmp(&a.time_share));
    // A function can be compiled several times, which repeats the finding.
    let mut seen = BTreeSet::new();
    findings.retain(|f| seen.insert((f.function.clone(), f.fix.clone())));
    let mut findings = merge_same_line(findings);
    findings.sort_by(|a, b| b.time_share.total_cmp(&a.time_share));

    let busiest = hardware::busiest_own_code(&samples, total, language);
    let mut notes = Vec::new();
    if !samples.iter().any(|s| s.kind == Kind::Memory) {
        notes.push("This CPU gave no memory samples, so memory problems were not checked.".to_string());
    }
    if !samples.iter().any(|s| s.kind == Kind::BranchMiss) {
        notes.push("This computer gave no CPU counters (common in virtual machines), so wrong guesses at `if`s were not checked.".to_string());
    }
    Report {
        notes,
        evidence: format!("{cycles} time samples, {count} memory loads"),
        background: background as f64 / (background + total).max(1) as f64,
        too_short: cycles < 200,
        findings,
        busiest,
    }
}

/// Compilers copy small functions into their callers, so one line can show up
/// in several functions. Expects the biggest finding first, and keeps that one.
fn merge_same_line(findings: Vec<Finding>) -> Vec<Finding> {
    let mut merged: Vec<Finding> = Vec::new();
    for f in findings {
        let place = |f: &Finding| f.location.as_ref().map(|l| (l.file.clone(), l.line));
        match merged.iter_mut().find(|m| place(m).is_some() && place(m) == place(&f) && m.fix == f.fix) {
            Some(m) => m.time_share += f.time_share,
            None => merged.push(f),
        }
    }
    merged
}

pub fn is_background(sample: &Sample, language: Language) -> bool {
    language != Language::Native && BACKGROUND.iter().any(|b| sample.thread.starts_with(b))
}

/// Finds the object size behind each load. Copies of the same load, made when
/// the compiler unrolls a loop, are pooled so that they give the real size.
fn group_by_stride(walks: Vec<Walk>) -> BTreeMap<u64, Vec<Walk>> {
    let mut by_field: BTreeMap<(i64, u64), Vec<Walk>> = BTreeMap::new();
    for w in walks {
        by_field.entry((w.load.displacement, w.load.width)).or_default().push(w);
    }
    let mut groups: BTreeMap<u64, Vec<Walk>> = BTreeMap::new();
    for walks in by_field.into_values() {
        let pooled = stride_of(walks.iter().flat_map(|w| w.addrs.iter().copied()).collect());
        for w in walks {
            if let Some(stride) = pooled.or_else(|| stride_of(w.addrs.clone())) {
                groups.entry(stride).or_default().push(w);
            }
        }
    }
    groups
}

/// Applies the wasted-data rule to loads that step through memory together.
#[allow(clippy::too_many_arguments)]
fn judge(
    bin: &str,
    function: &str,
    time_share: f64,
    stride: u64,
    mut walks: Vec<Walk>,
    language: Language,
    segments: &Segments,
    code: &Code,
) -> Option<Finding> {
    let total: usize = walks.iter().map(|w| w.addrs.len()).sum();
    let slow = walks.iter().map(|w| w.slow).sum::<usize>() as f64 / total as f64;
    if slow < MIN_SLOW_LOADS {
        return None;
    }
    if walks.iter().any(|w| code.follows_links(segments.address(w.offset))) {
        return None;
    }
    // Node's object pointers are stored with 1 added to them.
    let tag = if language == Language::JavaScript { 1 } else { 0 };
    let spans: Vec<_> = walks
        .iter()
        .flat_map(|w| code.accesses_like(segments.address(w.offset)))
        .map(|l| ((l.displacement + tag).rem_euclid(stride as i64) as u64, l.width))
        .collect();
    let (used, loaded) = usage(stride, &spans);
    if used as f64 / loaded as f64 > MAX_USED {
        return None;
    }

    // Hottest first. Some instructions have no line number, so try them all.
    walks.sort_by_key(|w| std::cmp::Reverse(w.addrs.len()));
    let locations: Vec<Vec<Location>> =
        walks.iter().map(|w| binary::locations(bin, segments.address(w.offset))).collect();
    // Outermost frame: the user's loop rather than an inlined helper.
    let fallback = locations.iter().find_map(|l| l.last()).cloned();

    let waste = 100.0 * (1.0 - used as f64 / loaded as f64);
    let mut why = vec![format!("{waste:.0}% of the memory it loads is never used.")];
    let (location, fix);
    if language == Language::Native {
        let structs = binary::structs(bin);
        let named = locations
            .iter()
            .flatten()
            .find_map(|l| Some((l.clone(), binary::match_field(&structs, stride, &l.text)?)));
        match named {
            Some((l, (name, size, field))) => {
                why.push(format!("The loop reads `{field}`, but each `{name}` is {size} bytes, so the rest comes along."));
                fix = format!("keep `{field}` in its own array instead of inside `{name}`.");
                location = Some(l);
            }
            None => {
                why.push(format!("It reads {used} bytes, then jumps ahead {stride} bytes to the next value."));
                fix = "store those values side by side in their own array.".to_string();
                location = fallback;
            }
        }
    } else {
        let array = match language {
            Language::Java => "a plain array, such as int[] or double[]",
            _ => "their own array (a typed array if they are numbers)",
        };
        let named = locations.iter().flatten().find_map(|l| {
            let source = std::fs::read_to_string(&l.file).ok()?;
            let (line, text, field) = binary::field_in_loop(&source, l.line)?;
            Some((Location { file: l.file.clone(), line, text }, field))
        });
        match named {
            Some((l, field)) => {
                why.push(format!("The loop reads `{field}`, but each object takes about {stride} bytes, so the rest comes along."));
                fix = format!("keep the `{field}` values in {array}, or loop over fewer objects.");
                location = Some(l);
            }
            None => {
                why.push(format!("It uses {used} bytes out of each object, and objects are about {stride} bytes apart."));
                fix = format!("keep the values this loop needs in {array}, or loop over fewer objects.");
                location = fallback;
            }
        }
    }
    why.push(format!("{:.0}% of these loads had to wait for L3 cache or RAM.", slow * 100.0));
    Some(Finding { function: display_name(function), time_share, location, why, fix })
}

/// Node normally removes the cost of `for...of`. When it can't, the time shows
/// up in its built-in iterator.
fn slow_iterator(busiest: &[(String, f64)], min_helper: f64, min_time: f64) -> Option<Finding> {
    let (_, helper_share) = busiest.iter().find(|(f, _)| f == "Builtin:ArrayIteratorPrototypeNext")?;
    if *helper_share < min_helper {
        return None;
    }
    let location = busiest
        .iter()
        .take_while(|(_, share)| *share >= min_time)
        .find_map(|(f, share)| Some((for_of_loop(f)?, *share)));
    // Calling the helper also slows the loop itself, so count both.
    let (location, loop_share) = location.map_or((None, 0.0), |(l, s)| (Some(l), s));
    Some(Finding {
        function: "for...of loop".into(),
        time_share: helper_share + loop_share,
        location,
        why: vec![
            format!("Node calls a helper function for every item, using {:.0}% of CPU time.", helper_share * 100.0),
            "It usually optimizes that away, but it did not here.".into(),
        ],
        fix: "use an index loop: for (let i = 0; i < items.length; i++)".into(),
    })
}

/// Charges time spent in Java's regex library to the class that called it.
fn heavy_regex(samples: &[&Sample], total: u64, min_time: f64) -> Vec<Finding> {
    let mut classes: HashMap<&str, (u64, Vec<&Frame>)> = HashMap::new();
    for s in samples.iter().filter(|s| s.kind == Kind::Cycles) {
        let mut in_regex = false;
        for frame in std::iter::once(&s.at).chain(&s.callers) {
            if let Some(class) = project_class(&frame.function) {
                if in_regex {
                    let entry = classes.entry(class).or_default();
                    entry.0 += s.weight;
                    entry.1.push(frame);
                }
                break;
            }
            in_regex |= frame.function.starts_with("java.util.regex.");
        }
    }
    let heavy = classes.into_iter().filter(|(_, (w, _))| *w as f64 >= min_time * total as f64);
    heavy
        .map(|(class, (weight, frames))| {
            let time_share = weight as f64 / total as f64;
            Finding {
                function: class.to_string(),
                time_share,
                location: common_location(&frames, &format!("{}.java", class.replace('.', "/"))),
                why: vec![
                    "it spends this time matching regular expressions.".into(),
                    "It is probably running the same patterns over and over.".into(),
                ],
                fix: "match less often: stop at the first useful match, or remember earlier results.".into(),
            }
        })
        .collect()
}

/// The outer class of the program's own code: `app.Filter$$Lambda.0x1.test(int)`
/// gives `app.Filter`. `None` for Java's library and for the JVM itself.
pub fn project_class(function: &str) -> Option<&str> {
    let name = function.split('(').next()?;
    let library = ["java.", "javax.", "jdk.", "sun.", "com.sun."];
    if name.contains("::") || name.contains(' ') || library.iter().any(|l| name.starts_with(l)) {
        return None;
    }
    // Constructors look like `app.Filter<init>`.
    let name = name.split('<').next()?;
    match name.split_once('$') {
        Some((outer, _)) => Some(outer),
        None => name.rsplit_once('.').map(|(class, _)| class),
    }
}

/// The line in `file` behind most of these frames, if one clearly stands out.
fn common_location(frames: &[&Frame], file: &str) -> Option<Location> {
    let mut places: HashMap<(&str, u64), usize> = HashMap::new();
    for f in frames {
        *places.entry((&f.binary, f.offset)).or_default() += 1;
    }
    let mut places: Vec<_> = places.into_iter().collect();
    places.sort_by_key(|&(place, n)| (std::cmp::Reverse(n), place));
    let mut lines: BTreeMap<usize, (usize, Location)> = BTreeMap::new();
    for &((bin, offset), n) in places.iter().take(20) {
        // A caller's address is the instruction after the call, so step back.
        let address = Segments::load(bin).address(offset).saturating_sub(1);
        if let Some(l) = binary::nearest_line(bin, address, file) {
            lines.entry(l.line).or_insert((0, l)).0 += n;
        }
    }
    // Naming the wrong line is worse than naming none.
    let (n, location) = lines.into_values().max_by_key(|(n, _)| *n)?;
    (n * 2 > frames.len()).then_some(location)
}

/// Finds the first `for...of` inside a function named `name file:line:column`.
fn for_of_loop(function: &str) -> Option<Location> {
    let (place, _) = function.rsplit_once(':')?;
    let (place, line) = place.rsplit_once(':')?;
    let (_, file) = place.split_once(' ')?;
    let file = file.strip_prefix("file://").unwrap_or(file);
    let start: usize = line.parse().ok()?;
    let source = std::fs::read_to_string(file).ok()?;
    let (index, text) = source
        .lines()
        .enumerate()
        .skip(start.saturating_sub(1))
        .find(|(_, l)| l.contains("for (") && l.contains(" of "))?;
    Some(Location { file: file.into(), line: index + 1, text: text.trim().into() })
}

/// `totalHealth /app/game.js:10:2` becomes `totalHealth`.
pub fn display_name(function: &str) -> String {
    if function.starts_with(" /") || function.starts_with(" file://") {
        // Node runs the top level of a file as a function that starts at 1:1.
        let top = function.ends_with(":1:1");
        return if top { "top level of the script" } else { "unnamed function" }.into();
    }
    match function.split_once(" /").or_else(|| function.split_once(" file://")) {
        Some((name, _)) => name.to_string(),
        None => function.to_string(),
    }
}

/// Bytes read and bytes pulled into cache, per step through memory.
fn usage(stride: u64, spans: &[(u64, u64)]) -> (u64, u64) {
    let mut bytes = BTreeSet::new();
    let mut lines = BTreeSet::new();
    for &(start, width) in spans {
        for b in start..start + width {
            bytes.insert(b % stride);
            lines.insert(b % stride / CACHE_LINE);
        }
    }
    (bytes.len() as u64, (lines.len() as u64 * CACHE_LINE).min(stride))
}

/// Objects of one size, stored in a row, are a whole number of objects apart.
/// Garbage collectors leave breaks in the row, so take the largest size that
/// fits clearly more than half of the gaps. Twice the real size fits only half.
pub fn stride_of(mut addrs: Vec<u64>) -> Option<u64> {
    addrs.sort_unstable();
    let gaps = |same_block: bool| -> Vec<u64> {
        let pairs = addrs.windows(2).filter(|w| w[1] > w[0]);
        pairs.filter(|w| !same_block || w[0] / BLOCK == w[1] / BLOCK).map(|w| w[1] - w[0]).collect()
    };
    // Gaps that cross into another block say nothing about the object size.
    let near = gaps(true);
    let gaps = if near.len() >= MIN_SAMPLES { near } else { gaps(false) };
    if gaps.len() < MIN_SAMPLES {
        return None;
    }
    let needed = (0.5 + 2.0 / (gaps.len() as f64).sqrt()).max(0.6) * gaps.len() as f64;
    (16..=MAX_STRIDE)
        .rev()
        .step_by(4)
        .find(|size| gaps.iter().filter(|g| *g % size == 0).count() as f64 >= needed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random but repeatable picks from an array of `n` items (splitmix64).
    fn picks(n: u64, count: u64) -> impl Iterator<Item = u64> {
        (1..=count).map(move |i| {
            let z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        })
    }

    #[test]
    fn finds_struct_size_from_addresses() {
        let addrs = picks(100_000, 500).map(|i| 0x1000 + 56 + 64 * i).collect();
        assert_eq!(stride_of(addrs), Some(64));
    }

    #[test]
    fn one_line_in_two_functions_is_one_finding() {
        let finding = |function: &str, line, time_share| Finding {
            function: function.into(),
            time_share,
            location: Some(Location { file: "a.js".into(), line, text: String::new() }),
            why: Vec::new(),
            fix: "fix".into(),
        };
        let merged = merge_same_line(vec![finding("f", 3, 0.5), finding("main", 3, 0.25), finding("g", 9, 0.1)]);
        let got: Vec<_> = merged.iter().map(|f| (f.function.as_str(), f.time_share)).collect();
        assert_eq!(got, [("f", 0.75), ("g", 0.1)]);
    }

    #[test]
    fn plain_arrays_have_no_stride() {
        for width in [1, 4, 8] {
            assert_eq!(stride_of(picks(100_000, 500).map(|i| 0x1000 + width * i).collect()), None);
        }
    }

    #[test]
    fn survives_breaks_left_by_a_garbage_collector() {
        // 80-byte objects in 256 KB pages, each page starting at a new offset.
        let addrs = picks(2_000_000, 3000).map(|i| {
            let (page, slot) = (i / 3200, i % 3200);
            page * 262_144 + (page * 48) % 80 + slot * 80
        });
        assert_eq!(stride_of(addrs.collect()), Some(80));
    }

    #[test]
    fn copes_with_few_samples_per_block() {
        // About one sample per block, as on a CPU running at a low clock speed.
        let addrs = picks(2_000_000, 700).map(|i| {
            let (page, slot) = (i / 3200, i % 3200);
            page * 262_144 + (page * 48) % 80 + slot * 80
        });
        assert_eq!(stride_of(addrs.collect()), Some(80));
    }

    #[test]
    fn unrolled_copies_give_the_real_object_size() {
        let load = Load { width: 4, displacement: 48 };
        let walks = (0..4)
            .map(|k| Walk {
                offset: k,
                load,
                addrs: picks(200_000, 1600).filter(|i| i % 4 == k).map(|i| 0x1000 + 56 * i).collect(),
                slow: 0,
            })
            .collect();
        assert_eq!(group_by_stride(walks).into_keys().collect::<Vec<_>>(), [56]);
    }

    #[test]
    fn unrolled_loop_gives_the_same_waste() {
        assert_eq!(usage(64, &[(40, 8)]), (8, 64));
        assert_eq!(usage(256, &[(40, 8), (104, 8), (168, 8), (232, 8)]), (32, 256));
    }

    #[test]
    fn big_struct_only_counts_cache_lines_it_touches() {
        assert_eq!(usage(1024, &[(0, 8), (8, 8)]), (16, 64));
    }

    #[test]
    fn tells_project_code_from_the_java_library() {
        assert_eq!(project_class("app.x.Filter$$Lambda.0x0000.test(java.lang.Object)"), Some("app.x.Filter"));
        assert_eq!(project_class("app.Filter$Rule.matches(int)"), Some("app.Filter"));
        assert_eq!(project_class("app.Filter.accept(app.Event)"), Some("app.Filter"));
        assert_eq!(project_class("java.util.regex.Pattern$BnM.match(int)"), None);
        assert_eq!(project_class("G1ParScanThreadState::trim_queue(unsigned int)"), None);
        assert_eq!(project_class("Interpreter"), None);
    }

    #[test]
    fn charges_regex_time_to_its_caller() {
        let frame = |f: &str| Frame { function: f.into(), binary: "/none".into(), offset: 0, start: 0 };
        let sample = |at: &str| Sample {
            kind: Kind::Cycles,
            thread: "java".into(),
            thread_id: 1,
            weight: 10,
            addr: 0,
            is_load: false,
            is_store: false,
            is_slow: false,
            at: frame(at),
            callers: vec![frame("java.util.stream.X.y()"), frame("app.Filter.accept(int)"), frame("app.Main.main()")],
        };
        let samples = [sample("java.util.regex.Matcher.find()"), sample("java.util.HashMap.get()")];
        let found = heavy_regex(&samples.iter().collect::<Vec<_>>(), 20, 0.05);
        assert_eq!((found.len(), found[0].function.as_str(), found[0].time_share), (1, "app.Filter", 0.5));
    }

    #[test]
    fn shortens_javascript_names() {
        assert_eq!(display_name("totalHealth /a/b.js:10:2"), "totalHealth");
        assert_eq!(display_name("total_mass(std::vector<P> const&, float)"), "total_mass(std::vector<P> const&, float)");
    }
}
