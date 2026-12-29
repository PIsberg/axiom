# axiom-cli

clap subcommands (21 as of 2026-12-27), all of which drive `AxiomMcpServer`. Nothing depends on
this crate. `src/mutate.rs` holds the in-place symbol mutation that `cache-validate` uses, and `src/suite.rs`
the run of a project's own tests and the reading of which failed, which `axiom record` uses as well.

## Ground truth comes from `cache-validate`, not from the audit

The audit compares two readings of one graph, so agreement between them says nothing about a call
the parsers never recorded: both walks are blind to it together.

`axiom cache-validate` breaks a symbol, runs the project's own suite, and checks that every test
that really failed was selected by the blast radius and had its key move. It edits files in place
and restores them from `Drop`, so a panic between writing and restoring still puts the tree back.

Three rules keep it honest. A mutation that does not compile is thrown away, since it fails every
test for one reason and says nothing about dependencies. A run where nothing failed is reported as
establishing nothing rather than as a pass. And the suite runs once without a change first: a test that
is red already is left out, and a project that does not compile is refused, as is a command that fails and names
no test.
`tests/cache_validate_blames_only_what_it_broke.rs` pins the last one, because two red tests were
reported as 20 holes in the graph.

Whether a mutation compiled is told by whether a test ran, and not by a compiler error in the output
alone: a failing test here quotes one often, and the mutations that broke the most tests were thrown away.

