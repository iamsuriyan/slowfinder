# Slow algorithm: `in` searches the whole list for every item.
import sys


def unique(values):
    seen = []
    for value in values:
        if value not in seen:
            seen.append(value)
    return seen


print(len(unique(range(int(sys.argv[1])))))
