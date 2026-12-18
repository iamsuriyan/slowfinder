# Slow in Python: a plain loop doing number work one value at a time.
class Player:
    __slots__ = ("name", "x", "y", "z", "health")

    def __init__(self, i):
        self.name = "p"
        self.x = self.y = self.z = i + 0.5
        self.health = i % 100


def total_health(players):
    total = 0
    for p in players:
        total += p.health
    return total


players = [Player(i) for i in range(1_000_000)]
total = 0
for _ in range(100):
    total += total_health(players)
print(total)
