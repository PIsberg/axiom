# Can a verdict cache be built on this graph?

Not yet. This is what the measurement says, and how to repeat it.

## The idea being tested

Blast-radius selection answers "what could this change break?" It narrows a
change to the tests that reach the symbol, and that is where most of the saving
in the agent loop comes from. But every test it selects still compiles and runs
from cold, at full price.

A verdict cache asks the other question. A test's outcome is a function of its
inputs: the transitive set of symbols it can reach, and their contents. If that
set is unchanged since the last run, the previous verdict is still valid, and
neither the test nor the compilation behind it has to happen again. Selection
bounds correctness; a cache bounds work. It would turn "run the 32 tests in the
blast radius" into "run the 3 whose inputs actually moved".

This is what Bazel and Buck do. The difference is that they require hand-written
build files declaring dependencies, and axiom derives the graph from the AST, so
nobody maintains it. That is the appeal, and it is also the risk: a derived graph
can be wrong in ways a declared one cannot.

## Why it is measured before it is built

An under-approximated closure produces a stable key for a test whose real
dependency changed. The cache then reports a pass for code that was never run.
That is the same wrong answer `EvaluatorUnavailable` exists to prevent, with a
longer reach, because a stale green survives across sessions rather than being
re-derived each time.

So the cache ships as measurement first. `axiom cache-audit` computes what a
cache would decide and reports it. Nothing is cached, and no test is skipped.

The audit compares two readings of the same graph. For every symbol, the tests
the blast radius selects are compared against the tests whose forward closure
contains that symbol. Where they disagree, the direction matters:

- **Would wrongly skip.** The blast radius selects the test; the test's closure
  does not contain the symbol. A cache keyed on that closure would skip a test
  the selector says must run. This is the number that decides whether to build
  anything.
- **Would run unselected.** The closure contains the symbol; the blast radius did
  not select the test. Costs a test run. Points at under-selection, not at an
  unsound cache.

## The measurement

Taken on this repository, 25 files and 271 symbols, at depth 1:

```
 Tests in index:             51
 Tests with a usable key:    1 of 51
 Symbols audited:            283

 Both mechanisms agree:      358
 Cache would wrongly skip:   312
 Cache would run unselected: 3294
 Agreement:                  9.03%
```

Before out-of-tree names were separated from ambiguous ones, usable keys were
0 of 52. Separating them is necessary and nowhere near sufficient: the ambiguous
half dominates, and until it is answered the cache would still miss on every test
but one.

Repeat it with:

```bash
axiom cache-audit --path .
```

Two runs over an unchanged tree produce identical counts. Editing the tree
between runs changes them, which is the point.

## What it means

**Do not build the cache yet.** The first measurement below is the one that said
so; the section after it is what changed. Not because the idea is wrong, but
because the precondition failed on the graph as it stood. Two separate things are failing,
and they want different fixes.

**Almost nothing has a usable key.** A test is keyable only when every name it
reaches was identified. The audit separates two reasons a name is not, because
they want different fixes.

Names from outside the tree no longer count against a key. `serde`, `anyhow` and
`std` were never going to be in the index, and what they mean is pinned by the
compiler and the lock file rather than by this tree, so they are folded into an
environment key instead:

```
 Environment key: env_e69a785d...
   Covering: Cargo.lock, deno=2.9.5, go=go1.24.5, javac=26,
             node=v26.5.0, python=Python 3.11.4
```

A `cargo update` rewrites `Cargo.lock`, a compiler upgrade changes a version
string, and either one changes that digest, which changes every key derived from
it. That is the correct blast radius for an environment change: nothing compiled
against the old one is still known to hold.

The fingerprints must be real for that argument to work. The first version reused
the evaluator's probe arguments, which are chosen to produce no output, so the
key contained `node=` and `python=` and an upgrade to either would have
invalidated nothing. `crates/axiom-vmm/tests/toolchain_fingerprints.rs` now fails
if an installed toolchain reports an empty version.

**Ambiguous names are what remain, and they are the real gap.** Many indexed
symbols answer to these, so resolution picks none:

```
   51x  new
   48x  write
   44x  drop
   32x  path
   21x  extract_tool_result
```

Something in this tree satisfies each of them and the graph cannot say what, so
nothing covers a change behind them. Resolving a bare method name to one
definition needs the receiver's type, which the parsers do not have.
On a Rust tree most files declare a `new`, which is why this alone keeps almost
every test unkeyable.

