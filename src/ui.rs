//! The dashboard: a small web server that only this computer can reach. It
//! runs checks by starting this same program, one at a time so that they don't
//! disturb each other, and keeps the results on disk.
//!
//! The page can start programs, so every request needs the secret key from the
//! printed link, and the right host name: no other website can use it.

use crate::growth::split_words;
use crate::json::{Json, RESULT_VARIABLE};
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PAGE: &str = include_str!("ui.html");
const MAX_REQUEST: usize = 64 * 1024;
const MAX_LOG: usize = 32 * 1024;
const MAX_LISTED: usize = 200;

struct Job {
    id: u64,
    mode: String,
    commands: Vec<String>,
    folder: String,
    option: String,
    started: Instant,
    process: u32,
    log: Arc<Mutex<Vec<u8>>>,
    stopped: bool,
}

struct Server {
    key: String,
    port: u16,
    runs: PathBuf,
    job: Mutex<Option<Job>>,
}

type Answer = Result<String, (u16, String)>;

pub fn run(args: &[String]) -> Result<(), String> {
    let (port, rest) = crate::target::take_option(args, "--port");
    let open = match &rest[..] {
        [] => true,
        [flag] if flag == "--no-open" => false,
        _ => return Err("Usage: slowfinder ui [--port N] [--no-open]".into()),
    };
    let listener = match port {
        Some(p) => {
            let p: u16 = p.parse().map_err(|_| "--port needs a number from 1 to 65535")?;
            TcpListener::bind(("127.0.0.1", p)).map_err(|e| format!("Can't use port {p}: {e}"))?
        }
        None => (7878..7898)
            .find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
            .ok_or("Ports 7878 to 7897 are all in use. Pick another with --port N.")?,
    };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let runs = runs_folder()?;
    let server = Arc::new(Server { key: new_key()?, port, runs, job: Mutex::new(None) });
    let link = format!("http://127.0.0.1:{port}/?key={}", server.key);
    println!("The slowfinder dashboard is running. Open this link:\n\n  {link}\n\nPress Ctrl+C to stop it.");
    if open {
        let quiet = Command::new("xdg-open").arg(&link).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut browser) = quiet {
            std::thread::spawn(move || browser.wait());
        }
    }
    for stream in listener.incoming().flatten() {
        let server = server.clone();
        std::thread::spawn(move || serve(&server, stream));
    }
    Ok(())
}

fn runs_folder() -> Result<PathBuf, String> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let state = set("XDG_STATE_HOME").or_else(|| set("HOME").map(|h| h.join(".local/state")));
    let folder = state.ok_or("HOME is not set, so there is nowhere to keep results.")?.join("slowfinder/runs");
    // Results quote source code, so other users can't read them.
    let made = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder);
    made.map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    Ok(folder)
}

fn new_key() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    read.map_err(|e| format!("Could not make a secret key: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let (mut data, mut part) = (Vec::new(), [0u8; 8192]);
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut part).ok().filter(|n| *n > 0 && data.len() < MAX_REQUEST)?;
        data.extend_from_slice(&part[..n]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.split('?').next()?.to_string());
    let headers: HashMap<String, String> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
    let length: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    if length > MAX_REQUEST {
        return None;
    }
    let mut body = data.split_off(head_end + 4);
    while body.len() < length {
        let n = stream.read(&mut part).ok().filter(|n| *n > 0)?;
        body.extend_from_slice(&part[..n]);
    }
    Some(Request { method, path, headers, body: String::from_utf8_lossy(&body).into_owned() })
}

fn serve(server: &Arc<Server>, mut stream: TcpStream) {
    let Some(request) = read_request(&mut stream) else { return };
    let (status, kind, body) = match answer(server, &request) {
        Ok(body) if request.path == "/" => (200, "text/html", body),
        Ok(body) => (200, "application/json", body),
        Err((status, message)) => (status, "application/json", Json::Object(vec![("error", message.into())]).to_string()),
    };
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
         connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\r\n",
        if status == 200 { "OK" } else { "Error" },
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body.as_bytes()));
}

