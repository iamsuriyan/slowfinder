//! Looks things up in the compiled program: load sizes, source lines, structs.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Struct {
    pub name: String,
    pub size: u64,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Location {
    pub file: String,
    pub line: usize,
    pub text: String,
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Converts file offsets to the virtual addresses used by debug info.
pub struct Segments(Vec<(u64, u64, u64)>);

impl Segments {
    pub fn load(binary: &str) -> Self {
        Self::parse(&output("readelf", &["-lW", binary]))
    }

    fn parse(text: &str) -> Self {
        let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok();
        let segments = text.lines().filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 || f[0] != "LOAD" {
                return None;
            }
            Some((hex(f[1])?, hex(f[2])?, hex(f[4])?))
        });
        Segments(segments.collect())
    }

    pub fn address(&self, offset: u64) -> u64 {
        self.0
            .iter()
            .find(|(start, _, len)| offset >= *start && offset < start + len)
            .map_or(offset, |(start, vaddr, _)| offset - start + vaddr)
    }
}

/// What an instruction reads: how many bytes, and how far past its pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Load {
    pub width: u64,
    pub displacement: i64,
}

/// How far to read past the last sample, to see the end of its loop.
const PAST_LAST: u64 = 512;

/// The machine code of one function, in order.
pub struct Code {
    lines: Vec<(u64, String)>,
    /// First and last sampled instruction.
    sampled: (u64, u64),
}

impl Code {
    /// `start` must be a real instruction start, or x86 decodes as garbage.
    pub fn load(binary: &str, start: u64, first: u64, last: u64) -> Self {
        // objdump cuts instructions off at the stop address, and an x86
        // instruction can be up to 15 bytes long.
        let stop = last + PAST_LAST + 15;
        let (start, stop) = (format!("--start-address={start:#x}"), format!("--stop-address={stop:#x}"));
        let text = output("objdump", &["-d", "-Mintel", "--no-show-raw-insn", &start, &stop, binary]);
        Self::parse(&text, first, last)
    }

    fn parse(text: &str, first: u64, last: u64) -> Self {
        // `0000000000001570 <name>:` starts the next function.
        let is_next = |l: &str| {
            let header = l.strip_suffix(">:").and_then(|l| l.split_once(" <"));
            header.and_then(|(a, _)| u64::from_str_radix(a, 16).ok()).is_some_and(|a| a > last)
        };
        let lines = text.lines().take_while(|l| !is_next(l)).filter_map(|l| {
            let (address, instruction) = l.split_once(":\t")?;
            let address = u64::from_str_radix(address.trim(), 16).ok()?;
            (address <= last + PAST_LAST && instruction != "(bad)").then(|| (address, instruction.to_string()))
        });
        Code { lines: lines.collect(), sampled: (first, last) }
    }

    pub fn contains(&self, address: u64) -> bool {
        self.lines.binary_search_by_key(&address, |(a, _)| *a).is_ok()
    }

    /// `None` if the instruction has no visible memory operand, such as `ret`.
    pub fn load_at(&self, address: u64) -> Option<Load> {
        let i = self.lines.binary_search_by_key(&address, |(a, _)| *a).ok()?;
        parse_load(&self.lines[i].1)
    }

    /// Every access near the samples that uses the same pointer registers as
    /// the one at `address`, including ones that were never sampled.
    pub fn accesses_like(&self, address: u64) -> Vec<Load> {
        let Ok(i) = self.lines.binary_search_by_key(&address, |(a, _)| *a) else { return Vec::new() };
        let Some(pointer) = pointer_of(&self.lines[i].1) else { return Vec::new() };
        // Elsewhere in the function, the registers can hold something else.
        let (mut from, mut to) = self.sampled;
        if let Some([(start, _), .., (end, _)]) = self.innermost_loop(address) {
            (from, to) = (from.min(*start), to.max(*end));
        }
        let near = self.lines.iter().filter(|(a, _)| from <= *a && *a <= to);
        near.filter(|(_, t)| pointer_of(t) == Some(pointer)).filter_map(|(_, t)| parse_load(t)).collect()
    }
}

/// How far a load's pointer moves on each turn of the innermost loop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Bytes(u64),
    /// Added from a register, so the distance was only known while running.
    Runtime,
}