**The dangerous direction is not zero.** 322 symbol/test pairs where the blast
radius selects a test whose closure omits the symbol. Some of that is the same
unresolved-name problem seen from the other side. It has to reach zero, on more
than one repository, before anything is allowed to skip a test on the strength of
a key.

## After over-approximating ambiguous names

```
 Tests in index:             51
 Tests with a usable key:    51 of 51
 Keyed without guessing:     2 of 51
 Extra symbols dragged in:   812

 Both mechanisms agree:      670
 Cache would wrongly skip:   0
 Cache would run unselected: 3895
 Agreement:                  14.68%
```

An ambiguous name is now over-approximated rather than guessed: the closure
depends on every symbol that could answer to it. The real target is among them
whenever it is in the index, so nothing is missed. That took usable keys from
1 of 51 to 51 of 51 and the dangerous disagreement from 312 to zero.

Choosing the nearest candidate instead, by file or by directory, was the obvious
alternative and is unsafe. A wrong pick produces a key that looks complete and
omits the dependency that moved, which is the one failure this whole exercise is
about. Only two of 51 closures resolve without guessing, so that choice would
have been made 49 times.

### Two reasons not to read that zero as a green light

**It is partly structural.** The blast radius walks `reverse_deps` and the
closure walks the same edges forward, over-approximated. If the reverse walk says
a test reaches a symbol, the forward walk from that test will reach it too. So
zero says the two mechanisms agree, not that either is right about the real
dependency graph. A call the parsers never recorded is invisible to both, and
this measurement cannot see it. That is the residual risk, and it is not small
on parsers that resolve no names.

**It currently saves nothing over selection.** Across 284 symbols and 51 tests,
the blast radius selects about 2.4 tests per symbol, and about 16 tests per
symbol have a key that changes. Because the dangerous count is zero, every
selected test also has a changed key, so for a single-symbol edit the cache skips
nothing the selector was going to skip anyway.

Where it would earn its place is the case selection cannot serve: a change whose
extent is not known symbol by symbol, such as a merge or a pull. There, about 16
of 51 keys move and the remaining 35 verdicts still hold, which is a two-thirds
saving with no symbol named. That is worth having, and it is a different claim
from the one the pruning numbers make.

## A second tree, which does not agree

The first repository this ran on is the one it was written in, and the caveat
above says that is one measurement. Running it on a small four-file polyglot
fixture gives a different answer:

```
 Tests in index:             4
 Tests with a usable key:    4 of 4
 Keyed without guessing:     4 of 4
 Cache would wrongly skip:   1
 Agreement:                  85.71%
```

The pair it names is a Python test method and the class that encloses it:

```
   billing.py::BillingTest -> billing.py::BillingTest::test_total
```

The blast radius says changing the class reaches the test inside it, which is
right. The forward closure of that test does not contain its own enclosing type,
because containment is not a call and nothing records it as an edge. So the
closure is missing a real dependency, and a cache keyed on it would skip a test
whose class had changed.

That is a different gap from the ones above, it did not appear on this
repository, and it is exactly why the conclusion is not "zero here, therefore
safe". A second tree found a second hole within minutes.

Alongside it: `crate::auth::validate_token` was reported as a name from outside
the tree, and it is not, it is `auth.rs::validate_token` written the way Rust
writes it. Suffix matching did not connect the two, so an in-tree dependency was
folded into the environment key, which is the unsound direction: editing it would
not have moved the key. It was harmless in that fixture only because the test
also calls `validate_token` by its bare name and that edge does resolve.

### Both are now fixed, and the numbers moved

A method's closure contains the type enclosing it, and `crate::`, `self::` and
`super::` paths resolve here rather than counting as outside. The fallback is
restricted to those three prefixes on purpose: matching any colonned name by its
last segment would let `anyhow::Result` bind to a local `Result` and stop being
covered by the environment, which is the same unsoundness pointing the other way.

```
                        fixture before   fixture after   this repo after
 Usable keys              4 of 4          4 of 4          51 of 51
 Would wrongly skip       1               0               0
 Agreement                85.71%          87.50%          15.63%
 Extra symbols                0               0            1,111
```

**Read the two zeros carefully.** The containment edge was a real missing
dependency, and adding it also moved the closure closer to what the blast radius
already believed. The audit measures agreement between two readings of one graph,
so making one match the other raises agreement without establishing that either
is right about the code. The structural caveat below still applies, and it is now
the main thing standing between this and a cache.

## Would it be worth having?

Everything above measures whether a cache would be *safe*. None of it measures
whether it would be *useful*, and on this design those turn out to be the same
number read two ways.

