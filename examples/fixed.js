// Same work as wasted.js, with health in its own typed array.
class Player {
  constructor(i) {
    this.x = i + 0.5; this.y = i + 0.5; this.z = i + 0.5;
    this.id = i; this.team = i % 2; this.level = i % 50;
  }
}

function totalHealth(health) {
  let sum = 0;
  for (let i = 0; i < health.length; i++) {
    sum += health[i];
  }
  return sum;
}

const players = [];
const health = new Int32Array(2_000_000);
for (let i = 0; i < 2_000_000; i++) { players.push(new Player(i)); health[i] = i % 100; }
let total = 0;
for (let k = 0; k < 150; k++) total += totalHealth(health);
console.log(total);