impl Code {
    fn innermost_loop(&self, address: u64) -> Option<&[(u64, String)]> {
        let loops = self.lines.iter().enumerate().filter_map(|(end, (at, text))| {
            let mut words = text.split_whitespace();
            if !words.next()?.starts_with('j') {
                return None;
            }
            let target = u64::from_str_radix(words.next()?, 16).ok()?;
            (target <= address && address <= *at).then_some((target, end))
        });
        let (target, end) = loops.max_by_key(|(target, end)| (*target, std::cmp::Reverse(*end)))?;
        let start = self.lines.binary_search_by_key(&target, |(a, _)| *a).ok()?;
        Some(&self.lines[start..=end])
    }

    /// Whether the loop finds its next object inside the current one, like a
    /// linked list. Its fields can't simply move to an array of their own.
    pub fn follows_links(&self, address: u64) -> bool {
        let Some(body) = self.innermost_loop(address) else { return false };
        let load = body.iter().find(|(a, _)| *a == address).and_then(|(_, t)| pointer_of(t));
        let Some(pointer) = load else { return false };
        let moves: Vec<(&str, &str)> =
            body.iter().filter_map(|(_, t)| t.strip_prefix("mov")?.trim_start().split_once(',')).collect();
        // `mov rdi,QWORD PTR [rdi]`, possibly by way of another register.
        let is_next = |from: &str| from.starts_with("QWORD") && pointer_of(from) == Some(pointer);
        let links = |from: &str| is_next(from) || moves.iter().any(|(to, f)| *to == from && is_next(f));
        // If the pointer also comes from elsewhere, such as an array of
        // objects, then the loop isn't following a list.
        let mut sources = moves.iter().filter(|(to, _)| *to == pointer).map(|(_, from)| *from).peekable();
        sources.peek().is_some() && sources.all(links)
    }

    pub fn step_at(&self, address: u64) -> Option<Step> {
        let body = self.innermost_loop(address)?;
        let (_, load) = body.iter().find(|(a, _)| *a == address)?;
        let mut steps = Vec::new();
        for part in pointer_of(load)?.split('+') {
            let (register, scale) = part.split_once('*').unwrap_or((part, "1"));
            let scale: u64 = scale.parse().ok()?;
            for (_, text) in body {
                steps.extend(match added_to(register, text) {
                    Some(Step::Bytes(n)) => Some(Step::Bytes(n * scale)),
                    other => other,
                });
            }
        }
        // More than one change per turn is not a simple walk.
        (steps.len() == 1).then(|| steps[0])
    }
}

/// What an instruction such as `add rax,0x40` adds to a register.
fn added_to(register: &str, instruction: &str) -> Option<Step> {
    let (name, operands) = instruction.split_once(char::is_whitespace)?;
    let operands = operands.split('#').next()?.trim();
    let hex = |s: &str| s.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok());
    if name == "inc" && operands == register {
        return Some(Step::Bytes(1));
    }
    let (target, value) = operands.split_once(',')?;
    if target != register {
        return None;
    }
    match name {
        // Subtracting shows up as adding a huge number.
        "add" | "sub" => match hex(value) {
            Some(n) => Some(Step::Bytes(n.min(n.wrapping_neg()))),
            None if value.starts_with('r') => Some(Step::Runtime),
            None => None,
        },
        "lea" => {
            let inner = value.strip_prefix('[')?.strip_suffix(']')?;
            hex(inner.strip_prefix(register)?.strip_prefix('+')?).map(Step::Bytes)
        }
        _ => None,
    }
}

/// The first line of the program's own source code at this address.
pub fn own_line(binary: &str, address: u64) -> Option<Location> {
    own_lines(binary, &[address]).pop()?
}

/// The same for many addresses at once, because opening a big binary is slow.
pub fn own_lines(binary: &str, addresses: &[u64]) -> Vec<Option<Location>> {
    let mut args = vec!["-a".to_string(), "-i".into(), "-e".into(), binary.into()];
    args.extend(addresses.iter().map(|a| format!("{a:#x}")));
    let text = output("addr2line", &args.iter().map(String::as_str).collect::<Vec<_>>());
    let mut found: Vec<Option<Location>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("0x") {
            found.push(None);
        } else if let Some(slot @ None) = found.last_mut() {
            *slot = parse_location(line).filter(|l| !l.file.starts_with("/usr/"));
        }
    }
    found.resize(addresses.len(), None);
    found
}