Behind blast-radius selection, a test runs when the selector picks it and its key
moved. So the work a cache removes is exactly the pairs where the selector picks
a test and the key did not move, which is `would wrongly skip`: the number the
whole safety argument turns on.

That leaves no room to be both safe and useful in that position. A cache behind
the selector cannot remove work without disagreeing with it, and every
disagreement is a test the selector says must run. Driving `would wrongly skip`
to zero, which the two sections above spent their effort on, drives the saving to
zero with it. More precision in the graph does not change this; it is arithmetic,
not an artefact of the parsers.

Measured on this repository:

```
   Change one known symbol: the blast radius runs 2.4 of 53 tests.
   Adding the cache behind it skips 0 more.

   Change something of unknown extent: the cache alone runs 15.0 of
   53 tests, where today you would run all 53.
   That is 28% of the suite, so 72% of verdicts still hold.
```

So the case for a cache is not "run fewer of the tests the selector chose". It is
the case selection cannot serve at all: a merge, a pull, a rebase, anything where
no single symbol names what changed. Selection needs a symbol to start from. A
cache does not, and on this repository it would still stand behind 72% of the
suite.

That is the number to argue about, and it is the one this tool did not report
until now. `tests_saved_behind_the_selector` returns `would_wrongly_skip` on
purpose, and `behind_the_selector_saving_and_unsafety_are_the_same_number` pins
it, so if the two ever come apart the reasoning here is wrong and has to be
redone rather than quietly outlived.

## Ground truth, and the hole it found

Everything above is the graph's opinion of itself. `axiom cache-validate` asks
the code instead: it breaks a symbol, runs the project's own suite, and checks
that every test that really failed was selected by the blast radius and had its
key move.

Six mutations on this repository, sampled from the 69 non-test symbols that have
a line worth changing:

```
 [1/6] axiom-ast/src/lib.rs::acquire ............... 2 failed, 0 missed
 [2/6] axiom-ast/src/lib.rs::looks_like_a_pattern .. 1 failed, 1 missed by both
```

The second one is what the audit could never have told us.

Breaking `looks_like_a_pattern` really fails
`test_e2e_search_modes_are_explicit_and_honest`, confirmed by hand: the source
was edited, that one test was run on its own, and it failed. **The blast radius
does not select it at any depth.** Depth 1 reports zero tests. The deeper survey
reports one test at depth 3, and it is a different test.

So this is a missing edge, not a depth setting. Following it:

- `search` does reach that test, at depth 2, along with three others.
- So the break is between `looks_like_a_pattern` and `search`.
- `axiom symbol --path search` lists nine dependencies: the file's imports, plus
  `SearchMode`, `ZoektMatch` and `new`. `looks_like_a_pattern` is not among
  them, although `search` calls it at `lib.rs:509`.

The reference was never recorded, so the reverse edge does not exist, so the
walk cannot find the test. Call-site references clearly are recorded in general,
since `new` is in that list, which makes this a specific failure rather than a
missing feature. Why it was missed is not established here and is tracked
separately.

This is the shipped selector under-selecting: an agent asking what to run after
changing `looks_like_a_pattern` is told nothing reaches it, and the test that
does would not have run. It matters more than anything the cache does, and the
audit reported `would wrongly skip: 0` on this same repository twice without
seeing it, because both walks read the same edges and are blind to a missing one
together.

## Re-measured after the hashes started covering the code

Until #40 a node's hash covered the declaration line and not the body, so
editing what a multi-line function does moved nothing. Every number above rested
on that, and none of them is comparable across the fix. Taken again on this
repository once the body was in the hash:

```
 Tests in index:             49
 Tests with a usable key:    49 of 49
 Keyed without guessing:     1 of 49
 Extra symbols dragged in:   1,726

 Cache would wrongly skip:   0
 Agreement:                  22.89%

   Change one known symbol: the blast radius runs 2.4 of 49 tests.
   Adding the cache behind it skips 0 more.

   Change something of unknown extent: the cache alone runs 10.5 of
   49 tests, so 79% of verdicts still hold.
```

The conclusions do not move. Behind the selector the cache still saves nothing,
for the arithmetic reason above rather than for any measurable one. The
unknown-extent case improved, 72% of verdicts standing to 79%, which is what the
extra precision from the parser fixes bought.

What is worth noticing is that the earlier numbers were not merely stale. They
were computed over hashes that did not cover the code, so "the key did not move"
sometimes meant "the body changed and nothing noticed". A zero in the dangerous
column meant less than it appeared to, and that is the second time in this
document a zero has needed qualifying.

