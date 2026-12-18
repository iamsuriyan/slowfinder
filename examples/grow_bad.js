// Slow algorithm: `includes` searches the whole list for every item.
function unique(values) {
  const seen = [];
  for (const value of values) {
    if (!seen.includes(value)) seen.push(value);
  }
  return seen;
}
const n = Number(process.argv[2] ?? 60000);
const values = Array.from({ length: n }, (_, i) => "user" + i);
console.log(unique(values).length);
