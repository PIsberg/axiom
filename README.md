# AXIOM: The Agent-Native Autonomous Software Engine

[![CI](https://github.com/PIsberg/axiom/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/PIsberg/axiom/actions/workflows/ci.yml)
[![License: PolyForm Noncommercial 1.0.0](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-blue)](LICENSE)
[![Commercial use: separate licence](https://img.shields.io/badge/commercial%20use-separate%20licence-orange)](https://deversity.se/pricing.html)
[![Rust 2024 edition, MSRV 1.101](https://img.shields.io/badge/rust-2024%20edition%20%7C%20MSRV%201.101-b7410e)](Cargo.toml)
[![Tested on Linux and Windows](https://img.shields.io/badge/tested-linux%20%7C%20windows-lightgrey)](.github/workflows/ci.yml)

**Source-available.** Any noncommercial use is permitted; commercial use needs a
separate licence. The terms are set out in [License](#license).

> One binary that is both a CLI and an MCP server. It indexes a codebase into a
> symbol graph and answers an agent's questions against it: what does this symbol
> look like, which tests can reach it, does this snippet actually run, and what
> was checked before this change was recorded.

Axiom sits beside Git and CI rather than replacing them. Git stores your history
and CI gates your merges. Axiom removes the round trip an agent pays on every
iteration: instead of pushing and waiting minutes to learn that a change broke
something, the agent asks which tests can reach the symbol it touched, runs a
snippet in that symbol's own language, and gets an answer in milliseconds.

<p align="center">
  <img src="docs/images/dashboard.svg" alt="axiom dashboard while six agents write one workspace: alice, carol and bob change one function, bob is refused and his row turns red until he redoes his change on the current file, frank is refused on another function, and deleting a ledger record makes the ledger report where its chain breaks; below, the paths from helper to each of its tests" width="880">
</p>
<p align="center"><sub><code>axiom dashboard</code> while six agents write one workspace. Every frame is the dashboard's own output, captured after real <code>axiom serve</code> sessions by <a href=".github/scripts/record_dashboard.py">record_dashboard.py</a>.</sub></p>

---

## Three Strengths

### Run first the tests a change reaches

The blast radius walks the reverse dependency graph from a changed symbol to the
tests that use it, so an agent runs those while it works instead of the whole
suite. On a 39,958-symbol Java tree with 11,427 tests, a change to one symbol selects a
median of **7 tests** and prunes a median of **99.9%** of the suite (seeded
sample of 60 symbols, 6 of which no test reaches directly), and the selection itself
takes a median of 0.14 s (measured 2026-12-28). A class that much of the suite uses
selects more, 1,037 tests at the most here. The answers are specific to the
symbol: the mean pairwise Jaccard overlap between two symbols' selections is
0.01, so two different changes get two different test sets rather than one
generic subset. The saving grows with the suite, which makes large, slow test
suites exactly where the feature earns the most.

The blast radius is a first pass. What may be left out at the end is what
`axiom affected` answers, for a whole diff and with no limit on depth, and that is
measured too. `axiom cache-validate` breaks symbols on purpose and runs the project's
own suite. On this repository on 2026-12-27 it broke 20 symbols, drawn at random from
those it can break and that no earlier run had used. 15 of the changes made a test fail,
214 tests in all. `axiom affected` had every one, and the blast radius at depth 2 had 8.
For that `axiom affected` lists half of the suite on average, and its commands run two
thirds. No miss in 15 changes still leaves room for one in up to 18% of them (95%
confidence), and this is one Rust repository: see
[verdict_cache_audit.md](docs/verdict_cache_audit.md#twenty-symbols-that-nobody-had-tried-2026-12-27).
In a TypeScript project of 5,113 tests, 14 functions drawn at random were made to throw on
2026-12-29. 13 of them broke 3,805 unit tests, `axiom affected` had every one, and it
listed 47% of the suite on average.

For Java it was asked about the last commits to code of eight projects, 158 in all (2027-01-01).
Before a name of a method counted, and a changelog was a reason to run everything, 65 of them ran
the whole suite. Now 29 do, and the median commit selects 32.8% of the tests where it was 100%.
Three of the projects were recorded as well: of 14,195 pairs of a method and a test class that
ran it, none is missing. In a library whose every test goes through one runner nothing is gained.
There most commits still select nearly the whole suite, and [a recording](docs/USAGE_GUIDE.md#with-a-recorded-run-java)
is what narrows that.

### Coordinate many agents on one codebase

Mutations are recorded to a shared, commutative operation log backed by a
Tree-CRDT, so agents in separate processes converge on the same tree whatever
order their work lands in, with no locks and no merge conflicts. Measured on
2026-08-31: ten agents applying 1,000 operations concurrently completed in
**9.1 ms** with **zero merge conflicts** and one identical Merkle root across
every replica. The end-to-end suite pins the same property at larger scale:
50 agents, 2,000 operations, replicas converged. That is a simulation of the log
inside one process, and says nothing about whether the code fits together.

Source files are another matter, and there agents do collide. `write_source`
merges changes to different lines of a symbol and refuses the rest. Where one
agent changes a function and another calls it as it was, both hear of it with
their next answer. Six agents did that to each other at once, each with a server
of its own, and did only what they were told: all of 81 calls fitted their
function in the end, over five runs. With the version before that, 14 of 53 did,
over three (measured 2026-12-29 by the `clash` scenario of
`.github/scripts/concurrent_agents_check.py`, with scripts for agents and not
language models).

### Code search that follows the code

The server keeps an in-memory trigram index over the scanned tree and reads every other
text file from disk when you search. On a Java tree of 5,064 such files, 3,415 of them
source, a search answers in a median of **0.17 to 0.19 s**. `git grep` takes 0.36 s
there, for the files git tracks, and 1.05 s with `--no-index`, asked in turn for the
same eight words. On this repository it takes **9 ms** (measured 2026-12-30). Most of
that is spent looking whether a file has
changed, because an answer about code that is no longer there costs an agent more
than the wait. The index is prepaid rather than free: on the Java tree a scan of
3.7 to 6.3 s, persisted to disk, and 2.6 to 5.1 s for a server's first answer
(2026-12-24). The two together are repaid after 7 to 14 searches against
`git grep --no-index`, and after 33 to 60 against plain `git grep`.

---

## Watch It Run

[![AXIOM Agent Native Engine](https://i.ytimg.com/vi/44XF6IimE1I/hqdefault.jpg)](https://www.youtube.com/watch?v=44XF6IimE1I)

**[AXIOM Agent Native Engine](https://www.youtube.com/watch?v=44XF6IimE1I)**, by
Anonymous Claudeholics

A walkthrough of the engine end to end: the repository answering queries as a
running MCP server, the blast radius narrowing a change down to the tests it can
reach, and the evaluator returning a verdict inside the same loop rather than
minutes later in CI. The multiplier in the video title predates the
measurements; the figures to quote are in
[the speed report](docs/axiom_speed_comparison_report.md).

---

## What It Does

* **The repository answers as an MCP server.** Structural queries over JSON-RPC
  2.0 on stdio: symbol metadata, dependency edges, text search, blast radius.
* **Blast-radius test selection.** Reverse dependency reachability narrows a
  change to the tests that can reach the symbol, with deeper layers surveyed and
  reported separately so a caller can widen.
* **The tests a diff can break.** `axiom affected` compares the files with a git
  revision, follows every changed line to the tests behind it, and gives the
  commands. Where a change cannot be followed, such as one to a manifest, it says
  to run everything and names the reason. For Java, `axiom record` keeps what each
  test really ran, which leaves out far more.
* **A first answer from Java tests without the build.** `axiom quick` watches one run of
  your Maven build and then compiles only what changed and who uses it, apart from
  `target`. A source is compiled that way only after it gave the classes of the build,
  byte for byte. It is a signal and no verdict, and where it cannot know, the build runs.
  On async-test-lib on 2027-01-02, one changed line and the 64 tests of `LockOrder*` took a
  median of 9.2 s, and 113.7 s by `mvn test`, over five files on a busy machine.
* **Snippet evaluation in the symbol's own language.** Rust goes to `rustc`,
  WebAssembly to wasmtime, and Python, JavaScript, TypeScript, Go, Java, Kotlin
  and Scala to their own toolchains. Every verdict comes from a real run of the
  code; when a toolchain is missing or a symbol is ambiguous, axiom says so
  instead of guessing, so an agent can trust a `PASSED` completely.
* **Concurrent agents on one workspace.** A shared, commutative operation log
  keeps separate processes convergent on one tree.
* **Text search over every file.** Literal and regex, over the files as they are when
  you ask: source from memory, and `pom.xml`, workflows, Markdown and languages without
  a parser from disk. An answer of nothing says what was not searched.
* **Recorded provenance.** Every attested change ties a prompt, a symbol, the
  check that verified it, and the Merkle roots either side into a sealed,
  chained, optionally Ed25519-signed record, issued only after the check it
  names was seen to pass.

---

## Measured Latencies

Every figure in this section was measured, not projected, on one Windows
machine with a release build. Figures without a date are from 2026-12-24, when
other programs kept that machine about two thirds busy. The `axiom bench` row is
from 2026-09-01 and the swarm row from 2026-08-25; repeated on the busy machine
they gave 1,084 and 159 ms, and 24 to 39 ms. Re-run the commands in
[the speed report](docs/axiom_speed_comparison_report.md) to reproduce them on
your own tree and machine.

**Tree A**, `async-test-lib`: 3,314 source files, 35,452 indexed symbols, of
which 10,312 are tests.

| Operation | Measured | Notes |
|---|---|---|
| `axiom scan` | 3.7 to 6.3 s | Produced a 214 MB index then, and a 42 MB one on 2026-12-27. Paid once: a running server follows later edits by itself. |
| A server's first answer | 2.6 to 5.1 s | Loads that index and rebuilds the trigram index. Once per session. |
| `axiom_search_regex`, warm | 171 to 192 ms median | Two runs on 2026-12-30, over MCP, on 5,064 text files. 119 to 127 ms of it looks for edited files, which every call does first. `git grep` over the same tree: 0.36 s median, and 1.05 s with `--no-index`. |
| `axiom_query_symbol`, warm | 165 to 203 ms median | The same, and it reads the symbol's file. |
| `axiom_get_blast_radius`, warm | 331 to 452 ms median | One in ten takes 2.6 to 3.3 s or more. |
| `axiom bench` (Rust snippet) | 220 ms median with the compile cache off, 125 ms with it on | `rustc` dominates; a cache hit skips it and still runs the binary. 20 iterations. |
| `axiom swarm --agents 10 --ops 50` | 9.5 ms for 1,000 operations | Zero merge conflicts, replicas converged. |

**Tree B**, this repository: 115 source files, 1,274 indexed symbols, of which
484 are tests. `axiom scan` took 77 to 236 ms, and a warm call takes a median of
8 to 10 ms.

The latencies above are from 2026-12-24, apart from the search. The blast-radius figures were taken again after
the parsers had been rewritten, on newer commits of both trees: 3,398 files and 11,427
tests in Tree A on 2026-12-29, 201 files and 851 tests in Tree B on 2027-01-02. They come from
[`.github/scripts/blast_radius_stats.py`](.github/scripts/blast_radius_stats.py),
which asks a running server about each non-test symbol in turn. Its output on
this repository, at depth 1:

```text
suite             851 tests
non-test symbols  2860
reach >= 1 test   681 of 2860 asked
tests selected    mean 6.3, median 3, max 127
pruned            mean 99.3%, median 99.6%
mean Jaccard      0.00
```

On 2026-12-24 a symbol here selected 37.5 tests on average. Fewer are selected now because
a call leads to the function it means and no longer to each one of that name. The population
is another one as well: 263 constants and statics were not symbols then.

Figures before 2026-09-11 quoted a 71-test suite for this tree, which was an
artefact rather than a measurement: a Rust function was only recognised as a
test when its own name began with `test_`, so 210 of this repository's own
tests were indexed as ordinary functions. Every percentage taken against that
count was taken against a denominator a third of the real one.

The two trees together show how the value scales: a median of 99.6% pruned on a
851-test suite, 99.9% on an 11,427-test one, and the wall-clock saving grows with
every test the suite adds. A symbol that reaches no test gets that reported as
the answer, which is the honest result for a helper nothing exercises directly.

---

## Prerequisites and System Requirements

* **Rust**: `1.101` or newer, the latest stable when that was set (2027-01-02).
  `rustup update stable` is enough.
* **Optional, per language you want `axiom_eval_patch` to run**: `python3` or
  `python`, `node`, `deno` or `tsc`, `go`, a JDK for `javac` and `java`,
  `kotlinc`, `scala`. Each is looked for on `PATH` when it is first needed, and
  a missing one produces `EVALUATOR_UNAVAILABLE` naming it, so an agent always
  knows whether a verdict is available before relying on one.
* **C++ Build Tools**, for the `zstd-sys`, `wasmtime-internal-fiber` and
  `ittapi-sys` build scripts:
  * **Windows**: Visual Studio 2019/2022 C++ Build Tools (`vcvars64.bat` / MSVC)
  * **Linux / WSL2**: `build-essential`, `clang`, `libssl-dev`
  * **macOS**: Xcode Command Line Tools

---

## Setup from Zero

### 1. Clone the repository

```bash
git clone https://github.com/PIsberg/axiom.git
cd axiom
```

### 2. Build the release binary

* **Windows (PowerShell with MSVC)**:
  ```powershell
  cmd.exe /c "`"C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Auxiliary\Build\vcvars64.bat`" && cargo build --release --bin axiom"
  ```
* **Linux / macOS**:
  ```bash
  cargo build --release --bin axiom
  ```

The compiled binary is at `target/release/axiom.exe` on Windows and
`target/release/axiom` elsewhere.

### 3. Add it to PATH (optional)

```bash
# Windows PowerShell
[Environment]::SetEnvironmentVariable("Path", $env:Path + ";$PWD\target\release", "User")

# Linux / macOS
cp target/release/axiom /usr/local/bin/
```

---

## Connecting to AI Agents (MCP Setup)

Axiom implements the **Model Context Protocol (MCP)**. Any MCP-compatible agent
(Claude Code, Claude Desktop, Cursor, Windsurf) can connect to it.

### 1. Index your target repository (optional)

A server that is started in a git repository without an index reads the repository
itself when the first question comes, and keeps the result in memory. Nothing is
written to the repository by that. Outside of a repository it reads nothing, and the
tools say that nothing is indexed.

Scan it yourself to keep the index on disk, so that no session has to start with a
scan, or to read a folder that is not in git. Navigate to your target project folder
(Java, Kotlin, Scala, Rust, Python, TypeScript, JavaScript, Go, C++) and scan it:

```bash
axiom scan --path .
```

This parses all source files into the Merkle AST store and writes the persistent
index to `.axiom/index.json`. Files your `.gitignore` names are left out, along
with hidden directories, `node_modules` and the like, and `build`, `dist`,
`target` and `vendor` unless they are a module in `src` or `tests`. To index
something git ignores, generated source for example, put it back with a `!` line in
a `.ignore` file. A link that leads out of the folder is not followed, and the
summary names it. Nor is one that gives a file with a secret, such as `.env`, the name of
source code. A git worktree below the folder is left out: an agent that works
in one starts its server there and gets that tree, with an index of its own. An agent
that shares the server of another one names its directory in `workspace`, which every
tool takes, and is answered from the worktree that it is in.

**Scan once.** From then on every answer is about the code as it is: before each
call the server looks for files that were edited, added or removed, and reads the
tree again when there are any. That look costs 14 to 26 ms on a tree of 669
files and 130 to 170 ms on one of 3,314, and the first call after an edit 0.2 to
0.5 s and 2.9 to 6.5 s (measured 2026-12-24). It happens in memory and leaves
`.axiom/index.json` as it was; scan again to save it. An answer that cannot be
brought up to date, because the index came from SCIP for example, says so in an
`index_stale` field that names the changed files. `AXIOM_AUTO_REFRESH=off` makes
every answer do that instead of reading the tree again.

**The server finds that index by walking up from its own working directory.** It
inherits the working directory of the agent that started it, which is your
project. Start the server anywhere at or below the directory you scanned and it
finds the index on its own. Where there is none, it goes by the top of the git
repository that it was started in.

#### Precise indexing with SCIP, recommended where a build exists

`axiom scan` without a SCIP index uses fast, build-free parsers, which
index any tree instantly, including partial trees and mid-edit code. If your
project has a build, you can hand axiom a **SCIP** index instead, produced by
the language's own indexer running the real compiler, and the symbol graph, and
the blast radius over it, rest on the compiler's own resolved references.

For Java, generate one with [scip-java](https://sourcegraph.github.io/scip-java/)
and point axiom at it:

```bash
# In your Java project (Maven or Gradle):
cs launch com.sourcegraph:scip-java_2.13:<version> -- index --build-tool auto
# produces index.scip in the project root

axiom scan --scip index.scip --path .
```

`--path` names the project root the index's relative paths resolve against. The
index is written to `.axiom/index.json` exactly as a normal scan, so every MCP
tool and CLI command works against it unchanged; `axiom_get_blast_radius` gains
the most, since its edges are now the compiler's. A file it names that a scan leaves
out, such as `.env`, is not read. Only the indexer can make that
index again, so after an edit the answers keep coming from it and say in
`index_stale` which files have changed since.

Other languages produce a SCIP index the same way, and axiom ingests any of them
(the format is language-independent):

| Language | Indexer | Command |
| --- | --- | --- |
| Java, Kotlin, Scala | [scip-java](https://sourcegraph.github.io/scip-java/) | `scip-java index --build-tool auto` |
| Rust | [rust-analyzer](https://rust-analyzer.github.io/) | `rust-analyzer scip .` |
| TypeScript, JavaScript | [scip-typescript](https://github.com/sourcegraph/scip-typescript) | `scip-typescript index` |
| Python | [scip-python](https://github.com/sourcegraph/scip-python) | `scip-python index .` |
| Go | [scip-go](https://github.com/sourcegraph/scip-go) | `scip-go` |
| C#, C/C++, Ruby, Dart | scip-dotnet, scip-clang, scip-ruby, scip-dart | see each indexer's README |

Use SCIP where a build exists and you want the graph to be exact; use the line
scan for coverage, partial trees and mid-edit code.

### 2. Generate the MCP configuration

```bash
axiom mcp-config
```

Copy the generated configuration into your AI client's settings.

For Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "axiom": {
      "command": "axiom",
      "args": ["serve"]
    }
  }
}
```

For Claude Code, Cursor and custom agents:

```json
{
  "mcpServers": {
    "axiom": {
      "command": "/path/to/axiom",
      "args": ["serve"]
    }
  }
}
```

---

## The Ten MCP Tools

| Tool | What it does |
|---|---|
| `axiom_query_symbol` | Symbol metadata: kind, signature, docstring, hash, line range, direct dependencies, and `source_text`, the symbol as its file reads now. On a miss it also returns `total_symbols_in_index`, which tells a real index from an empty one |
| `axiom_get_blast_radius` | The tests that can reach a symbol, with deeper layers surveyed and reported separately |
| `axiom_affected_tests` | Every test that the change since a git revision can make fail, with the commands that run them. When that cannot be told it says `run_everything` and why |
| `axiom_quick_tests` | Runs tests of a Java project without its build, for a first answer while an agent works: `RED`, `GREEN_SO_FAR` or `NOT_ESTABLISHED`, and never a verdict. Asks the build where it cannot know, and says why |
| `axiom_eval_patch` | Compiles and runs a snippet in the symbol's own language and reports the real outcome |
| `axiom_apply_mutation` | Records a mutation to the shared, commutative operation log. With `write_source` it also changes the symbol's file: `edit` replaces a symbol, adds one after it or deletes it. Other agents' edits are kept, and two changes to the same lines, or that do not fit together by the names in them, are refused as `CONFLICT`. Who else uses what was changed is in `used_elsewhere`, and what others changed under an agent's own code in `others_changed` |
| `axiom_run_tests` | Runs the project's own test command and records the outcome as an `executed` verification, or `NO_TESTS_RAN` when it ran none |
| `axiom_record_verification` | Records a check an agent ran elsewhere, as a `reported` verification |
| `axiom_attest_commit` | Writes a sealed, chained provenance record against a check that passed |
| `axiom_search_regex` | Literal and regex search over the text of every file in the tree, source or not. The answer names the directories and files that were left out |

`declared_tools_are_dispatched.rs` pins this set, so a tool that is declared but
not dispatched fails the build rather than failing at call time.

---

## CLI Command Reference

Every subcommand constructs the same `AxiomMcpServer` the MCP tools run on, so
the CLI and the MCP server always agree, and a fix verified through one holds
for the other.

| Command | Description |
|---|---|
| `axiom serve` | Starts the MCP server over `stdio` (JSON-RPC 2.0) |
| `axiom scan --path <DIR>` | Scans and indexes a codebase into the Merkle AST store and `.axiom/index.json` |
| `axiom scan --scip <FILE> --path <DIR>` | Ingests a precise SCIP index (scip-java, rust-analyzer scip, and the rest) instead of the heuristic scan |
| `axiom search --query <STR> [--mode literal\|regex\|auto]` | Text search across the repository, files without a parser included. Literal by default, so `.` and `(` match themselves; `--mode regex` compiles the query as a pattern, `--mode auto` picks regex only for queries that cannot be meant as literal text |
| `axiom eval --symbol <SYM> -c <CODE>` | Compiles and runs a snippet in the symbol's own language and reports the real outcome |
| `axiom blast-radius --symbol <SYM> [--depth N] [--format text\|json\|dot]` | The tests that can reach a symbol, and the percentage pruned. `json` is the whole answer with its causal paths; `dot` draws those paths for Graphviz, `\| dot -Tsvg > radius.svg` |
| `axiom affected [--since REV] [--format text\|commands\|json]` | Every test that the change since a git revision can make fail, and the commands that run them, or what makes a full run necessary. `HEAD`, the default, is what is not committed yet; `main` is the whole branch |
| `axiom quick [--tests NAMES] [--since REV] [--plan] [--check] [--test-command CMD] [--format text\|json]` | Runs tests of a Java project without its build: those that are named, or those that the change can make fail. `--plan` says what would be compiled and run. `--check` runs the build as well and fails when it says something else |
| `axiom symbol --path <SYM>` | AST node metadata, signature and direct dependencies |
| `axiom record --test-command <CMD>` | Runs the tests of a Java project once and keeps which test ran which methods and read which files, in `.axiom/ran.json`. `axiom affected` then leaves out the tests that did not run a method whose body changed |
| `axiom cache-validate --samples <N> --depth <N>` | Breaks symbols on purpose, runs the project's own suite, and reports each test that really failed and that the blast radius did not select, and what each depth and `axiom affected` would have selected. `--symbol <SYM>` breaks that one instead of a sample. `--test-command <CMD>` is `cargo test --no-fail-fast` unless given; another suite is read from the JUnit XML reports it writes |
| `axiom cache-audit --path <DIR>` | Measures what a verdict cache would decide against what the blast radius selects, without caching anything or skipping any test. See [docs/verdict_cache_audit.md](docs/verdict_cache_audit.md) |
| `axiom bench --iterations <N>` | Measures how long one Rust evaluation takes on this machine: min, median, max, mean |
| `axiom demo` | Walks through one change as an agent makes it, against a seeded fixture in a temporary workspace, and prints how long each step took |
| `axiom swarm --agents <N> --ops <M>` | Runs the Tree-CRDT concurrency simulation |
| `axiom verify --symbol <SYM> --prompt <P> [--trusted-key K]` | Looks up the provenance record, checks the chain, and checks the signature against a signer you name |
| `axiom keygen --out <PATH>` | Generates an Ed25519 keypair for signing provenance records. Keep the private key outside any workspace you index |
| `axiom mcp-config` | Outputs ready-to-copy JSON configuration for AI IDEs |
| `axiom watch --path <DIR>` | Polls a cheap fingerprint of the tree and re-scans the tree when it changes |
| `axiom git-export` | Writes `.axiom/export.md` summarising the index and Merkle root |
| `axiom export-slsa [--symbol <SYM>] [--out <PATH>]` | Exports cryptographic provenance ledger attestations as in-toto / SLSA v1.0 statement JSON |
| `axiom git-hook [--install] [--verify] [--strict] [--trusted-key K] [--since REV] [--expect-head SEAL] [--slsa FILE]` | Installs the pre-commit hook, or checks the ledger of the nearest workspace and that nothing was cut from its end |
| `axiom dashboard [--symbol <SYM>] [--depth N] [--once] [--color auto\|always\|never]` | Agents' source writes and where they collided, the provenance ledger's chain, and with `--symbol` the paths from that symbol to each test it reaches. Redraws every 2 s in a terminal, prints one frame in a pipe |

---

## Running Tests

The suite is 851 test functions across 109 integration test files. 43 of those
are the end-to-end integration tests in `crates/axiom-cli/tests/e2e_test.rs`.
Windows runs 846 of the 851: `crates/axiom-vmm/tests/spawn_retry.rs` pins a Linux
`execve` race that has no Windows equivalent, so its three compile to nothing there, and
two tests about files behind a symbolic link are for Unix alone.
The counted figure is the one `docs_quote_the_real_numbers` pins, because it is
the same on every machine:

```bash
cargo test --release --all-targets
```

The gates CI runs on both ubuntu and windows are that command,
`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
`.github/scripts/concurrent_agents_check.py`, and `.github/scripts/quick_check.py`, which
compares `axiom quick` with Maven on a small project.

CI sets `AXIOM_REQUIRE_TOOLCHAINS`, which turns a missing toolchain into a
failure rather than a skip, so a green CI run means every evaluator recipe
really executed. It is left unset locally, so a developer without `kotlinc`
still gets a green suite.

### Six of the end-to-end tests, and what each one pins

* `test_e2e_agent_full_loop_over_mcp`: full multi-language scan, symbol query, evaluator error trap, self-healing, Tree-CRDT mutation, and provenance record.
* `test_e2e_disk_persistence_cross_instance`: cross-process `.axiom/index.json` save and load, using two server instances so persistence is exercised for real.
* `test_e2e_truth_preserving_assertions`: the real compiler catching panics and invariant failures, with a verdict returned only for code that ran.
* `test_e2e_java_production_vs_test_classification`: JUnit `@Test` versus production class filtering.
* `test_e2e_dynamic_merkle_root_uniqueness`: Merkle root determinism across AST deltas.
* `test_e2e_swarm_50_agents_concurrency`: 50 agents, 2,000 operations, 0 merge conflicts, replicas converged.

---

## Security and Provenance

Three properties hold for every evaluation, in every language:

* **A confined environment.** The child's environment is cleared and only an
  allowlist of names a toolchain reads is passed through. `AXIOM_SIGNING_KEY`
  and `AXIOM_SIGNING_KEY_FILE` are never passed, so evaluated code cannot reach
  the signing key.
* **A hard deadline.** Every evaluation is bounded by a wall-clock deadline
  (`AXIOM_EVAL_TIMEOUT_SECS`, default 30) that ends the whole process tree,
  grandchildren included, so a snippet that hangs cannot hold the session.
* **Artifacts cached, verdicts never.** A repeat evaluation of byte-identical
  source under the same toolchain reuses the compiled artifact, checked
  against its stored BLAKE3 digests, and still runs it, so a failing snippet
  fails again. `AXIOM_EVAL_CACHE=off` turns the cache off.
* **A content-addressed store.** The Merkle AST store is real and
  content-addressed, so a mutation produces a new root rather than overwriting
  the old one.

WebAssembly snippets additionally run inside wasmtime with a fuel limit, a memory
limit (`AXIOM_SANDBOX_MEMORY_LIMIT_MB`, 256 when unset), and no files, network
or environment to reach. What a module prints comes back in its report. The other languages run their real compiler or interpreter as an
ordinary child process with the axiom process's own privileges, which is what
makes their verdicts authentic runs of the code; reserve those tiers for code
you trust, or set `AXIOM_EVAL_NATIVE=off` to run WebAssembly only.

### The provenance record

`axiom_attest_commit` writes a record to `.axiom/attestations.json` tying five
things together: the prompt that asked for the change, the symbol it touched,
the check that verified it, two real Merkle roots (the CRDT tree and the AST
index of the code being attested), and when it happened. Every one of those is
covered by the record's seal, so editing any of them after the fact shows, to
anyone holding the ledger: the seal is over a digest of the prompt, which is in
the record, and not over the prompt, which is not. A record is only issued against a check that happened, passed, and
was about that symbol if it named one.

**There are three kinds of check, and the record says which it rests on.**

| Kind | What it means | Where it comes from |
|---|---|---|
| `sandbox` | Axiom compiled and ran the code itself | `axiom_eval_patch` |
| `executed` | Axiom ran the project's own test command and saw the exit code | `axiom_run_tests` |
| `reported` | An agent ran something and told axiom the outcome | `axiom_record_verification` |

Axiom vouches for the first two and repeats the third, and `axiom verify` says
which applies, so a reader always knows exactly how much a record establishes.

`axiom_run_tests` runs under the same confined environment and process-tree
deadline every evaluation gets, bounded by `AXIOM_TEST_TIMEOUT_SECS` (default
600, separate from the evaluator's). A command that exits zero having run no
test, which is what a misspelt filter does in most runners, is `NO_TESTS_RAN`
and cannot be attested.

### Who issued it

`agent_identity` is what the caller asked to be recorded as. It is hashed into
the seal and covered by the signature, so it cannot be edited after the record
is written, and on a signed record it is bound to the key that issued it.
`axiom verify` prints it and says which case applies. Control characters and
over-long values are refused where the value enters, so a name can never add
lines of its own to what `verify` prints.

Read a record back with:

```bash
axiom verify --symbol "auth::service::validate_token" --prompt "Tighten the guard"
```

A symbol nothing was attested for, or the right symbol with a prompt that record
was not issued for, exits non-zero and says which.

### Signing

The `seal` field is a BLAKE3 digest over the record's own fields, which makes
every record tamper-evident on its own. Signing adds authorship. Generate a
keypair and point axiom at it:

```bash
axiom keygen --out ~/.config/axiom/agent.key
export AXIOM_SIGNING_KEY_FILE=~/.config/axiom/agent.key
```

Records issued after that carry an Ed25519 signature over the whole record, its
symbol and the digest of its prompt included, so a signature cannot be moved
onto a different record, and editing or removing a stored one shows. A reader holding only the
public key can check who issued a record, from anywhere:

```bash
axiom verify --symbol "auth::service::validate_token" \
             --prompt "Tighten the guard" \
             --trusted-key ~/.config/axiom/agent.pub
```

Naming `--trusted-key` means a record must be signed by that key to count, and
a record signed by a different key, altered since it was written, or carrying
no signature exits non-zero and says which. Keep the private key outside any
workspace you index.

### The ledger is a chain

Each record names the seal of the record before it, and both the seal and the
signature cover that link, so removing or reordering a record is detected the
next time anyone verifies:

```
LEDGER ALTERED: chain breaks between record 0 and record 1: record 1 names
predecessor blake3_seal_0df065..., but the record before it seals as
blake3_seal_0147bb.... A record has been removed or reordered.
```

`verify` reports the chain alongside the record, and when `--trusted-key` was
given it only calls a record trusted on an intact ledger. To check a whole
ledger without any prompt, in a commit hook or in CI:

```bash
axiom git-hook --verify --strict --trusted-key ~/.config/axiom/agent.pub
```

That checks every record's seal, link and signature. Before 2026-12-24 it
compared the key a record names with the one given and did not check the
signature, so a ledger that only this command vouched for is worth checking
again. Records written before that date have seals over the prompt itself. They
still verify with `axiom verify --prompt`. This command cannot check them, so
with `--strict` or `--trusted-key` it fails on them, and otherwise counts them as
not checked and leaves them out of `--slsa`. Check each with its prompt, then
move the ledger aside to start a new one.

A chain cannot show that its last records were cut off, since nothing points at
them. When the ledger is committed, the command compares it with the one in
`HEAD` and fails unless every record there is still in it. In CI, where `HEAD`
already has the ledger that is checked, name what to compare with:
`--since origin/main`. The action in `.github/actions/axiom-gate` does that for a
pull request. Without git, keep the `Newest seal` that the command prints
where whoever writes the ledger cannot change it, and pass it as `--expect-head`
the next time.

---

## Further Reading

| Document | What it is |
|---|---|
| [docs/axiom_speed_comparison_report.md](docs/axiom_speed_comparison_report.md) | Measured latencies, with dates, machines and the commands to reproduce them |
| [docs/verdict_cache_audit.md](docs/verdict_cache_audit.md) | The verdict-cache measurement and what it found |
| [docs/axiom_security_framework.md](docs/axiom_security_framework.md) | The containment model, layer by layer |
| [docs/USAGE_GUIDE.md](docs/USAGE_GUIDE.md) | Machine-readable tool reference for an agent |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | How the crates fit together |
| [docs/SPEC.md](docs/SPEC.md) | The specification |
| [docs/plugin_installation.md](docs/plugin_installation.md) | Installing axiom as a Claude Code plugin |

---

## License

[PolyForm Noncommercial License 1.0.0](LICENSE). Any noncommercial purpose is
permitted, which covers personal study, research, hobby projects, and use by
charities, schools, public research bodies, and government institutions, whatever
their funding. Commercial use needs a separate licence.

For commercial licensing, contact peter.isberg@deversity.se
(pricing: <https://deversity.se/pricing.html>).

Note that PolyForm Noncommercial is a source-available licence, not an open
source one under the OSI definition, because it restricts the field of use.
