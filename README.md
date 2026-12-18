# slowfinder

Runs your program, finds the slow line, explains why in plain English, and
checks whether your fix really made it faster. It uses the CPU's own sensors
and fixed rules. No AI.

## Use

    cargo build --release
    sudo sysctl -w kernel.perf_event_paranoid=2    # resets at reboot; not needed for Python

    ./target/release/slowfinder find examples/wasted.js
    ./target/release/slowfinder grow 'node examples/grow_bad.js 30000' 'node examples/grow_bad.js 90000'
    ./target/release/slowfinder prove 'node examples/wasted.js' 'node examples/fixed.js'

- `find` runs the program once and looks for code that wastes the CPU's time.
- `grow` runs it on a small and a bigger input and looks for slow algorithms:
  code whose work grows much faster than the data.
- `wait` looks for lines that wait for the network, the disk, a lock or another
  program instead of working.
- `prove` times two versions against each other.
- `ui` opens a dashboard in the browser that runs all of these and keeps the
  results in `~/.local/state/slowfinder/runs`. It only listens on this computer,
  and every start makes a new secret link.

| Language | Command | Needs |
|---|---|---|
| C, C++, Rust | `find ./app` | `-O2 -g`, or `rustc -O -g` |
| JavaScript, TypeScript | `find app.js`, `find app.ts` | Node (`.ts` needs a version that runs it directly) |
| Java | `find Main.java`, `find java -cp out Main` | `libperf-jvmti.so`, which comes with Linux perf packages |
| Python | `find app.py` | Python 3 |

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
normal and not reported. The program has to end by itself.

| Language | How | Needs |
|---|---|---|
| Python | `sys.monitoring` times every call into C code | Python 3.12 |
| JavaScript, TypeScript | async hooks time every `await` and callback | Node 24 tested |
| Java | Java Flight Recorder | a JDK; not the CPU sensors |
| C, C++, Rust | a small preloaded library times the calls that can wait | built with `-g`; `strace` if statically linked |

Unlike `find`, this works without the CPU sensors, so it should work on any CPU.
It cost 0 to 5% extra time in two C programs, and 25% to 50% in four Python and
Node programs.

Can't be tied to a line: Rust async code (tokio), programs built on `epoll`,
and Python with `uvloop`. It then only says how long the main thread waited.

## Checking the tool itself

    cargo test     # the rules, on made-up data
    ./check.sh     # every example: right problem, right line, no false alarms

## How it works

1. `perf` samples CPU time and memory loads. Node and Java save the machine
   code they generate, so samples can be matched to source lines.
2. The distance between sampled addresses gives the size of each object. It
   takes a vote, because garbage collectors leave breaks between objects.
3. The machine code shows which bytes of each object the loop reads.
4. Python is sampled by line instead, since its cost is the interpreter.

## Limits

- `find` and `grow` need, except for Python, Linux on an AMD CPU with IBS. Tested on one
  machine (Ryzen 7 7435HS), with Node 24, Java 25 and Python 3.14.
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
- Not checked: linked lists, garbage collection, wasteful writes, and work done
  on a graphics card.
- Python: main thread only, and scripts only (no `python -m`).
- Bundled or minified JavaScript is reported at its position in the bundle.
- `prove` times the whole program, including startup.
