// Same work as grow_bad.js, using a Set.
function unique(values) {
  const seen = new Set();
  for (const value of values) {
    if (!seen.has(value)) seen.add(value);
  }
  return [...seen];
}
const n = Number(process.argv[2] ?? 60000);
const values = Array.from({ length: n }, (_, i) => "user" + i);
console.log(unique(values).length);