A command that fails is not one of which no test failed. Only cargo's output used to be read, so on a pytest
project a test failed and the tool said that none did (#151). JUnit XML is read too now, and a failure that nothing
names is counted apart: it may have been a compiler. A report has the class of a test, so two tests of one name are
told apart, and where the index has none in that class, as for an inherited one, every test of the name will do.
Gradle has a run of a parameterised test by what it displays, `[1] 1`, and such a title stands for its class. A name
that could be one of a test does not: it stays unknown and counts as missed.
`tests/cache_validate_reads_any_suite.rs` and the tests in `suite.rs` pin these. pytest 9.0.2, Surefire and Gradle 9.9.1
were tried with a small project each on 2026-12-27, and no other runner was.

Python kept bytecode of the broken source: it goes by the size and the second of the last change, and `<` is as long
as `>`. In 10 of 12 repeats a quick suite then ran the wrong code, and after 5 of the 12 so did the project, with
everything put back. So no command is run without `PYTHONDONTWRITEBYTECODE`.

A test that failed and that the index does not know as a test counts as missed. It used to be passed over,
which made the graph look best where it was blind. The table of depths at the end is from the same runs, so
what a deeper radius costs in tests stands beside what it finds. The test command has to have
`--no-fail-fast` or the like, since a test that did not get to run looks like one that passed.

On 2026-12-27 it broke 20 symbols drawn at random from those that no earlier run had used (#153). 15 of the changes
broke 214 tests. The blast radius at depth 2 had picked 8 of them, and `axiom affected`, which the tool asks as well,
all 214. That is the figure to quote, with the 15 beside it. The 293 of ten symbols from the same day are no measure of
that: the selector had been changed because of them. After a change to the selector the next figure needs symbols that
are new again. `docs/verdict_cache_audit.md` has all tables.

Two things went wrong in that run and are not seen in what the tool prints. A test with a time limit failed because
the machine was busy, and looked like a miss: a miss counts when the test fails again alone with the change, and
passes alone without it. And a change made a test run without end, which the tool waits for: give the command a limit.
A symbol takes 5 to 7 minutes on an idle machine and up to 30 on a busy one, so do it in a clone and not in the tree
somebody works in.

Whether a key moves is asked of `AstIndex::key_moves`, here and in the audit. In Java, Kotlin and Scala the closure of
a test has the type, whose hash covers its methods, and looking for the method itself blamed the graph for every call
(#164).

## Behind the selector, the cache's saving and its unsafety are one number

A test runs when the blast radius picks it and its key moved, so the work a cache removes is
exactly the pairs where the selector picks a test and the key did not: "would wrongly skip".
Driving that to zero, which is what makes it safe, drives the saving to zero with it. This is
arithmetic rather than an artefact of the parsers, so no amount of precision in the graph escapes
it, and `behind_the_selector_saving_and_unsafety_are_the_same_number` pins it.

The case a cache can serve and selection cannot is a change of unknown extent, a merge or a pull,
where nothing names the change as a symbol. Decide which of those the feature is for before making
the graph more precise.

Measured figures for both cases are in `docs/verdict_cache_audit.md` with the date they were
taken. They move with the suite; re-run `axiom cache-audit` and
`.github/scripts/blast_radius_stats.py` before quoting any of them.

## The demo prints what it measured, and writes nowhere

`demo.rs` works in a temporary workspace. It used to attest its fixture in the ledger of the directory it
was started in, where a record cannot be taken out, and closed with a table of figures nobody had
measured (#143). `tests/demo_shows_what_it_measured.rs` pins both.

## The recorder changes nothing that a test can see

`src/record/Ran.java` is an agent without a library, since one would be on the class path of the tests. It is
compiled by the project's JDK when `axiom record` starts, for Java 11, and loaded by `JAVA_TOOL_OPTIONS`, which
every child JVM inherits. What went wrong on the way, each on the real suite of async-test-lib:

- It asked for a `Path` by a `jrt:` address. That loads all file systems there are, and a test that loads them
  itself found them being loaded. Only `file:` addresses are looked up.
- `java.base` read the module that it is in, which two tests ask about. The flags are in `java/io/AxiomRan`, which
  the agent defines in `java.base`, since every module reads that and every class loader asks for it. The JVM
  still gives each module such an edge once an agent has changed a class of it, so the one of `java.base` is
  taken back.
- Maven runs ArchUnit in its own JVM, so the build tool ran methods of a test class, and every test JVM is its
  child. A process is charged with what is below it, and never the other way round.
- The same edge shows in a module of the project that has a `module-info`, and one test of 7,830 asks for it. That is
  left as it is. A run is not thrown away for a red test: `failed_since` reads the reports, and those classes stay in
  question. A failure that no report has keeps nothing.
- Shutdown hooks run side by side. It waits until 50 ms pass in which nothing new ran.

The 12 bytes it puts in front of a method keep the padding of a `tableswitch`, and it moves the tables that hold
positions. Try a change with `-Xverify:all`. `tests/record_says_what_each_test_ran.rs` runs it in real JVMs: one per
test class, a child, one that is killed, a test that only reads a source, one that only reads a class file, and one that asks what `java.base` reads.

## A mutation has to find the symbol in the file as it is now

`mutate::plan` asks `AstIndex::locate_source`, the locator source writes use. It once took the lines
from `AstNode::source_range`, which brackets the declaration, and then from the first declaration with
the same short name, so breaking `Shop::is_open` broke `Door::is_open` and blamed the other (#104). A
symbol declared twice under one key, the mutually exclusive `cfg` spellings of one function being the
honest case, is skipped rather than guessed at.

## The dashboard shows only what a file in the workspace says

`dashboard.rs` is a pure `render` over a `View` that `gather` reads from `.axiom`: the index, the
source-write log, the ledger. It replaced a panel that printed constants as measurements ("100+
Indexed Symbols"), so a panel that cannot know something says so rather than showing a number. The
ledger panel checks each record's seal, signature and link, and marks a record in the first seal format
`?` rather than `✓`, since that seal needs the prompt the ledger does not hold. The blast tree draws `export::paths_to_tests`, the
same paths the DOT export writes, so the two pictures cannot disagree.
`tests/dashboard_shows_the_workspace.rs` drives real writes, cuts a ledger record out, and reads
the piped frame.

The README's animation, `docs/images/dashboard.svg`, is recorded rather than drawn:
`.github/scripts/record_dashboard.py` replays six agents through `axiom serve` and captures
`dashboard --once --color always` after each step. A change to the dashboard's layout makes it
stale, so re-run the script in the same change.

## The gate says what it did not check

`gate.rs` is `git-hook --verify`. A ledger that lost its last records is a whole chain, so it is
compared with the one in `HEAD`, or in `--since`, or with a seal somebody kept (#140). A ledger in no
commit is common and passes with "Not compared". Not to know is an error: git that fails in a
repository, or a revision that is not there, or a commit that has a link, a submodule or a name in another case where the
ledger or a directory above it would be. One that is the same as in `HEAD` shows nothing about what it
lost before, and the gate says so. Git is asked without the `GIT_DIR` a hook has: in a linked worktree that made it answer that the
file is not there, and the gate passed a ledger with a record cut off. `tests/git_hook_test.rs` commits in
such a worktree.

`gate::public_key` reads `--trusted-key` for `verify` as well. 64 hex digits are a key and never looked for as
a file: a file of that name in the workspace used to be read, and whoever added it chose whom to trust.

## `serve` always answers

`src/serve.rs` reads on a thread of its own and handles one request at a time in the order they came,
since a question asked after a change means the code as changed. A ping overtakes: a client uses
it to find out whether the server is alive, and it used to wait behind a running test suite. So does
`notifications/cancelled` (#144): the commands of the request that runs are ended, one that waits is never
begun, and neither is answered. `Wanted` holds the ids, so that cancelling one that was answered already
does not end what runs now. A request
that panics, a line that is not text and a message with no method each get an error with the id they
came with, if there was one, and the session goes on. `tests/serve_protocol.rs` pins it.

## Driving the server by hand is often faster than writing a test

It is a stdio program, so piping JSON-RPC lines into `axiom serve` gives a full session. See the
root CLAUDE.md for a copy-pasteable example.