## What would come next

In order, each gated on the one before:

1. ~~Split "unresolved" into "outside the tree" and "ambiguous inside it". Fold
   the first into the key as a toolchain and lockfile digest instead of a gap.~~
   Done. Usable keys went from 0 to 1, which is the honest size of that step.
2. ~~Resolve ambiguous short names, which needs more than the current parsers
   do.~~ Answered a different way: over-approximate instead of resolving. The
   cache wants the opposite bias from selection, so it does not need the type
   information selection would.
3. ~~Teach the closure that a method depends on its enclosing type, and resolve
   `crate::`-prefixed paths to the symbols they name.~~ Done, and both were
   found by running the audit on a second tree rather than by reasoning.
4. Run the audit on more real trees still. Two is not many, and each of the two
   so far produced a finding the other did not.
5. Decide what the cache is *for* before making it more precise. Behind the
   selector it cannot pay for itself at any precision. If it is worth building,
   it is as the answer to a change of unknown extent, and that is what should be
   measured and gated next.
6. ~~Find the references the parsers never recorded.~~ `cache-validate` finds
   them now, and the first six mutations found one. This audit cannot: both
   directions read the same edges, so a missing edge is invisible to it. That
   needs a different check, comparing against a real test run.
7. Only then let it skip anything.

The measurement stays in the repository either way, because the number moves when
the graph changes, and a cache is exactly the feature that must not be built on a
number nobody re-checked.

## After the parsers stopped dropping calls (2026-08-23)

Three defects were losing edges: a Rust symbol keyed by file and short name
alone, so two impls in one file collided; one declaration line kept per key; and
a stripper that swallowed a newline on a lifetime and on a backslash line
continuation. All three are fixed in #36. The numbers above were taken before
that, and every one of them moves with the graph, so here they are again on the
same tree.

```
                              before      after
 Symbols indexed              354         389
 Tests with a usable key      54 of 54    54 of 54
 Keyed without guessing       1 of 54     1 of 54
 Both mechanisms agree        847         900
 Cache would wrongly skip     0           0
 Cache would run unselected   4484        3609
 Agreement                    15.89%      19.96%
 Unknown-extent run           15.1 of 54  11.6 of 54
```

Read the improvement carefully: agreement rose because the closure and the blast
radius now read the same, more complete edges, and the audit measures agreement
between two readings of one graph. It is not evidence that either is right about
the code. The evidence for that is `cache-validate`, which broke ten symbols and
ran the suite ten times: six produced a real failure, the blast radius selected
every failing test, and every key moved. The other four broke nothing, which
establishes nothing about those four. Before the fix the same tool found a hole
on its second mutation.

`Keyed without guessing` did not move, and that is the honest reading of what
this change was: it recorded calls that were being dropped, it did not give the
parsers type information. Resolving a bare `new` still needs the receiver's type.
Item 4 above is still the next thing worth doing.

## On a tree nine times the size (2026-12-24)

By now every test looked up every name it reaches by reading all the keys of the
index, and did so twice, which took about 14 minutes on this repository. The
closures share those lookups now and the audit takes 9.5 s. The same binary
change moved none of the counts:

```
 Symbols indexed              1255
 Tests with a usable key      479 of 479
 Keyed without guessing       11 of 479
 Both mechanisms agree        15314
 Cache would wrongly skip     13
 Cache would run unselected   113954
 Agreement                    11.85%
 Unknown-extent run           103.0 of 479
```

"Would wrongly skip" was 0 when the tree had 54 tests and is 13 now, so the
condition this document sets for building a cache is not met.

## Ground truth again: most of what broke was not selected (2026-12-24)

`cache-validate --samples 10 --depth 2` on this repository, with the binary and the
tree of commit 7790af5. Two tests were red before anything was changed, because
their counts in the docs were not updated yet, and the tool did not leave such
tests out. It does now. They are subtracted here:

| Symbol that was broken | Tests that failed | Not in the blast radius | Key did not move |
|---|---|---|---|
| `AstIndex::is_behind` | 44 | 42 | 0 |
| `AstIndex::get_symbol` | 167 | 95 | 24 |
| `AstIndex::register_inheritance` | 8 | 7 | 7 |
| `IndexLock::drop` | 5 | 0 | 0 |
| `Stripper::is_python_template` | 1 | 1 | 1 |
| `blast_radius_dot` | 1 | 1 | 1 |
| `AxiomMcpServer::resource` | 10 | 10 | 0 |
| `TreeOp::decode_batch` | 3 | 0 | 0 |
| `artifact_cache::enabled` | 0 | 0 | 0 |
| `is_refused_secret` | 1 | 0 | 0 |
| Total | 240 | 156 | 33 |