/// For each address: the names of all functions there, innermost first, and
/// the first place in the program's own source code.
pub fn own_calls(binary: &str, addresses: &[u64]) -> Vec<(Vec<String>, Option<(String, Location)>)> {
    let mut found: Vec<(Vec<String>, Option<(String, Location)>)> = Vec::new();
    // A command line can only be so long.
    for part in addresses.chunks(2000) {
        let mut args = vec!["-a".to_string(), "-f".into(), "-C".into(), "-i".into(), "-e".into(), binary.into()];
        args.extend(part.iter().map(|a| format!("{a:#x}")));
        let text = output("addr2line", &args.iter().map(String::as_str).collect::<Vec<_>>());
        let before = found.len();
        let mut function: Option<&str> = None;
        for line in text.lines() {
            if line.starts_with("0x") && function.is_none() {
                found.push((Vec::new(), None));
            } else if let Some(name) = function.take() {
                let Some((names, place)) = found.last_mut() else { continue };
                names.push(name.to_string());
                // Packages downloaded by Cargo aren't the program's own code.
                let own = |l: &Location| !l.file.starts_with("/usr/") && !l.file.contains("/.cargo/registry/");
                if place.is_none() {
                    *place = parse_location(line).filter(own).map(|l| (name.to_string(), l));
                }
            } else {
                function = Some(line);
            }
        }
        found.resize(before + part.len(), (Vec::new(), None));
    }
    found
}

/// Needs no libraries at run time, so none can be added either.
pub fn is_static(program: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    let found = path.split(':').map(|d| format!("{d}/{program}")).find(|p| Path::new(p).exists());
    let file = if program.contains('/') { program.to_string() } else { found.unwrap_or_default() };
    let headers = output("readelf", &["-lW", &file]);
    headers.contains(" LOAD ") && !headers.contains(" INTERP ")
}

fn parse_location(line: &str) -> Option<Location> {
    let (file, rest) = line.rsplit_once(':')?;
    let line: usize = rest.split_whitespace().next()?.parse().ok()?;
    // Library code that isn't on this machine has no readable source.
    let file = find_source(file.strip_prefix("file://").unwrap_or(file))?;
    let source = std::fs::read_to_string(&file).ok()?;
    let text = source.lines().nth(line.checked_sub(1)?)?.trim().to_string();
    Some(Location { file, line, text })
}

fn parse_load(instruction: &str) -> Option<Load> {
    Some(Load { width: width_of(instruction)?, displacement: displacement_of(instruction) })
}

/// The registers in `[rdi+rax*8+0x38]`: `rdi+rax*8`.
fn pointer_of(instruction: &str) -> Option<&str> {
    let inner = instruction.split('[').nth(1)?.split(']').next()?;
    let end = inner.rfind(['+', '-']).filter(|at| inner[at + 1..].starts_with("0x"));
    Some(&inner[..end.unwrap_or(inner.len())])
}

fn width_of(instruction: &str) -> Option<u64> {
    let word = instruction.split(" PTR ").next()?.split([' ', '\t', ',']).next_back()?;
    Some(match word {
        "BYTE" => 1,
        "WORD" => 2,
        "DWORD" => 4,
        "QWORD" => 8,
        "XMMWORD" => 16,
        "YMMWORD" => 32,
        "ZMMWORD" => 64,
        _ => return None,
    })
}

/// The constant in `[rdi+rax*8+0x38]`, which is the field's offset.
fn displacement_of(instruction: &str) -> i64 {
    let Some(inner) = instruction.split('[').nth(1).and_then(|s| s.split(']').next()) else { return 0 };
    let Some(at) = inner.rfind(['+', '-']) else { return 0 };
    let value = inner[at + 1..].strip_prefix("0x").and_then(|h| i64::from_str_radix(h, 16).ok()).unwrap_or(0);
    if inner[at..].starts_with('-') { -value } else { value }
}

