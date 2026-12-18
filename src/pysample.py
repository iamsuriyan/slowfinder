# Runs a Python script and records which line the CPU time goes to.
import opcode
import os
import runpy
import signal
import sys
import time
import weakref
from _thread import get_ident

out, script = sys.argv[1], sys.argv[2]
INTERVAL = 0.002
HIDDEN = (__file__, runpy.run_path.__code__.co_filename)
lines = {}
paths = {}
users = {}  # for library code: the lines of the program's own code that led there
LIBRARY = (os.path.dirname(os.__file__) + os.sep, "<")
last = time.process_time()
RESUME = bytes([opcode.opmap["RESUME"]]) if "RESUME" in opcode.opmap else None

# For the busiest functions: how often they run, and whether they keep getting
# the same input. Python 3.12 and later only. Functions are known by id(code):
# hashing a code object reads all of its code, every time.
MONITOR = getattr(sys, "monitoring", None)
codes = {}  # id -> code, which also keeps it alive so that its id stays unique
own_time = {}  # id -> time on its own lines, including the C calls made there
own_total = 0.0
inclusive = {}  # id -> time including everything it called
code_lines = {}  # id -> {line: time}
code_users = {}  # id of library code -> {the program's own line that led there: time}
busy = False  # a sample is being taken
COUNT_TOOL, REPEAT_TOOL = 3, 4
# Calls are counted in bursts spread over the run, because their cost can change
# from one part of the run to the next. In seconds of CPU time:
BURST, BETWEEN_BURSTS = 0.2, 0.8
MAX_COUNTED = 8
counts = {}  # id -> calls while counting
bursts = {}  # id -> [burst started, next burst, own time while counting]
counting = set()  # ids being counted right now
last_pick = 0.0
counting_cost = 0.0  # what counting adds to each call
MAX_CHECKED = 1000  # calls looked at per function for repeated inputs
checks = {}  # id -> Check
pending = {}  # id(frame) -> (id of its code, its input, is a repeat)
SKIP = 0x20 | 0x80 | 0x100 | 0x200  # generators and coroutines
MAIN = get_ident()


class Check:
    __slots__ = ("calls", "checked", "answers", "repeats", "same", "different", "nothing", "callers")

    def __init__(self):
        self.calls = self.checked = self.repeats = self.same = self.different = self.nothing = 0
        self.answers = {}
        self.callers = {}


SHORT = (str, bytes)
PLAIN = {int, float, bool, complex, type(None)}
UNKNOWN = object()


def fingerprint(value, depth=0):
    """Something that is equal for equal inputs, or None if that can't be
    known without running the program's own code."""
    kind = type(value)
    if kind in PLAIN:
        return (kind, value)
    if kind in SHORT:
        # Long text is not kept, so that memory doesn't grow.
        return (kind, value) if len(value) <= 256 else (kind, len(value), hash(value))
    if kind is tuple and depth < 3 and len(value) <= 64:
        parts = tuple(fingerprint(v, depth + 1) for v in value)
        return None if None in parts else (kind, parts)
    if kind.__hash__ is object.__hash__ and kind.__eq__ is object.__eq__:
        try:
            # The same object, not just one that happens to reuse its address.
            return ("same object", weakref.ref(value))
        except TypeError:
            return None
    return None


def checkable(code):
    return not code.co_flags & SKIP and not code.co_name.startswith("<") and is_own(code.co_filename)


def started(code, offset):
    number = id(code)
    check = checks.get(number)
    if check is None:
        if not checkable(code):
            return MONITOR.DISABLE
        check = checks[number] = Check()
        codes[number] = code
    if check.calls >= MAX_CHECKED:
        return MONITOR.DISABLE
    if get_ident() != MAIN:
        return None
    check.calls += 1
    frame = sys._getframe(1)
    names = code.co_varnames[: code.co_argcount + code.co_kwonlyargcount + bool(code.co_flags & 4) + bool(code.co_flags & 8)]
    if not names:
        return None
    found = frame.f_locals
    key = tuple(fingerprint(found.get(n, UNKNOWN)) for n in names)
    if None in key:
        return None
    check.checked += 1
    repeat = key in check.answers
    if repeat:
        check.repeats += 1
        caller = frame.f_back
        if caller is not None:
            place = f"{caller.f_code.co_filename}:{caller.f_lineno}"
            check.callers[place] = check.callers.get(place, 0) + 1
    else:
        check.answers[key] = UNKNOWN
    pending[id(frame)] = (number, key, repeat)
    return None


