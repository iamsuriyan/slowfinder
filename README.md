# slowfinder

Runs your program, finds the slow line, explains why in plain English, and
checks whether your fix really made it faster. It uses the CPU's own sensors
and fixed rules. No AI.

![The dashboard, showing the slow line of examples/calls_bad.py](docs/find.png)

A 30-second demo is in [docs/demo.mp4](docs/demo.mp4), and a landing page in
[docs/index.html](docs/index.html).

## Install

Linux on x86-64:

```sh
curl -fsSL https://raw.githubusercontent.com/iamsuriyan/slowfinder/main/install.sh | sh
```

It downloads the latest release, checks its checksum, puts `slowfinder` in
`~/.local/bin` and runs `slowfinder doctor`, which says what works on this
computer and how to fix what doesn't.

Or install via APT on Ubuntu / Debian:

```sh
curl -fsSL https://iamsuriyan.github.io/slowfinder/apt/slowfinder.gpg | sudo tee /usr/share/keyrings/slowfinder.gpg > /dev/null
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/slowfinder.gpg] https://iamsuriyan.github.io/slowfinder/apt stable main" | sudo tee /etc/apt/sources.list.d/slowfinder.list
sudo apt update && sudo apt install slowfinder
```

Or download the `.deb` package directly:

```sh
curl -fsSLO https://github.com/iamsuriyan/slowfinder/releases/latest/download/slowfinder-amd64.deb
sudo apt install ./slowfinder-amd64.deb
```

Most CPU and memory rules need Linux `perf` (not required for Python or `wait`):

```sh
sudo apt install linux-tools-common linux-tools-$(uname -r)    # Ubuntu
sudo sysctl -w kernel.perf_event_paranoid=2    # resets at reboot; not needed for Python
```

Or build it yourself with `cargo build --release`.

## Use

    slowfinder find examples/wasted.js
    slowfinder grow 'node examples/grow_bad.js 30000' 'node examples/grow_bad.js 90000'
    slowfinder prove 'node examples/wasted.js' 'node examples/fixed.js'

- `find` runs the program once and looks for code that wastes the CPU's time.
- `grow` runs it on a small and a bigger input and looks for slow algorithms:
  code whose work grows much faster than the data.
- `wait` looks for lines that wait for the network, the disk, a lock or another
  program instead of working.
- `prove` times two versions against each other.
- `ui` opens a dashboard in the browser that runs all of these and keeps the
  results in `~/.local/state/slowfinder/runs`. It only listens on this computer,
  and every start makes a new secret link.
- `doctor` says which of these work on this computer.

| Language | Command | Needs |
|---|---|---|
| C, C++, Rust | `find ./app` | `-O2 -g`, or `rustc -O -g` |
| JavaScript, TypeScript | `find app.js`, `find app.ts` | Node (`.ts` needs a version that runs it directly) |
| Java | `find Main.java`, `find java -cp out Main` | `libperf-jvmti.so`, which comes with Linux perf packages |
| Python | `find app.py`, `find python3.11 app.py` | Python 3.8 or newer; 3.12 or newer also counts calls |

## What it checks

| Rule | Languages | Reported when |
|---|---|---|
| Wasted data: a loop loads whole objects but uses a small part | All but Python | 5%+ of CPU time, 10%+ of the loads miss L1 and L2, and at most 50% of the bytes are used |
| Unpredictable branches: the CPU keeps guessing an `if` wrong | All but Python | Wrong guesses cost about 10%+ of CPU time |
| Threads fighting over one piece of memory | All but Python | 10%+ of CPU time, with threads taking turns and at least one writing |
| Too many small allocations | C, C++, Rust | malloc and free take 30%+ of CPU time |
| Grids walked in the wrong order | C, C++, Rust | Each loop step jumps 256+ bytes, and 30%+ of the loads miss L1 and L2 |
| Heavy regex use, charged to the class that calls it | Java | Regex matching takes 5%+ of CPU time |
| `for...of` that Node did not optimize | JS, TS | Node's iterator helper takes 10%+ of CPU time |
| Number work in a plain Python loop | Python | The loop takes 20%+ of CPU time, not counting library calls or comprehensions |
| A small function called very often | Python | 100,000+ calls of under 50 µs each, together 10%+ of CPU time. If its first 1,000 calls often had the same input and gave the same answer, it suggests `functools.cache` |
| The same work done twice | Python | A function got an input it already had in 20%+ of its first 1,000 calls, and that repeated work is 5%+ of CPU time |

Use `find --min-share 1 ...` to also see problems from 1% of CPU time up. Big
programs often spread their time over many functions.

### Slow algorithms (`grow`, all languages)