/// Source locations for an instruction, innermost inlined call first.
pub fn locations(binary: &str, address: u64) -> Vec<Location> {
    let text = output("addr2line", &["-i", "-e", binary, &format!("{address:#x}")]);
    text.lines().filter_map(parse_location).collect()
}

/// The closest line to `address` that belongs to `file`, looking backwards first
/// because the call comes before the library code merged in after it. Compilers
/// merge library code into the function that calls it, so the exact address
/// often belongs to the library instead.
pub fn nearest_line(binary: &str, address: u64, file: &str) -> Option<Location> {
    const BACK: u64 = 4096;
    const FORWARD: u64 = 512;
    let mut args = vec!["-e".to_string(), binary.to_string()];
    let nearby = (address.saturating_sub(BACK)..=address).rev().chain(address + 1..address + FORWARD);
    args.extend(nearby.map(|a| format!("{a:#x}")));
    let text = output("addr2line", &args.iter().map(String::as_str).collect::<Vec<_>>());
    let line: usize = text.lines().find_map(|l| {
        let (found, rest) = l.rsplit_once(':')?;
        let line = rest.split_whitespace().next()?.parse().ok()?;
        (line > 0 && Path::new(found).ends_with(file)).then_some(line)
    })?;
    let file = find_source(file)?;
    let source = std::fs::read_to_string(&file).ok()?;
    let text = source.lines().nth(line - 1)?.trim().to_string();
    Some(Location { file, line, text })
}

/// Java only records `Main.java` or `com/app/Main.java`, so search for it.
pub fn find_source(file: &str) -> Option<String> {
    if Path::new(file).is_file() {
        return Some(file.to_string());
    }
    if file.starts_with('/') || file.starts_with('?') {
        return None;
    }
    let mut folders = vec![std::env::current_dir().ok()?];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            seen += 1;
            if seen > 50_000 {
                return None;
            }
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if !hidden && !path.ends_with("node_modules") && !path.ends_with("target") {
                    folders.push(path);
                }
            } else if path.ends_with(file) {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}

pub fn structs(binary: &str) -> Vec<Struct> {
    parse_structs(&output("readelf", &["--debug-dump=info", binary]))
}

fn parse_structs(text: &str) -> Vec<Struct> {
    #[derive(PartialEq)]
    enum At {
        Struct,
        Member,
        Other,
    }
    let mut found: Vec<Struct> = Vec::new();
    // Structs that enclose the current line, with their nesting depth.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut at = At::Other;
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with('<') && line.contains("Abbrev Number") {
            let depth = line[1..].split('>').next().and_then(|d| d.parse().ok()).unwrap_or(0);
            open.retain(|(d, _)| *d < depth);
            at = if line.contains("(DW_TAG_structure_type)") || line.contains("(DW_TAG_class_type)") {
                open.push((depth, found.len()));
                found.push(Struct::default());
                At::Struct
            } else if line.contains("(DW_TAG_member)")
                && open.last().is_some_and(|(d, _)| d + 1 == depth)
            {
                At::Member
            } else {
                At::Other
            };
            continue;
        }
        let Some(&(_, index)) = open.last() else { continue };
        let value = |l: &str| l.rsplit(": ").next().unwrap_or("").trim().to_string();
        if at == At::Struct && line.contains("DW_AT_name") {
            found[index].name = value(line);
        } else if at == At::Struct && line.contains("DW_AT_byte_size") {
            let v = value(line);
            found[index].size = match v.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).unwrap_or(0),
                None => v.parse().unwrap_or(0),
            };
        } else if at == At::Member && line.contains("DW_AT_name") {
            found[index].fields.push(value(line));
        }
    }
    found.retain(|s| s.size > 0 && !s.name.is_empty() && !s.fields.is_empty());
    found
}

/// Finds the struct and field a source line refers to, e.g. `p.health`.
/// `stride` may cover several structs if the compiler unrolled the loop.
pub fn match_field(structs: &[Struct], stride: u64, source: &str) -> Option<(String, u64, String)> {
    let accessed = accessed_names(source);
    let mut hits: HashMap<(String, u64), String> = HashMap::new();
    for s in structs.iter().filter(|s| stride % s.size == 0) {
        if let Some(f) = s.fields.iter().find(|f| accessed.contains(f)) {
            hits.insert((s.name.clone(), s.size), f.clone());
        }
    }
    // Only name a struct when there is exactly one possible answer.
    if hits.len() != 1 {
        return None;
    }
    hits.into_iter().next().map(|((name, size), field)| (name, size, field))
}