def returned(code, offset, value):
    number = id(code)
    entry = pending.pop(id(sys._getframe(1)), None)
    if entry is None or entry[0] != number:
        check = checks.get(number)
        return MONITOR.DISABLE if check is None or check.calls >= MAX_CHECKED else None
    check, key, repeat = checks[number], entry[1], entry[2]
    answer = fingerprint(value)
    if answer is not None and answer[0] == "same object":
        answer = None  # a new object each time can still hold the same answer
    if not repeat:
        check.answers[key] = answer
    elif value is None:
        check.nothing += 1  # it runs for what it does, not for an answer
    elif answer is not None and check.answers[key] == answer:
        check.same += 1
    elif answer is not None and check.answers[key] not in (None, UNKNOWN):
        check.different += 1
    return None


def unwound(code, offset, error):
    pending.pop(id(sys._getframe(1)), None)


def counted(code, offset):
    counts[id(code)] += 1


def probe():
    pass


def measure_counting():
    """How much counting adds to a call, so that it can be taken off again."""
    global counting_cost
    code, calls, best = probe.__code__, 20000, []
    counts[id(code)] = 0
    for events in (0, MONITOR.events.PY_START) * 3:
        MONITOR.set_local_events(COUNT_TOOL, code, events)
        begin = time.perf_counter()
        for _ in range(calls):
            probe()
        best.append(time.perf_counter() - begin)
    MONITOR.set_local_events(COUNT_TOOL, code, 0)
    del counts[id(code)]
    counting_cost = max(0.0, (min(best[1::2]) - min(best[0::2])) / calls)


def start_watching():
    """Returns the tools in use, so they can be released."""
    if MONITOR is None:
        return ()
    used = []
    if MONITOR.get_tool(REPEAT_TOOL) is None:
        MONITOR.use_tool_id(REPEAT_TOOL, "slowfinder")
        E = MONITOR.events
        MONITOR.register_callback(REPEAT_TOOL, E.PY_START, started)
        MONITOR.register_callback(REPEAT_TOOL, E.PY_RETURN, returned)
        MONITOR.register_callback(REPEAT_TOOL, E.PY_UNWIND, unwound)
        MONITOR.set_events(REPEAT_TOOL, E.PY_START | E.PY_RETURN | E.PY_UNWIND)
        used.append(REPEAT_TOOL)
    if MONITOR.get_tool(COUNT_TOOL) is None:
        MONITOR.use_tool_id(COUNT_TOOL, "slowfinder")
        MONITOR.register_callback(COUNT_TOOL, MONITOR.events.PY_START, counted)
        used.append(COUNT_TOOL)
        measure_counting()
    return used


def pick_busiest(now):
    """Picks the functions that take much of the time, and starts counting the
    calls of those whose next burst is due."""
    global last_pick
    last_pick = now
    busiest = sorted(own_time.items(), key=lambda item: item[1], reverse=True)[:5]
    for number, spent in busiest:
        if len(bursts) >= MAX_COUNTED or spent < 0.05 * own_total:
            break
        code = codes[number]
        if number not in bursts and not code.co_flags & SKIP and not code.co_name.startswith("<"):
            if code.co_filename not in HIDDEN:
                counts[number] = 0
                bursts[number] = [now, now, 0.0]
    for number, burst in bursts.items():
        if number not in counting and now >= burst[1]:
            burst[0], burst[1] = now, now + BURST + BETWEEN_BURSTS
            counting.add(number)
            MONITOR.set_local_events(COUNT_TOOL, codes[number], MONITOR.events.PY_START)


