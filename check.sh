#!/bin/bash
# Runs slowfinder on every example. A slow example must give exactly one
# finding, of the right kind and on the right line. A fixed example must give none.
#   ./check.sh            all examples
#   ./check.sh sharing    only examples whose name contains "sharing"
cd "$(dirname "$0")" || exit 1
cargo build --release -q || exit 1
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
# Some rules need sensors that not every CPU has. Without them, skip.
doctor=$(./target/release/slowfinder doctor)
has() { grep -q "^  $1 *yes" <<< "$doctor"; }
# PYTHON=python3.9 ./check.sh .py runs the Python examples with another Python.
python=${PYTHON:-python3}
can() {
  case $1 in
    memory) has "memory sensor" ;;
    counters) has "CPU counters" && { [[ $f != *.java ]] || has "Java"; } ;;
    java) has "Java" ;;
    python3.12) "$python" -c 'import sys; sys.exit(sys.version_info < (3, 12))' ;;
    *) return 0 ;;
  esac
}
# How to start an example: Python ones with $PYTHON, if given.
start() { if [[ $1 == *.py && -n ${PYTHON:-} ]]; then echo "$PYTHON $1"; else echo "$1"; fi; }
skipped=0
skip() { skipped=$((skipped + 1)); printf 'skip  %-22s needs %s\n' "$1" "$2"; }
# name | text that must be in the only finding, or nothing | line | sensor needed
expect=(
  "wasted.c|never used|9|memory"          "fixed.c|"             "all_used.c|"
  "wasted.cpp|never used|7|memory"        "wasted.rs|never used|6|memory"
  "list_ok.c|"                  "text_ok.py|"
  "wasted.js|never used|13|memory"         "fixed.js|"
  "wasted.ts|helper function|13"    "fixed.ts|never used|14|memory"
  "Wasted.java|never used|13|memory"       "Fixed.java|"
  "wasted.py|plain Python|14"       "fixed.py|"
  "calls_bad.py|functools.cache|8|python3.12"  "calls_fixed.py|"
  "repeat_bad.py|same input again|16|python3.12"  "repeat_fixed.py|"
  "branches_bad.c|guessing wrong|8|counters"  "branches_fixed.c|"   "Branches.java|guessing wrong|8|counters"
  "sharing_bad.c|side by side|8|memory"     "sharing_fixed.c|"    "sharing_same_bad.cpp|same value|8|memory"
  "alloc_bad.c|small pieces|12"       "alloc_fixed.c|"      "alloc_bad.rs|small pieces"
  "grid_bad.c|jumps 32000 bytes|10|memory"   "grid_fixed.c|"       "grid_runtime_bad.c|whole row|8|memory"
)
# name | small | big | text that must be in the finding, or nothing | sensor needed
grow=(
  "grow_bad.c|60000|180000|contains"    "grow_bad.rs|40000|120000|contains"
  "grow_bad.js|30000|90000|unique"      "grow_fixed.js|1000000|3000000|"
  "GrowBad.java|40000|120000|GrowBad|counters"    "grow_bad.py|16000|48000|unique"
  "grow_fixed.py|2000000|6000000|"
)
# name | argument | text that must be in the only findings, or nothing | line | options
# PORT is a server that answers after 5 ms. FILE is on a real disk. The
# workers never end, like servers.
port=$((20000 + RANDOM % 20000))
wait=(
  "wait_bad.py|PORT|one after another|7"         "wait_fixed.py|PORT|"
  "wait_async_bad.py|PORT|one after another|9"   "wait_async_fixed.py|PORT|"
  "wait_uvloop_bad.py|PORT|one after another|10"
  "wait_bad.js|PORT|one after another|3"         "wait_fixed.js|PORT|"
  "wait_callback_bad.js|PORT|one after another|6"
  "WaitBad.java|PORT|one after another|7"        "LockBad.java||for a lock|9"
  "wait_bad.c|PORT|one after another|15"         "wait_bad.rs|PORT|one after another|10"
  "save_bad.c|FILE|confirm a save|8"             "save_bad.py|FILE|for the database|12"
  "lock_bad.rs||for a lock|7"
  "process_bad.py||another program to finish 40 times|6"
  "lock_bad.cpp||for a lock|10"                  "process_bad.js||another program|6"
  "wait_stream.py|PORT|rest of an answer|9"    "wait_stream.js|PORT|rest of an answer|5"
  "wait_stream.c|PORT|rest of an answer|17"     "WaitStream.java|PORT|rest of an answer|10"
  "idle_ok.py||"                                 "idle_ok.cpp||"
  "worker_bad.py|PORT|one after another|8|--for 2"   "worker_bad.js|PORT|one after another|4|--for 2"
  "worker_bad.c|PORT|one after another|16|--for 2"
)
for e in "${expect[@]}" "${grow[@]}" "${wait[@]}"; do
  f=${e%%|*}; bin=$out/${f//./_}
  case $f in
    *.c)   gcc -O2 -g -pthread "examples/$f" -o "$bin" & ;;
    *.cpp) g++ -O2 -g -pthread "examples/$f" -o "$bin" & ;;
    *.rs)  rustc -O -g "examples/$f" -o "$bin" & ;;
  esac