Three causes were found:

- **Depth.** A test that sends a request to the server is three or more calls away
  from `is_behind` or `resource`. `tests_by_depth` lists tests to depth 3 whatever
  the depth asked for, and this count is of `impacted_tests` at depth 2.
- **A function that is only named in a constant.** The parsers are called through
  the table `AstIndex::PARSERS`. Constants are not symbols, so nothing leads from
  `register_inheritance`, which the parsers call, back to a test. It selects one
  test at any depth, and 8 failed.
- **A test that starts the binary.** No call leads from it into the code it runs.

The selector of main was compared on the same tree. It names no test that this
version does not, at depth 1 or 2, so these holes are not new. The earlier run
that found none had six real failures to look at.

## The same ten symbols, asked what may be left out (2026-12-27)

`cache-validate --depth 2` with each of those symbols named, on commit ba3e3f4. The
parsers had been rewritten in between, and `axiom affected` is asked as well. It
follows every edge and stops at no depth. Six tests were red before anything was
changed and are left out: five that compare numbers in the docs with the tree, and
one with a time limit, on a machine that was busy.

| Symbol that was broken | Tests that failed | Not in the blast radius | Not in `axiom affected` |
|---|---|---|---|
| `AstIndex::is_behind` | 56 | 53 | 0 |
| `AstIndex::get_symbol` | 200 | 121 | 0 |
| `AstIndex::register_inheritance` | 16 | 15 | 0 |
| `IndexLock::drop` | 5 | 0 | 0 |
| `Stripper::is_python_template` | 1 | 1 | 0 |
| `blast_radius_dot` | 1 | 1 | 0 |
| `AxiomMcpServer::resource` | 10 | 10 | 0 |
| `TreeOp::decode_batch` | 3 | 0 | 0 |
| `artifact_cache::enabled` | 0 | 0 | 0 |
| `is_refused_secret` | 1 | 0 | 0 |
| Total | 293 | 201 | 0 |

What each depth would have found, and what it costs:

| | Of the 293 | Tests to run for a change, of 620 |
|---|---|---|
| depth 1 | 48 (16%) | 8.6 |
| depth 2 | 92 (31%) | 20.2 |
| depth 3 | 154 (52%) | 46.4 |
| depth 5 | 251 (85%) | 113.1 |
| depth 8 | 288 (98%) | 174.7 |
| `axiom affected` | 293 (100%) | 254.7 |

The last 5 tests cost 80 more for each change than depth 8 does, and that is the
price of leaving out the other 59% of the suite without a miss here. It is ten
symbols of one repository, half of them ones that most of it goes through, and the
selector was changed after these ten had failed. 200 of the 293 come from one symbol.
So the table shows that the holes found on 2026-12-24 are closed, and not how often
`axiom affected` misses a test on symbols nobody looked at. The next section does. A
verdict cache is no nearer: the keys of 42 of the 293 tests did not move.

## Twenty symbols that nobody had tried (2026-12-27)

