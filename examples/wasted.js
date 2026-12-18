// Bad layout: 2 million objects, but the hot loop only reads `health`.
class Player {
  constructor(i) {
    this.x = i + 0.5; this.y = i + 0.5; this.z = i + 0.5;
    this.id = i; this.team = i % 2; this.level = i % 50;
    this.health = i % 100;
  }
}

function totalHealth(players) {
  let sum = 0;
  for (let i = 0; i < players.length; i++) {
    sum += players[i].health;
  }
  return sum;
}

const players = [];
for (let i = 0; i < 2_000_000; i++) players.push(new Player(i));
let total = 0;
for (let k = 0; k < 150; k++) total += totalHealth(players);
console.log(total);