done
wait
failed=0
for e in "${expect[@]}"; do
  IFS='|' read -r f want line needs <<< "$e"
  [[ $f == *$1* ]] || continue
  [[ $f == *.java ]] && needs=${needs:-java}
  can "$needs" || { skip "$f" "$needs"; continue; }
  bin=$out/${f//./_}; [ -x "$bin" ] || bin=examples/$f
  # One at a time: running them together would disturb the measurements.
  # shellcheck disable=SC2046
  ./target/release/slowfinder find $(start "$bin") > "$out/report" 2> "$out/errors"
  count=$(grep -c '^SLOW' "$out/report")
  if { [ -z "$want" ] && grep -q '^Found no problem' "$out/report"; } ||
     { [ -n "$want" ] && [ "$count" = 1 ] && grep -q "$want" "$out/report" &&
       { [ -z "$line" ] || grep -q "^  at .*$f:$line\$" "$out/report"; }; }; then
    printf 'ok    %-22s %s\n' "$f" "$(grep -m1 '^  at ' "$out/report" | sed 's/.*examples.//')"
  else
    failed=$((failed + 1))
    printf 'FAIL  %-22s wanted: %s\n' "$f" "${want:-nothing} ${line:+at line $line}"
    sed 's/^/      /' "$out/report" "$out/errors" | grep -v '^ *$' | head -30
  fi
done
for e in "${grow[@]}"; do
  IFS='|' read -r f small big want needs <<< "$e"
  [[ $f == *$1* ]] || continue
  [[ $f == *.java ]] && needs=${needs:-java}
  can "$needs" || { skip "$f" "$needs"; continue; }
  bin=$out/${f//./_}; [ -x "$bin" ] || bin=examples/$f
  ./target/release/slowfinder grow "$(start "$bin") $small" "$(start "$bin") $big" > "$out/report" 2> "$out/errors"
  if { [ -z "$want" ] && grep -q '^Found nothing that grows' "$out/report"; } ||
     { [ -n "$want" ] && grep -q "^GROWS TOO FAST: .*$want" "$out/report" &&
       # 3x the data really is 9x the work in all of these.
       grep -m1 '  why' "$out/report" | sed 's/.*at least \([0-9.]*\)x.*/\1/' | awk '{exit !($1 > 5.2 && $1 < 13)}'; }; then
    printf 'ok    %-22s grow: %s\n' "$f" "$(grep -m1 '  why' "$out/report")"
  else
    failed=$((failed + 1))
    printf 'FAIL  %-22s grow wanted: %s\n' "$f" "${want:-nothing}"
    sed 's/^/      /' "$out/report" "$out/errors" | grep -v '^ *$' | head -30
  fi
done
python3 examples/wait_server.py $port 2> /dev/null & server=$!
trap 'kill $server; rm -rf "$out" target/check.tmp*' EXIT
until (: < /dev/tcp/127.0.0.1/$port) 2> /dev/null; do kill -0 $server || exit 1; done
# Some disks confirm a save at once. Then there is no wait to find.
slow_saves=false
python3 -c '
import os, statistics, sys, time
fd = os.open("target/check.tmp", os.O_WRONLY | os.O_CREAT)
times = []
for _ in range(50):
    t0 = time.perf_counter()
    os.write(fd, b"x")
    os.fsync(fd)
    times.append(time.perf_counter() - t0)
os.close(fd)
# waitlib.c ignores calls shorter than 0.3 ms; use the median so one cold flush does not fool this.
sys.exit(statistics.median(times) < 0.0005)' && slow_saves=true
for e in "${wait[@]}"; do
  IFS='|' read -r f arg want line options <<< "$e"
  [[ $f == *$1* ]] || continue
  if [[ $f == *uvloop* ]] && ! "$python" -c 'import uvloop' 2> /dev/null; then skip "$f" uvloop; continue; fi
  if [[ $f == save_bad.c ]] && ! $slow_saves; then skip "$f" "a disk where saving takes time"; continue; fi
  bin=$out/${f//./_}; [ -x "$bin" ] || bin=examples/$f
  arg=${arg/PORT/$port}; arg=${arg/FILE/target/check.tmp}
  # shellcheck disable=SC2086,SC2046
  ./target/release/slowfinder wait $options $(start "$bin") $arg > "$out/report" 2> "$out/errors"
  if { [ -z "$want" ] && ! grep -q '^WAITING' "$out/report" && grep -q '^--- slowfinder wait' "$out/report"; } ||
     { [ -n "$want" ] && grep -q "why:.*$want" "$out/report" && grep -q "^  at .*$f:$line\$" "$out/report"; }; then
    printf 'ok    %-22s wait: %s\n' "$f" "$(grep -m1 '  why' "$out/report")"
  else
    failed=$((failed + 1))
    printf 'FAIL  %-22s wait wanted: %s\n' "$f" "${want:-nothing} ${line:+at line $line}"
    sed 's/^/      /' "$out/report" "$out/errors" | grep -v '^ *$' | head -40
  fi
done
echo "$failed failed${skipped:+, $skipped skipped}"
exit $((failed > 0))