OURS = {id(f.__code__) for f in (started, returned, unwound, counted)}
SAMPLER = set()  # filled in below


def just_started(frame):
    """Has not run any of its own code yet."""
    code = frame.f_code
    if RESUME is None or code.co_name == "<module>":
        return False
    return frame.f_lasti <= code.co_code[::2].find(RESUME) * 2


def is_own(path):
    return path not in HIDDEN and not path.startswith(LIBRARY) and "site-packages" not in path


def sample(signum, frame):
    # Taking a sample can take longer than the time between samples, in deep
    # call stacks: then skip one, and its time goes to the next.
    global busy
    if busy:
        return
    busy = True
    try:
        take_sample(frame)
    finally:
        busy = False


def take_sample(frame):  # noqa: C901
    global last, own_total
    now = time.process_time()
    spent, last = now - last, now
    # Signals wait while C code runs, so a long gap means the time went to a
    # library call on this line, not to Python itself.
    kind = 1 if spent > INTERVAL * 4 else 0
    # A signal can arrive while this function runs: charge the real caller.
    while frame is not None and id(frame.f_code) in SAMPLER:
        frame = frame.f_back
    # Counting runs as the function starts: the time is the function's.
    while frame is not None and id(frame.f_code) in OURS:
        frame = frame.f_back
    # Library code that calls back into Python delivers its late signal there.
    while kind and frame is not None and frame.f_back is not None and just_started(frame):
        frame = frame.f_back
    if frame is not None:
        code = frame.f_code
        key = (code.co_filename, frame.f_lineno or 0, code.co_name)
        lines.setdefault(key, [0.0, 0.0])[kind] += spent
        number = id(code)
        if number not in codes:
            codes[number] = code
        own_time[number] = own_time.get(number, 0.0) + spent
        own_total += spent
        found = code_lines.setdefault(number, {})
        found[key[1]] = found.get(key[1], 0.0) + spent
        if number in counting:
            bursts[number][2] += spent
        for counted in counting:
            if now - bursts[counted][0] >= BURST:
                MONITOR.set_local_events(COUNT_TOOL, codes[counted], 0)
                counting.discard(counted)
                break
        seen, outer, depth = set(), frame, 0
        while outer is not None and depth < 200:
            outer_number = id(outer.f_code)
            if outer_number not in seen:
                seen.add(outer_number)
                inclusive[outer_number] = inclusive.get(outer_number, 0.0) + spent
                if outer_number not in codes:
                    codes[outer_number] = outer.f_code
            outer, depth = outer.f_back, depth + 1
        if COUNT_TOOL in watching and now - last_pick >= 0.25 and own_total >= 0.25:
            pick_busiest(now)
        callers, caller = [], frame.f_back
        while caller is not None and len(callers) < 3:
            c = caller.f_code
            if c is not code and c.co_filename not in HIDDEN:
                callers.append((c.co_filename, caller.f_lineno or 0, c.co_name))
            caller = caller.f_back
        path = (code.co_filename, code.co_name, *callers)
        paths[path] = paths.get(path, 0.0) + spent
        user, depth = frame, 0
        while user is not None and depth < 100 and not is_own(user.f_code.co_filename):
            user, depth = user.f_back, depth + 1
        if depth and depth < 100 and user is not None:
            place = f"{user.f_code.co_filename}:{user.f_lineno}"
            found = users.setdefault(key, {})
            found[place] = found.get(place, 0.0) + spent
            found = code_users.setdefault(number, {})
            found[place] = found.get(place, 0.0) + spent


SAMPLER.update({id(sample.__code__), id(take_sample.__code__)})
sys.argv = sys.argv[2:]
sys.path[0] = os.path.dirname(os.path.abspath(script))
owner = os.getpid()
watching = start_watching()
signal.signal(signal.SIGPROF, sample)
signal.setitimer(signal.ITIMER_PROF, INTERVAL, INTERVAL)
last = time.process_time()
try:
    runpy.run_path(script, run_name="__main__")
