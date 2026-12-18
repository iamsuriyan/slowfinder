# Runs a Python script and records every call that waits, with its exact time.
import os
import runpy
import sys
import threading
import time
import weakref

out, script = sys.argv[1], sys.argv[2]
if sys.version_info < (3, 12):
    sys.exit("slowfinder wait needs Python 3.12 or newer.")

MIN_WAIT = 0.0003
MAX_ROWS = 200_000
# Calls that often wait, so they are always timed. Others are no longer timed
# once they have been quick 50 times, which keeps the program at full speed.
ALWAYS = {
    "recv", "recv_into", "recvfrom", "recvmsg", "read", "readinto", "send", "sendall", "write", "connect",
    "connect_ex", "accept", "_accept", "do_handshake", "acquire", "__enter__", "poll", "select", "sleep",
    "execute", "executemany", "commit", "fsync", "fdatasync", "waitpid", "wait4", "wait", "getaddrinfo",
}
SENDING = {"send", "sendall", "sendmsg", "sendto", "write", "connect", "connect_ex", "do_handshake"}
# Calls to these are never waits themselves. What they call inside can be.
PYTHON = (type(lambda: 0), type)
asked = set()  # connections with a question that has not been answered yet
monitoring, clock, cpu, ident = sys.monitoring, time.perf_counter, time.thread_time, threading.get_ident
library = tuple({os.path.dirname(os.__file__) + os.sep, sys.prefix + os.sep + "lib", "<"})
METHOD = type(threading.Event().wait)
quick, started, rows, pending, programs = {}, {}, [], {}, {}
origin, main = clock(), ident()


def is_own(path):
    return path != __file__ and not path.startswith(library) and "site-packages" not in path


def own_frames(frame):
    found, installed = [], []
    while frame is not None and len(found) < 4:
        path = frame.f_code.co_filename
        if is_own(path):
            found.append((path, frame.f_lineno or 0, frame.f_code.co_name))
        elif "site-packages" in path:
            installed.append((path, frame.f_lineno or 0, frame.f_code.co_name))
        frame = frame.f_back
    # The program can be an installed package itself, started by a short script.
    return found if len(found) > 1 or not installed else installed[:4]


def program_of(frame):
    """The subprocess.Popen object that this wait is about."""
    while frame is not None and os.path.basename(frame.f_code.co_filename) in ("subprocess.py", "selectors.py"):
        owner = frame.f_locals.get("self")
        if type(owner).__module__ == "subprocess":
            return owner
        frame = frame.f_back
    return None


def peer(target):
    try:
        host, port = target.getpeername()[:2]
        return f"{host}:{port}"
    except Exception:
        return ""


def kind_of(target, name, caller):
    """What a call waits for, from its name and the object it belongs to."""
    owner = type(target).__module__
    file = os.path.basename(caller)
    if name == "sleep":
        return "sleep"
    if name in ("close", "shutdown"):
        return "idle"  # only waits for its turn to run Python code
    if name in ("fsync", "fdatasync"):
        return "save"
    if file == "subprocess.py" or name in ("waitpid", "wait4"):
        return "process"
    if "sqlite3" in owner:
        return "database"
    if owner in ("_thread",) or "lock" in type(target).__name__.lower():
        return "lock" if is_own(caller) else "threads"
    if owner in ("socket", "_socket", "_ssl") or name in ("getaddrinfo", "do_handshake"):
        if "accept" in name:
            return "incoming"
        # The rest is quick, and only waits for its turn to run Python code.
        return "network" if name in ALWAYS else "idle"
    if name in ("poll", "select") or owner == "select":
        return "events"
    if target is sys.stdin.buffer or name == "input":
        return "input"
    if owner == "_io":
        return "disk"
    return "other"


def on_call(code, offset, function, arg):
    key = (code, offset)
    n = quick.get(key, 0)
    if n > 50:
        return monitoring.DISABLE
    if isinstance(function, PYTHON) or type(function) is METHOD and isinstance(function.__func__, PYTHON[0]):
        quick[key] = n + 1
        return
    started[ident()] = (key, function, clock(), cpu())