/// The only field read on a line or, if a loop starts there, inside the loop.
/// JavaScript and Java often report the `for` line instead of the line in it.
pub fn field_in_loop(source: &str, line: usize) -> Option<(usize, String, String)> {
    let mut depth = 0i32;
    let mut found: Option<(usize, String, String)> = None;
    for (i, text) in source.lines().enumerate().skip(line.checked_sub(1)?).take(60) {
        let mut names = accessed_names(text);
        names.retain(|n| n != "length");
        for name in names {
            match &found {
                Some((_, _, first)) if *first != name => return None,
                Some(_) => {}
                None => found = Some((i + 1, text.trim().to_string(), name)),
            }
        }
        depth += text.matches('{').count() as i32 - text.matches('}').count() as i32;
        if depth <= 0 {
            break;
        }
    }
    found
}

fn accessed_names(source: &str) -> Vec<String> {
    let code = source.split("//").next().unwrap_or("").replace("->", ".");
    code.split('.')
        .skip(1)
        .filter_map(|s| {
            let end = s.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(s.len());
            let is_call = s[end..].starts_with('(');
            (end > 0 && !is_call && !s.starts_with(|c: char| c.is_ascii_digit())).then(|| s[..end].to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_width_from_instruction() {
        assert_eq!(width_of("  401470:\tmovsxd rdx,DWORD PTR [rdi+0x38]"), Some(4));
        assert_eq!(width_of("  1:\taddsd  xmm0,QWORD PTR [rax]"), Some(8));
        assert_eq!(width_of("  1:\tmovups XMMWORD PTR [rax],xmm0"), Some(16));
    }

    #[test]
    fn reads_field_offset_from_instruction() {
        assert_eq!(displacement_of("mov rdi,QWORD PTR [rdi+0x47]"), 0x47);
        assert_eq!(displacement_of("cmp QWORD PTR [rdi-0x1],r12"), -1);
        assert_eq!(displacement_of("mov r8d,DWORD PTR [r12+r10*8+0x30]"), 0x30);
        assert_eq!(displacement_of("mov eax,DWORD PTR [rdi+rax*4]"), 0);
        assert_eq!(displacement_of("mov eax,DWORD PTR [rdi]"), 0);
    }

    #[test]
    fn finds_unsampled_reads_through_the_same_pointer() {
        let text = "0000000000000010 <f>:\n  10:\tmovdqu xmm0,XMMWORD PTR [rsi+rax*4+0x10]\n  16:\tmovdqu xmm1,XMMWORD PTR [rsi+rax*4+0x20]\n  1c:\tmov    edx,DWORD PTR [rdi+0x20]\n  1f:\tret\n  20:\t(bad)\n";
        let code = Code::parse(text, 0, 0x1f);
        assert_eq!(
            code.accesses_like(0x10),
            [Load { width: 16, displacement: 16 }, Load { width: 16, displacement: 32 }]
        );
        assert_eq!(code.load_at(0x1c), Some(Load { width: 4, displacement: 32 }));
        assert!(code.contains(0x1f) && code.load_at(0x1f).is_none());
        assert!(!code.contains(0x20));
    }

    #[test]
    fn tells_linked_lists_from_arrays() {
        let list = "  10:\tcmp    rsi,QWORD PTR [rdi+0x8]\n  14:\tmov    rdi,QWORD PTR [rdi]\n  18:\tjne    10 <f>\n";
        assert!(Code::parse(list, 0, 0x18).follows_links(0x10));
        let copied = "  10:\tcmp    rsi,QWORD PTR [rdi+0x8]\n  14:\tmov    rax,QWORD PTR [rdi]\n  18:\tmov    rdi,rax\n  1c:\tjne    10 <f>\n";
        assert!(Code::parse(copied, 0, 0x1c).follows_links(0x10));
        // Node: takes an object from an array, then its boxed number.
        let boxed = "  10:\tmov    rdx,QWORD PTR [rbx+rax*8+0xf]\n  14:\tmov    rdx,QWORD PTR [rdx+0x17]\n  18:\tadd    rax,0x1\n  1c:\tjne    10 <f>\n";
        assert!(!Code::parse(boxed, 0, 0x1c).follows_links(0x14));
        let array = "  10:\tmov    rax,QWORD PTR [rdi+0x8]\n  14:\tadd    rdi,0x40\n  18:\tjne    10 <f>\n";
        assert!(!Code::parse(array, 0, 0x18).follows_links(0x10));
    }

    #[test]
    fn measures_the_step_of_the_innermost_loop() {
        // An outer loop (0x10 to 0x30) around an inner one (0x14 to 0x20).
        let text = "  10:\tmov    rax,rdi\n  14:\tmovsd  xmm0,QWORD PTR [rax]\n  18:\tadd    rax,0x7d00\n  1c:\tcmp    rax,rdx\n  20:\tjne    14 <f+0x4>\n  24:\tadd    rdi,0x8\n  28:\tmov    ecx,DWORD PTR [rdi+rsi*4]\n  30:\tjne    10 <f>\n";
        let code = Code::parse(text, 0, 0x30);
        assert_eq!(code.step_at(0x14), Some(Step::Bytes(0x7d00)));
        assert_eq!(code.step_at(0x28), Some(Step::Bytes(8)));
        assert_eq!(added_to("rax", "add    rax,rdx"), Some(Step::Runtime));
        assert_eq!(added_to("rax", "add    rax,0xffffffffffffffc0"), Some(Step::Bytes(64)));
        assert_eq!(added_to("rax", "lea    rax,[rax+0x40]"), Some(Step::Bytes(64)));
        assert_eq!(added_to("rax", "add    rcx,0x40"), None);
    }

    #[test]
    fn looks_inside_the_loop_for_the_field() {
        let source = "function f(ps) {\n  for (let i = 0; i < ps.length; i++) {\n    sum += ps[i].health;\n  }\n  log(ps.other);\n}";
        assert_eq!(field_in_loop(source, 2), Some((3, "sum += ps[i].health;".into(), "health".into())));
        assert_eq!(field_in_loop(source, 5), Some((5, "log(ps.other);".into(), "other".into())));
    }

    #[test]
    fn converts_offsets_when_segments_are_shifted() {
        let s = Segments::parse("  LOAD  0x001000 0x0000000000002000 0x0000000000002000 0x000500 0x000500 R E 0x1000");
        assert_eq!(s.address(0x1010), 0x2010);
        assert_eq!(s.address(0x9000), 0x9000);
    }

    #[test]
    fn parses_nested_structs() {
        let text = " <1><2d>: Abbrev Number: 2 (DW_TAG_structure_type)
    <2e>   DW_AT_name        : (indirect string, offset: 0x1): Player
    <32>   DW_AT_byte_size   : 64
 <2><3a>: Abbrev Number: 3 (DW_TAG_member)
    <3b>   DW_AT_name        : health
 <2><40>: Abbrev Number: 2 (DW_TAG_structure_type)
    <41>   DW_AT_name        : Inner
    <42>   DW_AT_byte_size   : 8
 <3><43>: Abbrev Number: 3 (DW_TAG_member)
    <44>   DW_AT_name        : a
 <2><45>: Abbrev Number: 3 (DW_TAG_member)
    <46>   DW_AT_name        : id";
        let s = parse_structs(text);
        assert_eq!(s[0], Struct { name: "Player".into(), size: 64, fields: vec!["health".into(), "id".into()] });
        assert_eq!(s[1].fields, ["a"]);
    }

    #[test]
    fn refuses_to_guess_between_two_structs() {
        let s = |n: &str| Struct { name: n.into(), size: 64, fields: vec!["mass".into()] };
        assert!(match_field(&[s("A"), s("B")], 64, "sum += p.mass").is_none());
        assert_eq!(match_field(&[s("A")], 256, "sum += p->mass").unwrap().1, 64);
        assert!(match_field(&[s("A")], 64, "sum += mass").is_none());
    }
}
