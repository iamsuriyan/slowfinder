# Same work as wasted.py, with health in its own list and added up by sum().
class Player:
    __slots__ = ("name", "x", "y", "z", "health")

    def __init__(self, i):
        self.name = "p"
        self.x = self.y = self.z = i + 0.5
        self.health = i % 100


def total_health(health):
    return sum(health)


players = [Player(i) for i in range(1_000_000)]
health = [p.health for p in players]
total = 0
for _ in range(100):
    total += total_health(health)
print(total)
