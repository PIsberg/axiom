# Axiom: measured latencies

Every number here was measured, not projected. Where a measurement contradicts a
claim made elsewhere in this repository, the measurement is what to believe.

**When and where.** Measured 2026-12-24 on one Windows machine, release build,
warm filesystem cache, with other programs keeping the machine about two thirds
busy. Two rows are older and say when they were taken. The figures of
2026-08-25 that stood here came from the same Java tree at a quarter of its size
and from a server that did not look whether its answers still held; they are
superseded, and the two sets are not comparable.

The blast-radius selection was measured again on 2026-12-28, after the parsers had been
rewritten, on newer commits of both trees. Its table names their size. Text search was measured again
on 2026-12-30, since it reads every text file now. The other latencies are still those of
2026-12-24. The index of Tree A is smaller since: 42 MB on
2026-12-27, where it was 214 MB.

**What was measured against.**

* **Tree A**, `async-test-lib`: 3,314 source files, 35,452 indexed symbols, of
  which 10,312 are tests.
* **Tree B**, this repository: 115 source files, 1,274 indexed symbols, of which
  484 are tests.

![Nine measured axiom operations on a log scale, from 9.5 ms for a thousand CRDT operations to a 5 s index scan, with the unbuilt microVM tier called out](images/axiom_speed_comparison.svg)