It reports a function when its work grows faster than size^1.5 (4x the data,
8x the work) and it is 5%+ of the bigger run. It counts CPU instructions, not
time, so cache misses don't look like a slow algorithm. Python is the
exception: there it uses CPU time. Work that can't be matched to a function in
a small Java or Node run is counted against every function, so the growth it
reports is on the low side.

Use inputs that run for at least a second or so. A function can also be listed
because the output itself grows that fast, or because of how your own code
calls a library, so read the "mostly called from" line.

### Waiting (`wait`, all languages)

    ./target/release/slowfinder wait app.py

It reports a line that spends 10%+ of the run time waiting, says how often and
for what, and whether the waits come one after another. Three or more at the
same time are fine, except for a lock. Waiting for work or for other threads is
normal and not reported.

For a server, which never ends by itself, send it some work and press Ctrl+C,
or let the tool stop it:

    slowfinder wait --for 30 server.py      # also works with find and grow

It then reports on what ran until it stopped. Waits still going on at that
moment are not counted. Python reading its own modules at startup is not
counted either: it is slow only the first time, before the computer keeps the
files in memory.

It also says how busy the graphics card was for the program (NVIDIA through
`nvidia-smi`, others through Linux), and reports the card when it works for
more than half of the run. It can't see what the card does.

| Language | How | Needs |
|---|---|---|
| Python | times every call into C code: `sys.monitoring` from Python 3.12, `sys.setprofile` before | Python 3.8; tested on 3.9 to 3.14 |
| JavaScript, TypeScript | async hooks time every `await` and callback | Node 24 tested |
| Java | Java Flight Recorder | a JDK; not the CPU sensors |
| C, C++, Rust | a small preloaded library times the calls that can wait | built with `-g`; `strace` if statically linked |

Unlike `find`, this works without the CPU sensors, so it should work on any CPU.
It cost 0 to 5% extra time in two C programs, and 25% to 50% in four Python and
Node programs.

Python with `uvloop` (as in uvicorn and FastAPI) is watched from a second
thread, which looks every 2 ms at what each task is waiting for.

Can't be tied to a line: Rust async code (tokio) and other programs built
directly on `epoll`. Their waits happen in one place, the runtime's event loop,
and only the runtime knows which task each is for. It then only says how long
the main thread waited.

## Checking the tool itself

    cargo test     # the rules, on made-up data
    ./check.sh     # every example: right problem, right line, no false alarms
    tests/ui.sh    # the dashboard, in a headless Chrome or Chromium

`check.sh` skips the examples that need a sensor this computer doesn't have.
`SLOWFINDER_SENSORS=counters` or `=timer` pretends that a sensor is missing,
to check what happens on other CPUs. GitHub runs all three on every push.

## How it works

1. `perf` samples CPU time and memory loads. Node and Java save the machine
   code they generate, so samples can be matched to source lines.
2. The distance between sampled addresses gives the size of each object. It
   takes a vote, because garbage collectors leave breaks between objects.
3. The machine code shows which bytes of each object the loop reads.
4. Python is sampled by line instead, since its cost is the interpreter.

## Limits

- Linux only, x86-64. Mac and Windows don't have `perf`, and the sensors work
  differently there.
- `find` and `grow` work best on AMD CPUs with IBS (Zen and newer) and on Intel
  CPUs with load sampling (most since 2008). Without them, as in most virtual
  machines, the memory rules are skipped; without CPU counters too, the branch
  rule is. The report says so. Tested on one machine (Ryzen 7 7435HS), with
  Node 24, Java 25 and Python 3.14; Intel support is written from Intel's
  documentation and not yet tested on a real Intel CPU.
- `wait` was tested on 23 examples and 14 open-source programs. It found real
  waits in curl, SQLite, Redis, pip, npm, Maven and sqlite-utils, some of them
  caused by how the test used the program.
- `find` and `grow` were tested on 34 example checks and about 60 open-source programs, on one
  machine. On 56 of them, `grow` flagged seven: five real slow algorithms (Less,
  Handlebars, CoffeeScript, cppcheck, docutils), one where the output grows
  that way by design (Sphinx), and one caused by the test script (SymPy). Three
  ran too briefly to judge. Most inputs were generated, so real files may
  gain less. See `findings/`.
- On the same 56, `find` gave wrong advice for two (Lua and Pygments). Both are
  now examples that must stay quiet. Expect more cases like these.
- Time is counted without Java's and Node's background threads, which compile
  code and clean up memory.
- Not checked: linked lists, garbage collection, wasteful writes, and what
  happens inside a graphics card.
- Python's call counts are estimates, often 10% to 30% low, so they are shown
  as "over N". Checking for repeated inputs adds about 10% to 20% to the run.
  Python before 3.12 can't count calls cheaply, so those two rules need 3.12;
  the report says when they were skipped.
- Python: main thread only, and scripts only (no `python -m`).
- Bundled or minified JavaScript is reported at its position in the bundle.
- `prove` times the whole program, including startup.
