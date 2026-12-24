# axiom-cli

clap subcommands (19 as of 2026-09-11), all of which drive `AxiomMcpServer`. Nothing depends on
this crate. `src/mutate.rs` holds the in-place symbol mutation that `cache-validate` uses.

## Ground truth comes from `cache-validate`, not from the audit

The audit compares two readings of one graph, so agreement between them says nothing about a call
the parsers never recorded: both walks are blind to it together.

`axiom cache-validate` breaks a symbol, runs the project's own suite, and checks that every test
that really failed was selected by the blast radius and had its key move. It edits files in place
and restores them from `Drop`, so a panic between writing and restoring still puts the tree back.

Two rules keep it honest: a mutation that does not compile is thrown away, since it fails every
test for one reason and says nothing about dependencies, and a run where nothing failed is
reported as establishing nothing rather than as a pass. Its first run here found a real hole on
its second mutation (#32); after that fix, `cache-validate --samples 10 --depth 2` produced six
real failures and no test that the blast radius missed or whose key stayed still. Four of the ten
mutations broke nothing, which establishes nothing about those four rather than passing them.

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

## `serve` always answers

`src/serve.rs` reads on a thread of its own and handles one request at a time in the order they came,
since a question asked after a change means the code as changed. Only a ping overtakes: a client uses
it to find out whether the server is alive, and it used to wait behind a running test suite. A request
that panics, a line that is not text and a message with no method each get an error with the id they
came with, if there was one, and the session goes on. `tests/serve_protocol.rs` pins it.

## Driving the server by hand is often faster than writing a test

It is a stdio program, so piping JSON-RPC lines into `axiom serve` gives a full session. See the
root CLAUDE.md for a copy-pasteable example.