The figure charts the table below and nothing else. It is an SVG rather than a
PNG so that it is its own source: the numbers in it are diffable, and a figure
that disagrees with the table shows up in review. The PNG it replaces charted
five stages of an agent loop against Git plus CI, two of which were design rather
than code, and its source was never in the repository, so it could not be
corrected without redrawing it from nothing (#68).

One of those two stages has since been built. Reuse of compiled artifacts on an
identical source hash is the artifact cache, measured 2026-09-01 and charted here
as the two evaluation bars. The other, a microVM sandbox tier, is still not
built, and the figure says so rather than leaving it to a paragraph beside it.

## The numbers

Tree A unless noted.

| Operation | Measured | Notes |
|---|---|---|
| Index the tree (`axiom scan`) | 3.7 s, 4.9 s, 6.3 s | Produces a 214 MB index. Paid once: a running server follows later edits by itself. Tree B: 77 to 236 ms. |
| A server's first answer | 2.6 s, 2.8 s, 5.1 s | Loading that index and rebuilding the trigram index. Once per session. Three runs, same machine, same tree; the spread is real. Tree B: 40 ms. |
| `axiom_search_regex`, warm | 171 to 192 ms median | Taken 2026-12-30 on a newer commit of Tree A: 5,064 text files, 3,415 of them source. Per call, in a running server, over MCP, the median of two runs. 119 to 127 ms when source alone has enough matches, 192 to 199 ms when all the other files are read as well and nothing is found. Tree B: 9 ms. |
| `axiom_query_symbol`, warm | 165 to 203 ms median | Per call. It also reads the symbol's file. Tree B: 10 ms. |
| `axiom_get_blast_radius`, warm | 331 to 452 ms median | Per call. One in ten takes 2.6 to 3.3 s or more. Tree B: 8 ms. |
| The first call after an edit | 2.9 to 6.5 s | The changed file is read again and the graph worked out anew. On a TypeScript tree of 669 files: 0.2 to 0.5 s. |
| `axiom_affected_tests`, after an edit | 8.9 s median, 17.4 s on a busy machine | Taken 2027-01-02 on a newer commit of Tree A with 12,044 tests, 7 and 8 edits with the version before asked in turn: 9.9 and 20.6 s. The tree is read twice in that, once for the server's own index, which can have come with a clone. A Java project of 1,019 tests: about 1 s. |
| `axiom quick`, after an edit of one line | 9.2 s median, 6.9 to 22.9 s | Taken 2027-01-02 on a newer commit of Tree A: five files, and after each the 64 tests of `LockOrder*`, which passed in both. `mvn test` for the same tests took a median of 113.7 s, 78.4 to 232.4 s, on the same busy machine. A second edit of the file took 8.7 s. The first call, which runs the build, took 131.9 s. |
| `git grep --no-index -n` over the same tree | 1.05 s median | For comparison with search, taken 2026-12-30: eight words, 12 times each, in random order with axiom. Plain `git grep -n`, which reads what git tracks, took 0.36 s in the other run, 8 times each. On 2026-12-24 `ripgrep` took 1.27 s, and GNU `grep -rn` from Git for Windows 3.0 to 4.7 s, 2.5 s of it in system calls. |
| Evaluate a Rust snippet (`axiom bench`, 20 iterations) | median 220 ms, 125 ms with the artifact cache | Taken 2026-09-01; 1,084 and 159 ms on the busy machine of 2026-12-24. `rustc` dominates. With the cache on, every iteration after the first reuses the compiled binary and still runs it. |
| `axiom swarm --agents 10 --ops 50` | 9.5 ms for 1,000 operations | Taken 2026-08-25; 24 to 39 ms on the busy machine of 2026-12-24. Zero merge conflicts, replicas converged. |

Blast-radius selection across many symbols, from
`.github/scripts/blast_radius_stats.py` at depth 1, Tree A on 2026-12-29 and Tree B on 2027-01-02:

| | Tree A (sample of 60) | Tree B (all 2,860) |
|---|---|---|
| Source files | 3,398 | 201 |
| Suite | 11,427 tests | 851 tests |
| Reach at least one test | 54 of 60 asked | 681 of 2,860 |
| Tests selected | mean 69.7, median 7, max 1,037 | mean 6.3, median 3, max 127 |
| Pruned | mean 99.4%, median 99.9% | mean 99.3%, median 99.6% |
| Mean pairwise Jaccard | 0.01 | below 0.01 |

On 2026-12-24 the means were 309.6 of 10,312 and 37.5 of 484. A call was then followed to
each function of that name. On 2026-12-27, before the names of Java types were read by their
imports, a sample of 60 on Tree A had a mean of 147.3 and a median of 6. That is another
sample and no gain: with 500 symbols the mean was 129.2 before and 137.6 after, and the
median 7 and 6. What those names cost shows further from the change, in what
`axiom affected` selects.

The sample is seeded (`--seed 1`) so it repeats. The population of Tree B is
pinned by `crates/axiom-cli/tests/docs_quote_the_real_numbers.rs`.

## What that means, stage by stage

**A warm call is mostly a look at the file system.** A search of the source takes about
a millisecond, and one that has to read the 1,649 other text files 70 ms. In front of it the server lists the tree and compares sizes and
times with what it last read, so that an answer is never about code that has been
changed since. The version before that check took a median of 0.7 ms for a search and
2.7 ms for a query on the same tree. The check was added because an agent acts on
an answer without verifying it.

**Search is about twice as fast as `git grep` once it is warm, and about 5 times as fast
as `git grep --no-index`.** This said 8 times until 2026-12-30, and was a comparison with
the second. A session first pays 2.6 to 5.1 s for the first answer, on top of a scan of 3.7 to
6.3 s that later sessions reuse. Against `git grep --no-index` that is repaid after 3 to 6
searches with an index at hand and after 7 to 14 without one, and against `git grep` after 14
to 27 and 33 to 60. On a tree where `grep` takes a few
milliseconds it never is. An earlier claim of 3,125x compared a warm axiom query
against a slow `grep` and omitted both fixed costs. The slow `grep` is easy to
repeat: the one that comes with Git for Windows would have made this 25 times.

**Test selection is where the saving is, and its size depends on your suite.**
The fraction of a second it takes to compute a blast radius is beside the point.
The point is running 7 tests instead of 11,427 while a change is being made. The
whole suite still has to run once at the end, since the selection misses tests:
`cache-validate` in [verdict_cache_audit.md](verdict_cache_audit.md) counts them.
How much wall-clock that saves depends entirely on how long those tests take, so no multiplier is offered here, and none should be
quoted from this repository. Measure your own.

Read the mean beside the median. A class that much of the suite uses selects many
tests, 1,037 at the most here, and that is the right answer for it. **The value of selection scales with the suite it is applied to**,
and with how the code is divided.

**The Jaccard number is the one that says selection is real.** A selector that
returned the same tests for every symbol would report the same pruning
percentage and predict nothing. At 0.01 on Tree A, two symbols' answers are
almost disjoint.

**Symbols that reach no test are not a defect and not a pass.** 2,179 of Tree B's
2,860 reach nothing at depth 1. For a private helper nothing exercises directly
that is the honest answer. It is not a statement that changing it is safe.

**Zero-clone setup is not free, it is prepaid.** Querying a running server does
avoid a clone. It does not avoid reading the tree: `axiom scan` reads 3,314 files
in 3.7 to 6.3 s and writes 214 MB, and a server spends another 2.6 to 5.1 s loading
that back. Calling this 0 ms measured the query and ignored everything that had to
happen first.

**A compiled artifact is reused, and still runs.** The same snippet under the same
toolchain skips `rustc`, which brings the median from 220 to 125 ms. The 0 ms once
claimed for this was never measured.

**Conflict-free concurrency is real; the baseline it was compared against was
not.** Sixteen agents attesting at once produced 16 records with no forked or
broken links, five runs in a row, and eight agents mutating one workspace kept 8
of 8 symbols. That is worth having. Comparing it against "10 minutes of manual
merge conflict resolution" produced a 6,000,000x figure that describes an
invented baseline rather than a measurement.

**A cold toolchain can outlast the deadline.** `scala` and `kotlinc` fetch their
compiler on first use. Warm, a Scala snippet evaluates in about a second; on a
fresh CI runner the first one spent 187 s downloading and was killed at the 30 s
deadline and reported as `TIMEOUT`. That verdict is correct, it says nothing is
known about the snippet, and it is useless to a caller who thinks their code
hung. CI raises `AXIOM_EVAL_TIMEOUT_SECS` to 300 so the tests measure the recipe
rather than the download.

## One correction from taking these measurements

The first pass at the search figure in August gave 0.07 ms, four times faster than
what the table then said. It was wrong: the harness sent `{"pattern": ...}` and
`axiom_search_regex` takes `query`, so every one of those calls was timing an
error response rather than a search. The tool behaved correctly, the measurement
did not, and a plausible-looking number came out the other end.

It is recorded here because it is the same failure this repository refuses
everywhere else, arriving from the direction nobody was watching: a number
produced by something that is not a run of the thing being measured. Anything
timing a tool over MCP should assert on the response body before timing it.

It nearly happened again on 2026-12-24. Two repeats gave 1 ms for a search, a
hundred times less than the run before, because the index in the tree had just
been written by an older axiom and the server could not compare it with anything.
Its answers said so in `index_stale`, and nothing looked.
`blast_radius_stats.py` now stops on an error and on that field.

## What is not built

Earlier versions of this document described a Tier 2 MicroVM engine with
`Firecracker`, `userfaultfd` paging and `AF_VSOCK`, and quoted a 13 ms test round
trip from it. None of that exists. Evaluation is `rustc` and `wasmtime` in
process, plus each language's own toolchain as an ordinary child process, which
is why a snippet costs a few hundred milliseconds rather than microseconds.

An earlier version of this document also said axiom "cannot evaluate anything
outside Rust". That was true when it was written and is not now: Python,
JavaScript, TypeScript, Go, Java, Kotlin and Scala each have a recipe, and a
language without one is refused rather than guessed at.

## The multiplier in the video title

"23 000 times faster" is not from this document and is not supported by it. It
predates these measurements. No multiplier is offered here, on purpose, because
the only stage where axiom saves meaningful time is the test round trip and that
saving is a function of the suite.

## How to check any of this

```bash
axiom scan --path <your tree>       # files, nodes and elapsed time
axiom bench --iterations 20         # min, median, max and mean for one evaluation
axiom blast-radius --symbol <SYM>   # how many of your tests a change reaches
axiom swarm --agents 10 --ops 50    # concurrent operations and convergence

python .github/scripts/blast_radius_stats.py --binary target/release/axiom
python .github/scripts/blast_radius_stats.py --binary target/release/axiom \
       --path <your tree> --sample 60
```

The script asks a running server and times it, because the CLI loads the index on
every invocation: a single `axiom blast-radius` against Tree A takes 3.3 to 5.2 s,
of which about 3 s is loading 214 MB.

The honest summary is narrower than a table of multipliers and more useful. On a
codebase of this size axiom answers a question about the code as it is now in a
fraction of a second once it is warm, takes three to five seconds to get there,
runs a snippet in a few hundred milliseconds in eight languages and refuses in the
rest, and earns its place by cutting an 11,427-test suite to 7 tests for the median
symbol that a test reaches.