fn answer(server: &Arc<Server>, r: &Request) -> Answer {
    let host = r.headers.get("host").map_or("", String::as_str);
    if host != format!("127.0.0.1:{}", server.port) && host != format!("localhost:{}", server.port) {
        return Err((403, "Wrong address.".into()));
    }
    // The page itself holds nothing secret.
    if r.method == "GET" && r.path == "/" {
        return Ok(PAGE.into());
    }
    if r.headers.get("x-slowfinder-key") != Some(&server.key) {
        return Err((403, "Open the link that slowfinder printed in the terminal.".into()));
    }
    let form = parse_form(&r.body);
    match (r.method.as_str(), r.path.as_str()) {
        ("GET", "/api/info") => Ok(info()),
        ("GET", "/api/runs") => Ok(list_runs(&server.runs)),
        ("GET", "/api/state") => Ok(state(server)),
        ("POST", "/api/run") => start(server, &form).map_err(|e| (400, e)),
        ("POST", "/api/stop") => stop(server),
        ("POST", "/api/delete") => {
            // Parsed as a number, so it can't name any other file.
            let id: u64 = form.get("id").and_then(|i| i.parse().ok()).ok_or((400, "Which result?".to_string()))?;
            std::fs::remove_file(server.runs.join(format!("{id}.json"))).map_err(|e| (400, format!("Could not delete it: {e}")))?;
            Ok("{}".into())
        }
        _ => Err((404, "No such page.".into())),
    }
}

