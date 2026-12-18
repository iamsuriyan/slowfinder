<!-- A draft bug report for https://github.com/less/less.js/issues. Not posted. -->

**Title:** Mixin calls take quadratic time: each lookup checks every ruleset in scope

**Version:** less 4.9.1 from npm, Node 24, Linux.

### What happens

Compile time grows with the square of the number of mixins. Twice as many
mixins take four to five times as long:

| Mixins (each used once) | 4.9.1 | With the change below |
|---|---|---|
| 2,000 | 376 ms | 128 ms |
| 4,000 | 1,476 ms | 230 ms |
| 8,000 | 7,470 ms | 414 ms |

### To reproduce

```js
// make.js: node make.js 8000 > big.less
const n = Number(process.argv[2]);
let text = '';
for (let i = 0; i < n; i++) text += `.m${i}() { color: #${(i % 4096).toString(16).padStart(3, '0')}; }\n`;
for (let i = 0; i < n; i++) text += `.c${i} { .m${i}(); }\n`;
process.stdout.write(text);
```

```js
// time.js: node time.js big.less
const less = require('less'), fs = require('fs');
const begin = process.hrtime.bigint();
less.render(fs.readFileSync(process.argv[2], 'utf8'))
  .then(() => console.log(`${Number(process.hrtime.bigint() - begin) / 1e6 | 0} ms`));
```

### Why

`Ruleset.find()` (`lib/less/tree/ruleset.js`, line 518 in the npm package)
loops over `this.rulesets()` and calls `selector.match()` on every selector of
every ruleset. `_lookups` caches by the called selector, so each different
mixin name misses the cache. N mixin calls therefore do about N × N selector
comparisons.

### A possible fix

Index the rulesets of a ruleset by the first element of their selectors
(`mixinElements()[0]`), and in `find()` only check the rulesets whose selectors
start the same way as the called one. Rulesets are compared in their original
order, so the result is the same. The index has to be updated when `eval()`
replaces a rule, and dropped where `_lookups` is reset or rules are spliced in.

A patch against `dist/less-node.cjs` of 4.9.1 is attached (it is not against
the source in `packages/less/src`). I checked it by comparing the CSS output of
the original and the patched version: identical on the file above, and on
1,248 compilations of files from `packages/test-data` (451 of which gave the
same error in both). I have not run the project's own test suite with it.
