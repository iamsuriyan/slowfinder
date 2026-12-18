# Slow: asks for 100 prices, one after another. Needs wait_server.py.
import sys
from urllib.request import urlopen


def price(item):
    with urlopen(f"http://127.0.0.1:{sys.argv[1]}/{item}") as answer:
        return int(answer.read())


print(sum(price(item) for item in range(100)))