fn parse_form(body: &str) -> HashMap<String, String> {
    body.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn decode(text: &str) -> String {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 2;
            }
            (b'+', _) => out.push(b' '),
            (b, _) => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The folder to start in, examples to try, and whether the sensors are on.
fn info() -> String {
    let home = env!("CARGO_MANIFEST_DIR");
    let example = |label: &str, mode: &str, commands: &[&str]| {
        Json::Object(vec![("label", label.into()), ("mode", mode.into()), ("commands", commands.into()), ("folder", home.into())])
    };
    let examples = if Path::new(home).join("examples/wasted.js").exists() {
        vec![
            example("A loop that wastes memory", "find", &["examples/wasted.js"]),
            example("A search that blows up", "grow", &["node examples/grow_bad.js 30000", "node examples/grow_bad.js 90000"]),
            example("Programs started one by one", "wait", &["examples/process_bad.py"]),
            example("Was the loop fix worth it?", "prove", &["node examples/wasted.js", "node examples/fixed.js"]),
        ]
    } else {
        Vec::new()
    };
    let level = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid").unwrap_or_default();
    let folder = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
    Json::Object(vec![
        ("folder", folder.into()),
        ("examples", Json::List(examples)),
        ("sensors_off", level.trim().parse::<i32>().is_ok_and(|l| l > 2).into()),
    ])
    .to_string()
}

/// The newest results first. Each file already holds JSON.
fn list_runs(folder: &Path) -> String {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut ids: Vec<u64> = files.filter_map(|f| f.file_name().to_str()?.strip_suffix(".json")?.parse().ok()).collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    let read = |id: &u64| std::fs::read_to_string(folder.join(format!("{id}.json"))).ok().filter(|t| t.ends_with('}'));
    let runs: Vec<String> = ids.iter().take(MAX_LISTED).filter_map(read).collect();
    format!("[{}]", runs.join(","))
}

fn about(job: &Job) -> Vec<(&'static str, Json)> {
    vec![
        ("id", (job.id as f64).into()),
        ("mode", job.mode.as_str().into()),
        ("commands", job.commands[..].into()),
        ("folder", job.folder.as_str().into()),
        ("option", job.option.as_str().into()),
        ("seconds", job.started.elapsed().as_secs_f64().into()),
        ("log", String::from_utf8_lossy(&job.log.lock().unwrap()).into_owned().into()),
    ]
}

fn state(server: &Server) -> String {
    let job = server.job.lock().unwrap();
    Json::Object(vec![("running", job.as_ref().map_or(Json::Null, |j| Json::Object(about(j))))]).to_string()
}

fn start(server: &Arc<Server>, form: &HashMap<String, String>) -> Result<String, String> {
    let field = |name: &str| form.get(name).map_or("", |v| v.trim()).to_string();
    let (mode, option) = (field("mode"), field("option"));
    let two = matches!(mode.as_str(), "grow" | "prove");
    let commands: Vec<String> = if two { vec![field("first"), field("second")] } else { vec![field("first")] };
    if commands.iter().any(String::is_empty) {
        return Err(if two { "Fill in both commands." } else { "Say which program to run." }.into());
    }
    let mut folder = field("folder");
    if let (Some(rest), Ok(home)) = (folder.strip_prefix('~'), std::env::var("HOME")) {
        folder = home + rest;
    }
    if !Path::new(&folder).is_dir() {
        return Err(format!("There is no folder {folder}"));
    }
    let mut args = vec![mode.clone()];
    let flag = match mode.as_str() {
        "find" => "--min-share",
        "grow" => "--times",
        "prove" => "--runs",
        "wait" => "",
        _ => return Err("Unknown kind of check.".into()),
    };
    if !option.is_empty() && !flag.is_empty() {
        option.parse::<f64>().map_err(|_| "The option needs a number.")?;
        args.extend([flag.to_string(), option.clone()]);
    }
    if two {
        args.extend(commands.iter().cloned());
    } else {
        args.extend(split_words(&commands[0])?);
    }

    let mut current = server.job.lock().unwrap();
    if current.is_some() {
        return Err("Another check is still running. Two at once would disturb each other.".into());
    }
    let id = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let result = server.runs.join(format!("{id}.result"));
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(program)
        .args(&args)
        .current_dir(&folder)
        .env(RESULT_VARIABLE, &result)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start the check: {e}"))?;
    let log = Arc::new(Mutex::new(Vec::new()));
    let readers = [
        child.stdout.take().map(|s| collect(s, log.clone())),
        child.stderr.take().map(|s| collect(s, log.clone())),
    ];
    let process = child.id();
    *current = Some(Job { id, mode, commands, folder, option, started: Instant::now(), process, log, stopped: false });
    drop(current);

    let server = server.clone();
    std::thread::spawn(move || {
        let ok = child.wait().is_ok_and(|s| s.success());
        // A program left behind can hold the output open, so don't wait long.
        let waited = Instant::now();
        while readers.iter().flatten().any(|r| !r.is_finished()) && waited.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let found = std::fs::read_to_string(&result).ok();
        let _ = std::fs::remove_file(&result);
        let mut current = server.job.lock().unwrap();
        let Some(job) = current.as_ref() else { return };
        if job.stopped {
            remove_leftovers(process);
        } else {
            let mut text = Json::Object(about(job)).to_string();
            text.pop();
            text += &format!(",\"ok\":{ok},\"result\":{}}}", found.as_deref().unwrap_or("null"));
            if let Err(e) = std::fs::write(server.runs.join(format!("{id}.json")), text) {
                eprintln!("slowfinder: could not save the result: {e}");
            }
        }
        *current = None;
    });
    Ok(Json::Object(vec![("id", (id as f64).into())]).to_string())
}

/// Keeps the end of what the program prints.
fn collect(mut from: impl Read + Send + 'static, log: Arc<Mutex<Vec<u8>>>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut part = [0u8; 8192];
        while let Ok(n) = from.read(&mut part) {
            if n == 0 {
                break;
            }
            let mut log = log.lock().unwrap();
            log.extend_from_slice(&part[..n]);
            let extra = log.len().saturating_sub(MAX_LOG);
            log.drain(..extra);
        }
    })
}

fn stop(server: &Server) -> Answer {
    let mut current = server.job.lock().unwrap();
    let job = current.as_mut().ok_or((400, "Nothing is running.".to_string()))?;
    job.stopped = true;
    let list: Vec<String> = with_children(job.process).iter().map(u32::to_string).collect();
    let _ = Command::new("kill").arg("-KILL").args(&list).stderr(Stdio::null()).status();
    Ok("{}".into())
}

/// The process and everything it started, itself first.
fn with_children(process: u32) -> Vec<u32> {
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

/// A stopped check can't delete its own temporary folders.
fn remove_leftovers(process: u32) {
    let mine = format!("slowfinder-{process}-");
    for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&mine) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_forms() {
        let form = parse_form("mode=find&first=node+a.js+%22b+c%22&folder=%2Ftmp%2F%C3%A9&odd=100%");
        assert_eq!(form["first"], "node a.js \"b c\"");
        assert_eq!(form["folder"], "/tmp/é");
        assert_eq!(form["odd"], "100%");
    }

    #[test]
    fn finds_started_programs() {
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        assert!(with_children(std::process::id()).contains(&child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
