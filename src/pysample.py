# Runs a Python script and records which line the CPU time goes to.
import opcode
import os
import runpy
import signal
import sys
import time

out, script = sys.argv[1], sys.argv[2]
INTERVAL = 0.002
HIDDEN = (__file__, runpy.run_path.__code__.co_filename)
lines = {}
paths = {}
users = {}  # for library code: the lines of the program's own code that led there
LIBRARY = (os.path.dirname(os.__file__) + os.sep, "<")
last = time.process_time()
RESUME = bytes([opcode.opmap["RESUME"]]) if "RESUME" in opcode.opmap else None


def just_started(frame):
    """Has not run any of its own code yet."""
    code = frame.f_code
    if RESUME is None or code.co_name == "<module>":
        return False
    return frame.f_lasti <= code.co_code[::2].find(RESUME) * 2


def is_own(path):
    return path not in HIDDEN and not path.startswith(LIBRARY) and "site-packages" not in path


def sample(signum, frame):
    global last
    now = time.process_time()
    spent, last = now - last, now
    # Signals wait while C code runs, so a long gap means the time went to a
    # library call on this line, not to Python itself.
    kind = 1 if spent > INTERVAL * 4 else 0
    # A signal can arrive while this function runs: charge the real caller.
    while frame is not None and frame.f_code is sample.__code__:
        frame = frame.f_back
    # Library code that calls back into Python delivers its late signal there.
    while kind and frame is not None and frame.f_back is not None and just_started(frame):
        frame = frame.f_back
    if frame is not None:
        code = frame.f_code
        key = (code.co_filename, frame.f_lineno or 0, code.co_name)
        lines.setdefault(key, [0.0, 0.0])[kind] += spent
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


sys.argv = sys.argv[2:]
sys.path[0] = os.path.dirname(os.path.abspath(script))
owner = os.getpid()
signal.signal(signal.SIGPROF, sample)
signal.setitimer(signal.ITIMER_PROF, INTERVAL, INTERVAL)
last = time.process_time()
try:
    runpy.run_path(script, run_name="__main__")
finally:
    signal.setitimer(signal.ITIMER_PROF, 0)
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
        with open(out, "w", encoding="utf-8") as f:
            for row in rows:
                f.write("\t".join(str(c).replace("\t", " ") for c in row) + "\n")
