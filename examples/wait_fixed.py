# Same work as wait_bad.py, 20 requests at a time.
import sys
from concurrent.futures import ThreadPoolExecutor
from urllib.request import urlopen


def price(item):
    with urlopen(f"http://127.0.0.1:{sys.argv[1]}/{item}") as answer:
        return int(answer.read())


with ThreadPoolExecutor(20) as pool:
    print(sum(pool.map(price, range(100))))