def on_return(code, offset, function, arg):
    start = started.pop(ident(), None)
    if start is None or start[0] != (code, offset):
        return
    now = clock()
    waited = now - start[2] - (cpu() - start[3])
    name = getattr(function, "__name__", "")
    # For a method, Python passes the object separately.
    target = getattr(function, "__self__", None)
    if target is None or isinstance(target, type(sys)):
        target = None if arg is monitoring.MISSING else arg
    special = name in ALWAYS and type(target).__module__ != "builtins"
    if special and name in SENDING:
        asked.add(id(target))
    if waited < MIN_WAIT:
        if not special:
            quick[start[0]] = quick.get(start[0], 0) + 1
        return
    if len(rows) >= MAX_ROWS:
        return
    kind = kind_of(target, name, code.co_filename)
    if kind == "network" and name not in SENDING and name != "getaddrinfo":
        if id(target) not in asked:
            kind = "stream"
        asked.discard(id(target))
    if kind == "events" and "asyncio" in sys.modules and os.path.basename(code.co_filename) == "selectors.py":
        if waiting_tasks(now - waited, now):
            return
    frames = own_frames(sys._getframe(1))
    # Starting a program, reading its output and waiting for its end is one wait.
    program = program_of(sys._getframe(1)) if kind in ("process", "events") else None
    if program is not None:
        kind = "process"
        known, row = programs.get(id(program), (None, None))
        if known is not None and known() is program and row[5] == frames:
            row[1] = now
            return
    detail = peer(target) if kind in ("network", "stream") else getattr(function, "__qualname__", name)
    rows.append([now - waited, now, "main" if ident() == main else "", kind, detail, frames])
    if program is not None:
        programs[id(program)] = (weakref.ref(program), rows[-1])


def waiting_tasks(start, end):
    """The event loop is idle, so charge the line where each task is waiting."""
    import asyncio

    loop = asyncio._get_running_loop()
    if loop is None:
        return False
    for task in list(asyncio.all_tasks(loop))[:1000]:
        step, own, inner = task.get_coro(), [], []
        place = None
        while step is not None:
            frame = getattr(step, "cr_frame", None) or getattr(step, "gi_frame", None) or getattr(step, "ag_frame", None)
            if frame is not None and is_own(frame.f_code.co_filename):
                own.insert(0, (frame.f_code.co_filename, frame.f_lineno or 0, frame.f_code.co_name))
                place, inner = step, []
            elif frame is not None:
                inner.append((os.path.basename(frame.f_code.co_filename), frame.f_code.co_name))
            below = getattr(step, "cr_await", None) or getattr(step, "gi_yieldfrom", None) or getattr(step, "ag_await", None)
            if step is place:
                awaited = below
            step = below
        if place is None:
            continue
        # The same awaited object means the same wait is still going on. It is
        # kept here, so Python can't give its id to a new object.
        before = pending.get(id(place))
        if before and before[0] is awaited and before[1] is place:
            before[2][1] = end
            continue
        row = [start, end, "task", task_kind(inner, awaited), "", own[:4]]
        pending[id(place)] = (awaited, place, row)
        rows.append(row)
    return True


def task_kind(inner, awaited):
    files, names = {f for f, _ in inner}, {n for _, n in inner}
    if ("tasks.py", "sleep") in inner:
        return "sleep"
    if "locks.py" in files:
        return "lock" if "acquire" in names else "threads"
    if "subprocess.py" in files or "wait" in names and "base_subprocess.py" in files:
        return "process"
    # Waiting for other tasks, whose own lines are recorded too.
    if not inner and isinstance(awaited, object) and type(awaited).__name__ in ("Task", "_GatheringFuture", "FutureIter"):
        return "threads"
    if files & {"queues.py", "taskgroups.py", "futures.py", "runners.py"} or "gather" in names or ("tasks.py", "wait_for") in inner and len(inner) == 1:
        return "threads"
    if files & {"streams.py", "selector_events.py", "base_events.py", "sslproto.py", "connector.py", "client_proto.py"}:
        return "network"
    return "other" if inner else "threads"


def save():
    with open(out, "w", encoding="utf-8") as f:
        for start, end, thread, kind, detail, frames in rows:
            row = [start - origin, end - origin, thread, kind, detail] + [c for frame in frames for c in frame]
            f.write("\t".join(str(c).replace("\t", " ").replace("\n", " ") for c in row) + "\n")


sys.argv = sys.argv[2:]
sys.path[0] = os.path.dirname(os.path.abspath(script))
owner = os.getpid()
TOOL, E = 2, monitoring.events
monitoring.use_tool_id(TOOL, "slowfinder")
monitoring.register_callback(TOOL, E.CALL, on_call)
monitoring.register_callback(TOOL, E.C_RETURN, on_return)
monitoring.register_callback(TOOL, E.C_RAISE, on_return)
monitoring.set_events(TOOL, E.CALL | E.C_RETURN | E.C_RAISE)
try:
    runpy.run_path(script, run_name="__main__")
finally:
    monitoring.set_events(TOOL, 0)
    if os.getpid() == owner:
        save()
