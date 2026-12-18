# Fast: each name is normalized once, then remembered.
import functools
import re

PUNCTUATION = re.compile(r"[^a-z0-9 ]+")


@functools.cache
def normalize(name):
    return PUNCTUATION.sub(" ", name.lower()).strip()


KNOWN = ["quantity", "qty", "unit price", "amount", "description", "net weight"]
columns = ["Qty.", "Unit Price", "Amount (EUR)", "Description", "Net Weight", "HS Code"]
rows = [[f"item {i}", i % 7, i * 1.5] for i in range(150_000)]

matched = 0
for row in rows:
    for column in columns:
        if any(normalize(column) == normalize(known) for known in KNOWN[:2]):
            matched += 1
print(matched)