Commit 7a48753, on Windows, with `cargo test --release --no-fail-fast` and nothing red
before. The rules were written down before the first suite ran (#153):

- **Drawn from** the 587 symbols in `crates/*/src` that `cache-validate` can break,
  outside test modules and without those that earlier runs are known to have broken.
- **By** Python's `random.Random(153).sample` over the sorted names. One change did not
  compile (`rust.rs::Reader::alias`), and the next one drawn took its place.
- **Asked** before any suite ran, with the real git diff of each change. A failing test
  counts as found when one of the commands of `axiom affected` runs it. `cache-validate`
  also holds it against the list of tests, and there too none was missing.
- **A miss counts** when the test fails again on its own with the change and passes on
  its own without it.

| Symbol that was broken | Tests that failed | Not in the blast radius, depth 2 | Not in `axiom affected` | Tests listed, of 640 | Tests its commands run, of 635 |
|---|---|---|---|---|---|
| `mcp.rs::load_fix_cache` | 7 | 4 | 0 | 195 | 239 |
| `extents.rs::AstIndex::names_of` | 10 | 10 | 0 | 306 | 344 |
| `c_family.rs::Reader::take` | 6 | 6 | 0 | 491 | 635 |
| `trigram.rs::ZoektIndex::remove_document` | 0 | | | 476 | 635 |
| `unrun.rs::end_by_brace` | 0 | | | 229 | 272 |
| `native.rs::run_with_timeout` | 50 | 48 | 0 | 233 | 274 |
| `names.rs::Tree::callable` | 4 | 4 | 0 | 461 | 635 |
| `dashboard.rs::render` | 0 | | | 68 | 136 |
| `python.rs::Reader::indent` | 39 | 39 | 0 | 491 | 635 |
| `axiom-crdt/src/lib.rs::TreeOp::decode_binary` | 2 | 0 | 0 | 14 | 138 |
| `axiom-crdt/src/lib.rs::apply_apart` | 0 | | | 205 | 251 |
| `names.rs::Tree::below` | 4 | 4 | 0 | 461 | 635 |
| `loads.rs::Reader::dotted` | 4 | 4 | 0 | 219 | 264 |
| `python.rs::Reader::parts` | 2 | 2 | 0 | 491 | 635 |
| `loads.rs::is_below` | 5 | 5 | 0 | 219 | 264 |
| `dashboard.rs::gather` | 0 | | | 68 | 136 |
| `extents.rs::AstIndex::is_titled` | 2 | 2 | 0 | 473 | 635 |
| `python.rs::Reader::statement` | 77 | 77 | 0 | 491 | 635 |
| `loads.rs::Reader::python` | 1 | 1 | 0 | 219 | 264 |
| `scip_ingest.rs::render_symbol` | 1 | 0 | 0 | 78 | 146 |
| Total | 214 | 206 | 0 | | |

What each depth would have found, over the 15 changes that broke a test:

| | Of the 214 | Tests listed for a change, of 640 |
|---|---|---|
| depth 1 | 4 (2%) | 0.5 |
| depth 2 | 8 (4%) | 4.9 |
| depth 3 | 22 (10%) | 23.3 |
| depth 5 | 75 (35%) | 62.9 |
| depth 8 | 110 (51%) | 135.7 |
| `axiom affected` | 214 (100%) | 322.8 |

How to read it:

- **15 changes and no miss.** With 15 the share of changes that would have one can still
  be up to 18% (95% confidence). The 214 are not 214 trials: 166 come from three changes.
- **It costs half of the suite.** 323 tests are listed on average, and 425 of 635 are
  run, because a build with more than half of its tests selected is run whole. For 7 of
  the 15 that was everything, so there the commands could not miss.
- **The blast radius does far worse here than on the ten symbols before**, 4% at depth 2
  where it was 31%. It is what to run first, and says little about what else can fail.
- **Two runs needed a second look.** `two_long_lists_do_not_multiply` failed beside the
  first change and was not selected. It has a time limit and the machine was busy. Alone
  it passed 3 of 3 times with the change and 3 of 3 without, so it is not in the table.
  The third change made `a_file_nested_without_end_is_read_to_its_end` run without end.
  That test counts as failed, and the suite was run again without it for the rest.
- **One repository, in Rust, by the author of the tool,** and one kind of change for each
  symbol: the first comparison, `&&` or `true` in it that can be turned around.

A verdict cache is further away than it looked: the keys of 139 of the 214 did not move.

## In Java the audit looked for the wrong key (2026-12-28)

A Java test mentions a type, and the closure of the test has that type. The hash of a type covers
everything written in it, so the key moves with each of its methods. The audit and
`cache-validate` asked whether the method itself was in the closure, which it mostly is not, and
reported tests as skipped by mistake that a cache would have run (#164). They ask for the types
around a member now. A function outside a type, which Kotlin and Scala have, is in none.

`cache-audit` on two modules of async-test-lib at `4d90f66b8`, with the same graph before and after:

```
                              corpus-eval           async-test-agent
                              before     after      before     after
 Tests with a usable key      1183       1183       1284       1284
 Both mechanisms agree        30645      443164     6352       91280
 Cache would wrongly skip     412519     0          84928      0
 Cache would run unselected   83794      598075     114493     998023
 Unknown-extent run           55.6       505.9      17.9       161.1
```

The last row is what it costs: a cache behind a merge or a pull would run 43% and 13% of these two
suites, where the wrong count said 5% and 1%. Rust, Go, Python, TypeScript and C are
keyed by file, a caller there has the function itself, and their figures did not change. That the key moves is not
concluded from the graph: `a_key_moves_with_the_method_of_a_type_that_the_test_names` edits each
method and compares the keys.