finally:
    signal.setitimer(signal.ITIMER_PROF, 0)
    for tool in watching:
        MONITOR.set_events(tool, 0)
        for number in bursts:
            MONITOR.set_local_events(tool, codes[number], 0)
        MONITOR.free_tool_id(tool)
    if os.getpid() == owner:
        import ast

        def loops(path):
            """Maps each line to its innermost loop and what that loop adds up."""
            found = {}
            try:
                with open(path, encoding="utf-8") as f:
                    tree = ast.parse(f.read())
            except (OSError, SyntaxError, ValueError):
                return found
            # Comprehensions are left out: they often just build objects, and
            # there is no better form to suggest.
            for node in ast.walk(tree):  # outer loops first, so inner ones win
                if isinstance(node, (ast.For, ast.While)):
                    for n in range(node.lineno, node.end_lineno + 1):
                        found[n] = (node.lineno, summed_field(node)) if is_number_work(node) else (0, None)
            return found

        def is_number_work(node):
            """Does arithmetic, and calls nothing but simple number functions."""
            simple = {"abs", "enumerate", "float", "int", "len", "max", "min", "range", "round", "zip"}
            parts = list(ast.walk(node))
            calls = (n.func for n in parts if isinstance(n, ast.Call))
            math = any(isinstance(n, (ast.BinOp, ast.AugAssign)) for n in parts)
            return math and all(isinstance(f, ast.Name) and f.id in simple for f in calls)

        def summed_field(node):
            """`health` for: for p in players: total += p.health"""
            if not (isinstance(node, ast.For) and isinstance(node.target, ast.Name) and len(node.body) == 1):
                return None
            add = node.body[0]
            if not (isinstance(add, ast.AugAssign) and isinstance(add.op, ast.Add)):
                return None
            v = add.value
            if isinstance(v, ast.Attribute) and isinstance(v.value, ast.Name) and v.value.id == node.target.id:
                return v.attr
            return None

        cache, rows = {}, []
        for (path, line, name), (python, library) in lines.items():
            if path not in cache:
                cache[path] = loops(path)
            loop, field = cache[path].get(line, (0, None))
            rows.append([path, line, name, python, library, loop, field or ""])
            found = users.get((path, line, name), {})
            rows[-1].append(max(found, key=found.get) if found else "")
        with open(out + ".paths", "w", encoding="utf-8") as f:
            for (path, name, *callers), spent in paths.items():
                row = [spent, path, name] + [c for caller in callers for c in caller]
                f.write("\t".join(str(c).replace("\t", " ") for c in row) + "\n")
        def most(found):
            return max(found, key=found.get) if found else ""

        if MONITOR is None:
            with open(out + ".old", "w", encoding="utf-8") as f:
                f.write("%d.%d" % sys.version_info[:2])
        with open(out + ".calls", "w", encoding="utf-8") as f:
            for number in set(bursts) | {n for n, check in checks.items() if check.repeats}:
                code = codes[number]
                spent, check = own_time.get(number, 0.0), checks.get(number) or Check()
                counted_calls, window = counts.get(number, 0), bursts.get(number, [0.0, 0.0, 0.0])
                # Each call's cost, measured while counting, gives the total.
                each = window[2] / counted_calls - counting_cost if counted_calls else 0
                each = max(each, window[2] / counted_calls / 2) if counted_calls else 0
                calls = spent / each if counted_calls and window[2] >= INTERVAL * 3 else 0
                each = each if calls else 0
                row = [code.co_filename, code.co_firstlineno, code.co_name, spent, inclusive.get(number, 0.0),
                       round(calls), each, check.checked, check.repeats, check.same, check.different, check.nothing,
                       most(check.callers), most(code_lines.get(number, {})) or code.co_firstlineno,
                       int(is_own(code.co_filename)), most(code_users.get(number, {}))]
                f.write("\t".join(str(c).replace("\t", " ") for c in row) + "\n")
        with open(out, "w", encoding="utf-8") as f:
            for row in rows:
                f.write("\t".join(str(c).replace("\t", " ") for c in row) + "\n")
