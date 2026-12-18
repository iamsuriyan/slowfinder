// Slow: starts another program for every item.
const { execFileSync } = require('node:child_process');

let total = 0;
for (let i = 0; i < 100; i++) {
  total += Number(execFileSync('expr', [String(i), '+', '1']));
}
console.log(total);
