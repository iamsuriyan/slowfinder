# The main thread computes while four workers wait for something to do. That is
# normal, so nothing must be reported.
import queue
import threading

jobs = queue.Queue()


def work():
    while jobs.get() is not None:
        pass


workers = [threading.Thread(target=work) for _ in range(4)]
for w in workers:
    w.start()
total = 0
for i in range(8000000):
    total += i % 7
for w in workers:
    jobs.put(None)
for w in workers:
    w.join()
print(total)
