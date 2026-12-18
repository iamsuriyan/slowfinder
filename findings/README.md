# Problems found in open-source projects

Nothing here has been sent to the projects. Inputs other than Checkstyle's were
generated (for example, 6,000 similar CSS rules), so they show how the program
scales, not what a typical file gains. Times are medians on a Ryzen 7 7435HS.

| Project | Cause | Before | After | |
|---|---|---|---|---|
| Less 4.9.1 | Every mixin call checks every ruleset in the file | 9256 ms | 727 ms | 12.7x faster |
| Handlebars 4.7.10 | Every block is compared with all earlier blocks | 5649 ms | 1525 ms | 3.7x faster |
| cppcheck 402a66e | The whole file is read again for every class member | 3452 ms | 2039 ms | 1.7x faster |
| CoffeeScript 2.7.1 | Variable names are looked up in a plain list | 5279 ms | 3655 ms | not proven: timings overlap, but about 40% fewer CPU instructions |
| Checkstyle 14.5.0 | See below | | | 1.2x to 1.4x faster |
| docutils 0.23.1 | Every bullet list and link target copies the rest of the document | | | no fix written |

How the output was compared with the original:

- Less: 1,248 comparisons on its own test files, all the same (451 were the same error).
- Handlebars: 55,350 comparisons on templates from its tests and random ones, all the same.
- CoffeeScript: 3,434 comparisons on its own source and tests, all the same.
- cppcheck: 147 files with 2,196 unused-member warnings, all the same. Its 5,462 tests pass.

The Less, Handlebars and CoffeeScript patches change the built files in the npm
packages, not the projects' source. Their own test suites have not been run.

## Checkstyle 14.5.0: slow comment filter

`SuppressWithPlainTextCommentFilter` keeps one entry per matching comment line.
The built-in Google style uses `onCommentFormat="."`, which matches every
non-empty line, so each violation is checked against every earlier line of the
file with a regular expression.

The patch searches from the last line back, stops at the first match, and skips
a check pattern once it has failed for that violation.

Whole program, 7 runs each, on a Ryzen 7 7435HS:

| Input | Before | After | |
|---|---|---|---|
| Checkstyle's `src/main/java` | 9218 ms | 7686 ms | 1.20x faster |
| Checkstyle's `src/test/java` | 9499 ms | 6725 ms | 1.41x faster |

The output was identical on both (90,388 lines), and the filter's own 26 tests
pass. The full Checkstyle test suite has not been run, and the patch has not
been sent to the project.
