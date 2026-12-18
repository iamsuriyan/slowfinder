# Same work as grow_bad.py, using a set, then sorted.
import sys


def unique(values):
    seen = set()
    for value in values:
        if value not in seen:
            seen.add(value)
    return sorted(seen, key=lambda v: -v)


print(len(unique(range(int(sys.argv[1])))))
