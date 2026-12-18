# Slow, and never ends, like a server: for each order it asks for 5 prices,
# one after another. Needs wait_server.py. Check it with: wait --for 3
import sys
from urllib.request import urlopen


def price(item):
    with urlopen(f"http://127.0.0.1:{sys.argv[1]}/{item}") as answer:
        return int(answer.read())


order = 0
while True:
    order += 1
    total = sum(price(item) for item in range(5))
