# AXIOM: AI Agent Machine-Readable Usage Guide
<!-- Target Audience: Autonomous AI Coding Agents, LLM Orchestrators, MCP Clients -->

---

## 1. Quickstart: Registering AXIOM MCP Server

To let an AI agent navigate code without cloning it and check a hypothesis without
a CI round trip, register the Axiom server in your agent configuration file:

### Cursor (`~/.cursor/mcp.json`) / Claude Desktop (`claude_desktop_config.json`)
```json
{
  "mcpServers": {
    "axiom": {
      "command": "C:/path/to/axiom/target/release/axiom.exe",
      "args": ["serve"]
    }
  }
}
```

Or run `axiom mcp-config` from the command line to generate this automatically.

---

## 2. Standard Autonomous Agent Development Loop

When developing or refactoring code, follow this 4-step workflow:

```mermaid
sequenceDiagram
    autonumber
    actor AI as AI Coding Agent
    participant MCP as Axiom MCP Gateway
    participant AST as Merkle AST Engine
    participant VMM as Evaluator (wasmtime, or the real toolchain)
    participant Ledger as Provenance Ledger

    AI->>MCP: axiom_query_symbol("auth::service::validate_token")
    MCP->>AST: Fetch AST Node + Signature
    AST-->>AI: Returns AST JSON (Dependencies, Range, Hash)

    AI->>MCP: axiom_get_blast_radius("auth::service::validate_token")
    MCP->>AST: Compute Reverse Transitive Call Graph
    AST-->>AI: Impacted tests, with the pruned percentage

    loop Test-Driven Hypothesis Validation
        AI->>MCP: axiom_eval_patch(snippet), else axiom_record_verification
        MCP->>VMM: Run the snippet in its own toolchain (rustc ~271ms median, javac slower)
        VMM-->>AI: CTOP JSON Report (Status: PASSED / FAILED + Hints)
    end

    AI->>MCP: axiom_apply_mutation(node_id, symbol, content)
    MCP->>AST: Commutative Tree-CRDT Merge (0 Merge Conflicts)
    AST-->>AI: New Merkle Root

    AI->>MCP: axiom_attest_commit(prompt, symbol, ctop_task_id)
    MCP->>Ledger: Record prompt, symbol and check together
    Ledger-->>AI: Provenance record, signed if a key is configured
```

---

## 3. MCP Tool Reference

Ten tools. Every response below is what the current build returns; the shapes
were captured from a running server rather than written from memory.

A tool that cannot answer returns an `error` field rather than a plausible
answer. That distinction is the point of most of what follows.

An answer is about the code as it is when you ask. Files edited, added or removed
since the last call are read again first, whoever changed them, so there is no
need to run `axiom scan` after an edit. Where that is not possible the answer is
from before the change, and carries a field that says so:

```json
"index_stale": {
  "reason": "this answer is from before these files changed, and C:/work/shop was indexed from a SCIP file, which only its indexer can make again. Run that, and 'axiom scan --scip' on the result",
  "changed_files": ["src/main/java/com/example/OrderService.java"],
  "changed_count": 1
}
```

Treat anything such an answer says about a file it names as unknown. The other
reasons are that nothing is indexed, `AXIOM_AUTO_REFRESH=off`, a tree that cannot be read, an index that
was scanned from a directory outside its workspace, which is not read again, and
an index written by an axiom from before this was recorded, where the repository could
not be read in its place. That one is in no git repository, or came from a SCIP file, and
one `axiom scan` settles it. In a git repository such an old index is not answered from:
the repository is read again, in memory, and the first change you record replaces the file.

**You need not scan first.** Started in a git repository that has no index, the
server reads the repository when the first question comes and keeps the result in
memory. The first change that you record writes `.axiom/index.json` at the top of
the repository, with all of it in there. Some servers have nothing to read: one that was
started outside of a repository, or in one that has the home directory in it, or with
`AXIOM_AUTO_REFRESH=off`. Their `axiom_search_regex`
returns an `error` that says so, and never `matches_count: 0`, and a symbol that is not
found comes with the same reason. In a tree with no language that axiom parses the text is
searched, and a symbol that is not found comes with that reason.

**In a git worktree, say so.** A server goes by the directory it was started in. A client can
give a subagent the server that it has already, or move on to a worktree itself, and the server
does not see that. So every tool takes `workspace`: the directory you work in, as an absolute
path. The call is then about the checkout around that directory, with an index, a ledger and a
command run of its own.

```json
{"symbol_path": "gate", "workspace": "C:/work/shop/.claude/worktrees/w1"}
```

While the repository has more than one checkout, each answer has a `workspace` with the one that
it is about. Look at it before you act on the answer. In a server that was started in the main
checkout, a call without `workspace` is then refused where the wrong checkout would do harm:
`axiom_apply_mutation` with `write_source`, `axiom_run_tests`, `axiom_quick_tests`, `axiom_affected_tests`,
`axiom_record_verification` and `axiom_attest_commit`. The refusal has the checkouts in
`workspaces`, and nothing was done. To work in the main checkout, name that one. A directory that is in no checkout of the repository is refused as well, and
nothing is read there. What counts is what git keeps of the checkouts, and not what the `.git`
of a directory says about itself. So one that was made with `git init --separate-git-dir` is
taken to be the only checkout. On Windows a path that is not on a drive, such as
`\\host\share\shop`, is refused before anything looks at it, because that would log you in
there. The share that the server was started on is allowed.

A prompt takes `workspace` as well, and its text names the checkout that it is about. A resource
takes none. It is about the checkout that the server was started in, and says which one that is
in `workspace` while there are several.

---

### 3.1 `axiom_query_symbol`

Look up one symbol.

* **Request**: `{"symbol_path": "auth::service::validate_token"}`
* **Response**:
  ```json
  {
    "symbol_path": "C:/work/src/lib.rs::validate_token",
    "kind": "function",
    "id": "node_2b4cc05ea97d",
    "hash": "2b4cc05ea97d276538c9650a9ba3942a743b681c46fe6f6980b072c05b2dd23c",
    "signature": "pub fn validate_token(token: &str) -> bool {",
    "docstring": null,
    "source_range": [42, 42],
    "dependencies": [],
    "source_text": "pub fn validate_token(token: &str) -> bool {\n    token.len() > 10\n}"
  }
  ```

`signature` is the declaration as it was read, and `source_range` is a
one-based inclusive line range in the file `symbol_path` names, so
`sed -n '42,42p' C:/work/src/lib.rs` prints it. A wrapped parameter list spans
several lines and the range covers all of them. `[0, 0]` means the parser
recorded no position, which is what a node inserted by hand through
`axiom_apply_mutation` has.

`source_text` is the symbol as its file reads now, from the declaration line to
the end of its body, found again in the file rather than taken from the index's
line numbers. Attributes, annotations, decorators and doc comments above the
declaration are not part of it unless the request sets `with_attributes`. It is what `axiom_apply_mutation` expects back
as `base_content` when it writes the file. When the symbol cannot be located,
because it was renamed or deleted since the scan, is declared twice under one
key, or has a body whose end the brackets do not show, `source_text_unavailable`
says which instead.

A shorter name resolves when it identifies exactly one symbol: `validate_token`
finds `pkg.Class::validate_token`, and `Gate#isOpen` finds the
`com.example.Gate#isOpen` a SCIP index holds. A name matching several returns the
candidates instead of picking one, under `error` and `candidates`.

The answer's `cas_ref` (`symbol@hash`) and `cas_uri` name the symbol as it was
just read, so another agent can be handed the exact version. Any tool, resource
or prompt that takes a symbol takes one of these, and refuses it as a hash
mismatch once the symbol has changed. The text is tried as a name first, so a
`#` inside a SCIP key is part of the name.

A missing, blank or non-string `symbol_path` is an error, not a lookup for the
empty string.

---

### 3.2 `axiom_get_blast_radius`

The tests that reach a symbol.

* **Request**: `{"symbol_path": "auth::service::validate_token", "max_depth": 1}`
* **Response**:
  ```json
  {
    "symbol": "C:/work/src/lib.rs::validate_token",
    "direct_tests": ["C:/work/src/tests.rs::test_auth_validation"],
    "impacted_tests": ["C:/work/src/tests.rs::test_auth_validation"],
    "tests_by_depth": { "1": ["C:/work/src/tests.rs::test_auth_validation"] },
    "total_tests_in_repo": 2219,
    "pruned_test_percentage": 98.56
  }
  ```

`max_depth` defaults to 1, which is direct dependents. Raising it was measured
and is usually not worth it: at depth 2 one symbol went from 57 impacted tests to
146 with no recall gain, and the overlap between the blast radii of unrelated
symbols rose from 0.00 to 0.19.

**Agent directive**: while you work, run the tests in `impacted_tests` rather
than the whole suite. That is direct references plus calls through an accessor
returning the type. Before the change is finished, run what
[`axiom_affected_tests`](#39-axiom_affected_tests) names: when `axiom cache-validate`
broke 20 symbols of this repository on 2026-12-27, drawn at random from those that no
earlier run had used, 15 of the changes made 214 tests fail. Depth 2 had named 8 of them
and `axiom_affected_tests` all 214. That is 15 changes to one Rust repository, so a miss
elsewhere is not ruled out.

`tests_by_depth` goes further than `impacted_tests` does. Depth 2 and beyond are
tests that reach the symbol through another function or class; they are surveyed
but left out of the answer, because including them costs more precision than it
gains. Read them when a change looks risky and widen `max_depth` to move them in.
The survey runs to depth 3 whatever `max_depth` is, so a symbol that no test
names directly still says where its callers are tested.

An empty `impacted_tests` means the index found no dependents. That is not the
same as nothing being affected: if the change matters, run the suite. It is the
usual answer for a private helper several calls below anything a test names:
check `tests_by_depth` before concluding nothing covers it.

This answers for one symbol and says what to run first. What may be left out at the
end is another question, and [`axiom_affected_tests`](#39-axiom_affected_tests)
answers that one.

### What the graph is built from

Two mechanisms, and which one applies depends on the language.

Java, Kotlin and Scala symbols are keyed by package, `pkg.Class::method`, with the types
around a nested one, `pkg.Outer.Inner::method`, and each method has edges of its own: what its code mentions, what the helpers, fields
and nested types it uses in the same file mention, and the types that its calls
return, so a test calling `ctx.sharedRaceConditionDetector()` still reaches
`RaceConditionDetector`. The name of a type means what the imports, the package and the
types around it say, and a full name in a string, as in `Class.forName("a.Gate")`, means
that type. A test also has what runs before and after it. A test
class is listed only when it runs tests the index does not have one by one: those
it inherits, or the cases of a ScalaTest or Kotest spec.

Rust, Python, TypeScript, JavaScript, Go, C and C++ symbols are keyed by file
path, `src/lib.rs::write_atomically`, and the edges come from call sites and type
mentions in comment-stripped source, attributed to the function they sit in
rather than to the file.

In Rust a name is looked up the way the compiler does, through `mod`, `use` and
`Cargo.toml`, so `Vec::new()` leads nowhere and `Gate::new()` to that one. A method
means the one of the type its value has, where the source says that type, and else each
that could be called there. Constants, type aliases, macros and what is declared in a
function are symbols as well, `src/lib.rs::parse::LIMIT`, and a test that starts the
program depends on its `main`.

In Go a name is looked up in its package and its imports, so `gate.New` means that
package's `New` and no other. A method means the one of the type its value has, where
the source says that type. A test is what `go test` runs, benchmarks, fuzz tests and
examples with an output included, and has `TestMain`, each `init` of its directory
and the suites it hands over.

A Python test is what pytest or unittest runs, `tests/test_gate.py::TestGate::test_opens`,
with what runs for it: the `setUp` of its class and of those above, the fixtures it
asks for, from its file or a `conftest.py`, and the automatic ones. A class is listed
as a test when it inherits some.

A test that a call or a macro declares is keyed by its titles, as its runner names
it: `src/cart.test.ts::cart::adds up` for `it('adds up')` in `describe('cart')`, and
`tests/gate.cc::GateTest.Opens` for `TEST(GateTest, Opens)`. What a `beforeEach`, a
`describe` or the top of the file does is charged to every test it is done for. A
title does not stand in for a symbol: `sum` means the function, also where a test
is called `sum`. A Kotlin test is keyed by the name between its backticks,
`com.example.GateTest::opens when it is deep`, and a ScalaTest or Kotest spec is one
test, its class.

Measured on this repository on 2027-01-02 with
`.github/scripts/blast_radius_stats.py`, 2860 non-test symbols against 851 tests at
depth 1: 681 symbols reach at least one test, and those select a mean of 6.3 and
a median of 3, pruning a mean of 99.3% and a median of 99.6%. Mean pairwise
Jaccard overlap between two symbols' answers is below 0.01. The 2,179 symbols that reach
no test are the honest answer for what nothing exercises directly, not a claim that
changing one is safe.

Figures taken before 2026-09-11 quoted a suite of 94 for this tree and a
population of around 700. Both were artefacts of the same defect: a Rust
function counted as a test only when its own name began with `test_`, so 210 of
this repository's own tests were indexed as ordinary functions, inflating the
non-test population and deflating the suite the percentages were taken against.
Recall moved the most: on 2026-09-11, with the fix, 289 of 498 symbols reached
a test, where 174 of 702 had.

The population those figures rest on is pinned by
`crates/axiom-cli/tests/docs_quote_the_real_numbers.rs`, so when the tree grows
past it the sentence above goes red and the sweep is re-run rather than the
numbers being edited to fit.

These figures move with the graph. Re-run the script rather than quoting them.

---

### 3.3 `axiom_eval_patch`

Compile and run a snippet.

* **Request**: `{"symbol_path": "auth::service::validate_token", "code_snippet": "fn validate_token(t: &str) -> bool { t.len() > 10 }\nassert!(validate_token(\"\"));"}`
* **Response (failure)**:
  ```json
  {
    "task_id": "eval_1f4",
    "engine": "tier1_wasi_cranelift",
    "status": "FAILED",
    "execution_duration_ms": 322.43,
    "passed_checks_count": 0,
    "failed_checks": [{
      "symbol": "validate_token",
      "error_type": "Panic/AssertionFailure",
      "expected": "Invariant expression == true",
      "actual": "thread main panicked at eval_main.rs:8:5: assertion failed",
      "hint": "Assertion expression evaluated to false during sandbox execution"
    }]
  }
  ```

The snippet has to bring everything it uses: the symbol names the language and
is not linked in, so a snippet about a function carries that function's source,
which is the `source_text` of a query. A Rust snippet with no `main` becomes the
body of one, and each function it declares without parameters is called.

The snippet is written out and run by the toolchain of the language the symbol
was indexed from, so expect a few hundred milliseconds rather than microseconds,
and real compiler errors for code that does not compile. Which toolchain ran it
is in `engine`.

| Language of the symbol | Toolchain | `engine` |
| --- | --- | --- |
| Rust | `rustc` with the edition that the symbol's `Cargo.toml` names, or 2024 without one, then the compiled binary | `tier1_native_rustc` |
| WAT or wasm snippet | wasmtime Cranelift | `tier1_wasi_cranelift` |
| Python | `python3`, else `python` | `tier2_native_python` |
| JavaScript | `node` | `tier2_native_node` |
| TypeScript | `deno`, else `tsc` then `node` | `tier2_native_typescript` |
| Go | `go run` | `tier2_native_go` |
| Java | `javac`, then `java -ea` | `tier2_native_java` |
| Kotlin | `kotlinc`, then `kotlin -J-ea` | `tier2_native_kotlin` |
| Scala | `scala` | `tier2_native_scala` |

Assertions are supplied where the language does not have them built in. A
JavaScript snippet gets `const assert = require('node:assert')` unless it already
asked for it. Java and Kotlin run with assertions enabled (`-ea`, `-J-ea`),
without which every `assert` is a no-op and a false one would look like a pass.
Scala needs no flag, because `Predef.assert` throws unconditionally; a recipe
copied from Java to Scala would carry a flag that does nothing, and one copied the
other way would lose one that decides whether a false assertion reports `PASSED`.
A TypeScript snippet gets nothing, because deno and tsc-then-node disagree about
how a module is reached: write a bare `throw` rather than importing
`node:assert`, which is TS2591 under `tsc`.

**This is not a sandbox for anything but WebAssembly.** Tier 2 invokes the real
compiler or interpreter with the privileges the axiom process holds, exactly as
the `rustc` tier always has. Set `AXIOM_EVAL_NATIVE=off` to refuse tier 2
outright. A command that has not finished after `AXIOM_EVAL_TIMEOUT_SECS`
(default 30) is killed and reported as `TIMEOUT`, so a snippet that never
terminates cannot hold the session open.

**A WebAssembly module exports its entry point as `run`**, taking and returning
nothing. It may import WASI preview 1, and it is given no files, network or
environment. What it prints is in the report's `stdout` and `stderr`. Its memory
is capped at `AXIOM_SANDBOX_MEMORY_LIMIT_MB`, 256 when unset.

**The compile step is cached; the verdict is not.** Byte-identical source under
the same toolchain and platform reuses the compiled artifact, and the report's
`compile_cache` field says so: `hit` when the artifact was restored and the
compiler skipped, `miss` when it was compiled and stored, absent for a language
with no build step or with `AXIOM_EVAL_CACHE=off`. A hit still runs the
artifact, so a failing snippet fails again; nothing is ever answered from a
stored verdict. Every stored file is checked against its recorded BLAKE3 digest
before reuse, and a mismatch is a miss. `AXIOM_EVAL_CACHE_DIR` moves the cache
(default `axiom-eval-cache` under the system temp directory) and
`AXIOM_EVAL_CACHE_MAX_MB` (default 512) caps it. Measured 2026-09-01 with
`axiom bench --iterations 20`: median 220 ms with the cache off, 125 ms on.

Three answers mean nothing ran, and none of them is ever `PASSED`:

* `EVALUATOR_UNAVAILABLE` with `UnsupportedLanguage`: the language has no
  evaluator at all.
* `EVALUATOR_UNAVAILABLE` naming the programs it looked for: the toolchain is
  not on `PATH`, or `AXIOM_EVAL_NATIVE=off`. A launcher that failed to fetch its
  own compiler lands here too, rather than being reported as `FAILED`, because a
  network error is not a verdict on your code.
* `EVALUATOR_UNAVAILABLE` with `AmbiguousSymbol` and a `candidates` list: the
  name matches several symbols, so which language to use is unknown. Name one.
* `EVALUATOR_UNAVAILABLE` with `CheckNotRun`: the snippet defines a check such as
  `def test_open():` and never calls it, which every toolchain here exits zero for.
  Call it at the end of the snippet. In Rust, `#[test]` functions are run for you.

Otherwise, run the project's own tests. Prefer `axiom_run_tests`, which runs
them and sees the exit code itself; fall back to `axiom_record_verification` when
you ran them some other way. `axiom_get_blast_radius` will name the tests.

A first evaluation on a cold machine can outlast the deadline: `scala` and
`kotlinc` fetch their compiler on first use, which took 187 s on a fresh CI
runner and was killed at 30 s and reported as `TIMEOUT`. Raise
`AXIOM_EVAL_TIMEOUT_SECS` for that first run.

**Agent directive**: on `FAILED`, read the hint and actual output before changing
the code. Keep the `task_id`, because a provenance record must name it.

---

### 3.4 `axiom_record_verification`

Report a check axiom did not run, so a provenance record can rest on it.

* **Request**: `{"task_id": "mvn_run_01", "passed": true, "command": "mvn test -Dtest=ConcurrencyRunnerTest"}`
* **Response**:
  ```json
  {
    "task_id": "mvn_run_01",
    "passed": true,
    "recorded_as": "reported",
    "note": "Axiom did not run this. The provenance record will say the outcome was reported by the agent, not observed by axiom."
  }
  ```

Use this when axiom could not run the check itself: a suite driven by Maven,
Gradle or a script, a run on another machine, a manual verification. An agent that
ran a project's own suite has checked something real and can say so. What it
cannot do is have that recorded as axiom's own observation, and the provenance
record keeps the difference visible.

Prefer `axiom_run_tests` where it applies. That one runs the command itself and
records the outcome as `executed`, which axiom can vouch for; this one records
`reported`, which it cannot. A `task_id` axiom ran itself is refused here, so a
run it saw fail cannot be reported over.

---

### 3.5 `axiom_apply_mutation`

Apply a Tree-CRDT mutation and persist the symbol.

* **Request**: `{"node_id": "node_auth_val", "symbol_path": "auth::service::validate_token", "content": "pub fn validate_token(t: &str) -> bool { t.len() > 10 }"}`
* **Response**:
  ```json
  {
    "status": "APPLIED",
    "new_merkle_root": "1a9dab4c9c1e3f13a9a206501457b6511de0f552df57039e9952559e81590366",
    "active_ast_nodes": 102,
    "crdt_op": { "Insert": { "node_id": "node_auth_val", "timestamp": { "agent_id": 31728, "time": 2 } } }
  }
  ```

Only the mutated symbol is written, under a lock, so an agent sharing the
workspace does not lose its work to this one. `symbol_path` may be a shorter
name for one symbol, and the answer carries the full one; a name several symbols
answer to changes none of them and returns its `candidates`. `node_id` defaults
to the symbol. When the op log was written and the index could not be, the
answer has an `error` and the status `INDEX_NOT_SAVED`: no other server sees the
change.

A symbol recorded this way is answered from the record until its source file
changes, after which the file is right. With `speculative: true` nothing is written: the change is held in this server's
memory (`STAGED`), and shows in its answers until the same symbol is sent with
`commit_staged: true` or `rollback_staged: true`. A rollback puts back the symbol
as it was before the first of the staged changes. A commit the op log could not
take leaves the change staged; one it took cannot be rolled back.

#### Writing the source file

By default a mutation changes axiom's own records, the index and the op log,
and no source file. With `write_source` it changes the symbol in its file too,
and this is the mode for several agents working on the same code. `edit` says
what to do:

| `edit` | Sends | Does |
|---|---|---|
| `replace` (default) | `base_content`, `content` | Writes the symbol's new text, merged with what changed there since |
| `insert_after` | `content` | Adds a symbol below this one, which stays as it is |
| `delete` | `base_content` | Takes the symbol out, with its attributes and doc comment |

* **Request**: `{"symbol_path": "validate_token", "write_source": true, "base_content": "<source_text as you read it>", "content": "<the whole symbol as you want it>"}`
* **Response**, written:
  ```json
  {
    "status": "WRITTEN",
    "symbol_path": "src/lib.rs::validate_token",
    "file": "C:/work/src/lib.rs",
    "lines": [42, 44],
    "merged_with_changes_since_read": true,
    "new_merkle_root": "...",
    "crdt_op": { "Insert": { "...": "..." } }
  }
  ```
* **Response**, refused, flagged `isError`:
  ```json
  {
    "status": "CONFLICT",
    "error": "CONFLICT: src/lib.rs::validate_token changed since you read it, on the lines you are changing. C:/work/src/lib.rs was not written.",
    "current_content": "<the symbol as the file holds it now>",
    "conflict_preview": "<both versions between <<<<<<< LOCAL and >>>>>>> REMOTE markers>",
    "how_to_resolve": "..."
  }
  ```

`base_content` is required to replace a symbol. The symbol is found again in the file as it reads
now and your change is merged with whatever changed there since you read it:
edits to different lines are both kept, in the order the lines already had, and
edits to the same lines, or an insertion touching another agent's edit, are
refused with the file untouched. Writing `content` as sent would put back every
line another agent changed in between, which is the loss this exists to
prevent. On `CONFLICT`, make your change to `current_content` and send it again
with `current_content` as the new `base_content`. A write that was merged has
the symbol as it reads now in `merged_content`.

Changes to different lines can still not belong together, and those are a
`CONFLICT` too, with the name it is about in `error`:

- one renames or removes a variable or a parameter, and the other adds a line
  that uses it
- both declare a variable of the same name in one block. Where the language
  allows a second one, as Rust and Python do, only if a line of the one would
  get the value of the other

To change what is written above the declaration, set `with_attributes` on the
query and on the write. Both texts then start at the attributes, decorators and
doc comment. A comment set apart by a blank line is not taken for the symbol's
own, except Rust's `///`.

A deletion always takes those along, since left behind they would belong to the
next symbol. So its `base_content` is what a query with `with_attributes`
returns, and anything else is a `CONFLICT` whose `current_content` is what would
go. It answers `DELETED`. Ask for the blast radius first: afterwards nothing is
left to ask about.

`insert_after` adds `content` as you indent it, and answers with the new symbol's
key as `symbol_path`. Two agents adding different symbols in the same place both
get theirs in. A symbol the file already declares is refused, so a request sent
twice adds it once. If somebody else added one of that name meanwhile, use
theirs or give yours another name.

No edit may change what the rest of the file declares. Text whose brackets do
not close each other, whose comment runs on, or that takes a neighbour out of its
class is refused with the file untouched. A replacement under a new name is a
rename, and the answer lists what it declares in `now_declares`; the callers are
yours to change.

Writes to source files are serialised per workspace, so a second writer always
merges against the first one's result. Every outcome, `CONFLICT` included, is
appended to `.axiom/source_writes.jsonl` with the caller's `agent_identity`
(checked where it enters, as for attestations), which is what `axiom dashboard`
shows. The file keeps its line endings. `write_source` cannot be combined with `speculative`, `commit_staged` or `rollback_staged`.

#### What other agents hear

One agent gives a function another parameter while another adds a call to it as
it was. These are two symbols, so nothing is merged and nothing refused: whoever
changes a function often means to change its callers next. Both are told instead,
once, each what it cannot know:

| In the answer | Of | Says |
|---|---|---|
| `used_elsewhere` | the write that changed or deleted a declaration | who uses it, and was not changed with it |
| `others_changed` | any tool, to an agent that wrote something with `write_source` | what its code uses and somebody else has changed |

```json
{
  "status": "WRITTEN",
  "others_changed": {
    "why": "Somebody else changed what code of yours goes by. ...",
    "count": 1,
    "declarations": [{
      "symbol": "src/lib.rs::helper",
      "was": "pub fn helper(n: u32) -> u32",
      "now": "pub fn helper(n: u32, by: u32) -> u32",
      "used_in": ["src/lib.rs::cart"]
    }]
  }
}
```

`now` is `null` for what was deleted, with `moved_to` when the same declaration
turned up elsewhere, and `changed` says when it is what is inside of a type.
`undone` names what an agent wrote and somebody else has put back as it was. A
change that an editor made counts as well. An answer names 20 of them; `count` is
how many there are.

What to know about it:

- The code does not fit together until somebody acts on it. Look at what
  `used_in` names, and change what does not fit any more.
- An agent hears it with its next call. One that makes no more calls hears
  nothing, so make one before you say that you are done.
- Agents that share a server are told apart by `agent_identity` only. Give one
  with every write.
- It goes by declarations. A function that does something else under the same
  declaration is not told, and neither are the fields of a class.
- It is kept in memory, for as long as the server runs.

---

#### Writing a TypeScript snippet

Nothing is injected, and the two recipes do not offer the same environment, so a
snippet has to bring assertions that need neither an import nor an ambient type
declaration:

```ts
const n: number = 1 + 1;
if (n !== 2) { throw new Error(`expected 2, got ${n}`); }
```

`import assert from "node:assert"` is not portable here. It runs under deno and
is a type error under `tsc`, which has no `@types/node` installed, so the same
snippet passes on one machine and comes back as a compilation error on another.
A thrown error exits non-zero under both, which is what the report reads.

---

### 3.6 `axiom_attest_commit`

Record the provenance of a change.

* **Request**: `{"prompt": "Fix the token length invariant", "symbol_path": "auth::service::validate_token", "ctop_task_id": "eval_1f4", "agent_identity": "claude-code"}`
* **Response**:
  ```json
  {
    "symbol_path": "auth::service::validate_token",
    "verified_by": "sandbox",
    "verification_detail": "axiom sandbox, engine tier1_wasi_cranelift",
    "ctop_proof_hash": "eval_1f4",
    "parent_merkle_root": "merkle_root_prev_77a1",
    "commit_merkle_root": "merkle_root_1a9dab4c",
    "prompt_digest": "blake3:94acb43d669d4517402dbc86ce8fe36a0b1c17e18a41f0cfab306d09e53943b3",
    "previous_seal": "blake3_seal_v2_0147bb",
    "seal": "blake3_seal_v2_26ba03bb",
    "signature": "ddcc139ce344",
    "public_key": "2c37bfc05ad1",
    "agent_identity": "claude-code",
    "timestamp": "2026-08-21T01:24:03Z"
  }
  ```

`ctop_task_id` must name a check this server performed or was told about. A task
it has no record of, or one that failed, is refused with an `error` explaining
which of the two paths to take. So is a check that named a different symbol, and
a test run whose symbol has been edited since: the code as it is now is not the
code those tests saw. The attributes or annotations above it count as part of it. For a run that named no symbol, an edit anywhere in the symbol's file since
it started counts. A symbol the index does not hold has no file to compare, and its
`verification_detail` says so.

What the symbol calls was tested along with it. When that is not what it was when
the run started, because another agent changed it for instance, the record is
issued and `verification_detail` ends in `what the symbol uses has changed since`
with what it was. Run the tests again if the record is to be about the code as it
is now.

`symbol_path` in the record is the symbol's full key, whatever shorter name the
request used. `axiom verify` takes either, and refuses a shorter name that several
symbols answer to, recorded or only indexed.

`seal` is a BLAKE3 digest over every other field but `signature`, so it shows,
without the prompt, that the record is unaltered, and nothing about who wrote it.
A seal without `v2` is from an older axiom and was made over the prompt itself:
only `axiom verify --prompt` can check that one. `signature` and `public_key` are present when a
signing key was configured through `AXIOM_SIGNING_KEY_FILE`. `previous_seal`
chains the record to the one before it, so removing a record from the ledger is
visible.

`agent_identity` is what you ask to be recorded as. Axiom stores it and does not
check it, so on its own it is a claim: any caller able to reach the server can
send any name. What makes it worth recording is that it is hashed into `seal`
and covered by `signature`, so it cannot be edited after the fact, and on a
signed record it is bound to the key that issued it. Omit the field and the
record reads `unattributed`, which is the honest answer when nobody named
themselves. It must be printable single-line text of at most 128 characters;
`axiom verify` prints it as one line, and a value carrying a newline could add
lines of its own to that output. Anything else is refused rather than trimmed.

`verified_by` is `sandbox` when axiom compiled and ran the code, and `reported`
when an agent ran something else and said so. Do not present the second as the
first: axiom vouches for what it ran and is repeating what it was told.

---

### 3.7 `axiom_search_regex`

Search the text of every file in the tree, falling back to symbol names. That includes
files no parser here reads, such as `pom.xml`, a workflow, a `Dockerfile`, Markdown or
GDScript. Matches in indexed source come first, then the others by path.

* **Request**: `{"query": "new CyclicBarrier", "mode": "literal", "max_results": 20}`
* **Response**:
  ```json
  {
    "query": "new CyclicBarrier",
    "mode_requested": "literal",
    "mode_applied": "literal",
    "matches_count": 20,
    "matches": [{
      "match_kind": "text",
      "file_path": "C:/work/src/test/java/DetectorRegistrationRaceTest.java",
      "line_number": 163,
      "line_content": "CyclicBarrier barrier = new CyclicBarrier(2);"
    }],
    "more_matches": true
  }
  ```

`more_matches` is there when more lines match than `max_results`. A line of more than
300 characters is cut around the match, with `…` where something is missing.

**The matches need not be all there are.** Unless `more_matches` is there, an answer names what
was in the tree and was not searched, 20 names of each at most:

| Field | What it names |
| --- | --- |
| `directories_not_searched` | The names of hidden directories such as `.claude`, except `.github`, `.gitlab`, `.circleci`, `.cargo` and `.mvn`, and of directories of dependencies and build output (`node_modules`, `build`, `dist`, `target`, `vendor`). The most frequent name comes first |
| `withheld_files` | Files that are there to hold a secret (such as `.env`, `.npmrc`, `credentials.json`, `secrets.yaml`, `.tfstate` and `.pem`), or that are no source code and have a private key in them |
| `too_large` | Text files of more than 8 MB |

Before you rename something everywhere, look in those with another tool. An answer with no match
also says how much was looked at: `searched_files` is the number of files, and `not_searched`
says in words what is left out in any tree. Beside the above that is what `.gitignore` names,
binary files and links to files that are no source code. What a link leads
to is searched under its own name, if it is searched at all. Source code is searched under the
name of the link as well, and a link that gives a file with a secret the name of source code
is not read. With an index that does not say which other files there are,
`not_searched` says that too. Use another tool for all of these before you conclude that a text
is nowhere.

A search goes line by line. A literal query with a line break in it is refused, since it would
be found nowhere.

`mode` is `literal` by default, so `.` and `(` match themselves. `regex` compiles
the query as a pattern; `auto` uses regex only for a query containing something
meaningless as literal text. The mode actually applied comes back, so a caller
can check what it got. An invalid pattern is refused rather than retried as a
literal.

`match_kind` is `text` for a hit on a line of source and `symbol` for a hit on a
symbol name. A symbol hit has no line, so `line_number` is `null` rather than a
fabricated 1.

---

### 3.8 `axiom_run_tests`

Run the project's own test command, so a provenance record can rest on a check
axiom watched happen.

* **Request**: `{"command": "cargo test --test e2e_test search_modes", "task_id": "run_01", "symbol_path": "crates/axiom-ast/src/lib.rs::AstIndex::search"}`
* **Response**:
  ```json
  {
    "task_id": "run_01",
    "status": "PASSED",
    "passed": true,
    "tests_executed": 2,
    "recorded_as": "executed",
    "command": "cargo test --test e2e_test search_modes",
    "stdout": "...last 40 lines...",
    "stderr": "",
    "note": "Axiom ran this command and observed its exit code. A provenance record issued against this task will say the outcome was executed by axiom."
  }
  ```

`command` is required; `task_id` is generated if omitted. With a `symbol_path`,
the run can be attested for that symbol only, and only while its source is what
it was when the tests started. Leave it out when one run covers several symbols;
the record then says that none was named.

**A command that succeeds without running a test answers `NO_TESTS_RAN`** and
records nothing, because a filter with a typo in it exits zero in most runners.
`tests_executed` is read from the summary that cargo, go, pytest, unittest,
Maven, node, deno, vitest or ctest printed, and skipped tests are not in it. It
is `null` when the output gives no number, as `go test` without `-v` does not, and
the record says that too.

In a Java project that Maven builds, [`axiom_quick_tests`](#310-axiom_quick_tests) has a first answer
sooner. It is not recorded, so run this one at the end.

**Build the command from what `axiom_get_blast_radius` named**, so only the
affected tests run. That is the whole point of pairing the two:
`cargo test --test e2e_test search_modes`, `pytest tests/test_gate.py::test_is_open`,
`mvn -pl mod test -Dtest=TelemetryEventBufferTest`.

The command runs in the workspace root under the same confined environment every
evaluation gets, so it cannot read the signing key, and it is killed along with
everything it started if it outruns `AXIOM_TEST_TIMEOUT_SECS` (default 600,
separate from the evaluator's `AXIOM_EVAL_TIMEOUT_SECS`). Only the last 40 lines
of each stream come back.

A non-zero exit is recorded as a failed check, and attesting against a failed
check is refused.

**This is the middle of the three verification kinds.** `sandbox` means axiom
compiled and ran the code itself; `executed` means axiom ran your command and saw
the exit code; `reported` means an agent said so. Prefer this over
`axiom_record_verification` whenever axiom can run the command, because a record
resting on `executed` carries an observation and one resting on `reported`
carries a claim.

### 3.9 `axiom_affected_tests`

Every test that a change can make fail, so that the others can be left out.

* **Request**: `{"since": "main"}`
* **Response**:
  ```json
  {
    "since": "9d808ce0641b2c208d21e13a8504388c2b994680",
    "changed_files": ["src/lib.rs"],
    "changed_symbols": ["src/lib.rs::price"],
    "changed_symbols_total": 1,
    "affected_tests": ["tests/cart.rs::total_adds_the_postage"],
    "affected_tests_total": 1,
    "tests_in_project": 2,
    "run_everything": false,
    "run_everything_because": [],
    "commands": ["cargo test -p shop --test cart -- total_adds_the_postage"],
    "tests_without_a_command": [],
    "changed_and_untested": [],
    "assumed_not_read_by_a_test": []
  }
  ```

The change is all that is different between the revision and the files as they are
now: committed, staged, neither, and files git does not know yet. `since` defaults to
`HEAD`, which is what is not committed. A branch is compared with the commit where it
left `main`, so what others did there meanwhile is not counted.

**What it follows.** Every changed line belongs to a symbol, or to none, and then it
stands for the whole file. From there it goes as far as the graph does, with no depth.
What was removed or renamed is followed in the code from before. An `import` counts
for the names it brings in, and in Rust and Go a name that means something else since
the change is a change in each place that uses it. A test that reads files of the
project by a path it puts together is always run, as one that starts at `user.dir`,
`__file__` or `Path.of("")`. In Java, Kotlin and Scala one that opens a path of its module, as
`Path.of("src/main/java")`, is run when something changed there, and with
`target/classes` or `build/classes` when something changed that is compiled to there.
Tests that use ArchUnit, Spring Modulith or Konsist are always run.

Some code runs and is called by nobody, so it counts for the tests that make it run:

* what a file of Python, JavaScript, TypeScript or Go does while it is loaded, for every
  test that loads it, however far away. That includes `conftest.py`, the settings and
  apps of Django, the set-up files in the configuration of vitest, jest and mocha, and a
  program that a test starts by its name;
* what a decorator hands to an object, such as `@app.route` of Flask, for every test that
  loads the file;
* what has an annotation in Java, Kotlin or Scala, for every test that starts a container:
  Spring, Quarkus, Micronaut, Arquillian or Weld. A class that has tests in it only counts
  when its annotation makes a bean of it, such as `@TestConfiguration`;
* what `META-INF/services` or a `module-info.java` provides, for whoever uses the service. A
  service file in `src/test/resources` counts for the tests of that module, and for those of
  the modules whose Maven or Gradle build takes its test resources in;
* an annotation processor, however it is registered, for who has something with one of its
  annotations, for who names a class that is not in the tree, as what it generates is not, and for
  who starts a compiler. One that does not write its annotations down as strings in
  `@SupportedAnnotationTypes`, or that writes resources or other files, counts for all tests of
  the JVM, and so does a processor of KSP.

In Java a changed method is for the tests that get to its class and on the way say its name: whoever calls
`gate.open()`, and not whoever has a `Gate`. All who have the class count where something can run the method without
saying its name: a constructor, a method with an annotation, one that overrides a method of a library, and a getter,
where the project has Jackson or something else that reads properties. Whoever calls methods by reflection, reads a
class file, or gives a test class to JUnit counts for all that it has the class of. A name in a string, and in the XML, YAML and
properties files and the templates of the project, counts as said. Kotlin and Scala go by the class.

In Python a name is followed by the imports of its file. Where those do not say what it is,
as for a method of a parameter, it stands for everything that is called so. A helper in a file for
tests counts for the tests that can load that file: those that import it, those below a
`conftest.py`, and those that load something without saying what, as `import_module(name)` does.
`__file__` does not make a test one that is always run when it only says where modules are
(`sys.path.insert`), runs its own file (`pytest.main([__file__])`) or goes to a file that is named
there and is no source.

In JavaScript and TypeScript a test is only listed when it can load a changed file, by its
imports, a set-up file, a mock or a path in a string. That needs the `package.json` that
declares the packages. A test goes by the names in the code, and is listed more often, when
what it loads is not written down: an `import()` of a path that is put together, a glob, a
program or a server that it starts, a browser.

**When it cannot tell, it says so.** `run_everything` is true, `run_everything_because`
has the reasons, and `commands` runs the whole suite. The reasons are a manifest, a lock
file or another part of the build; a file that is neither source nor documentation and
that no source names, or that a framework finds by itself, as `application.yml`; source in a language that is not read or in a directory that is
skipped; code in no symbol of a file that has none; a pytest hook; and a changed symbol
that nothing leads from to a test. That last one can mean that it has no test, or that
something runs it that the code does not show, as a template or a name in a string does.
Rust, Go and C leave less room for that, so there it is only a reason when a program's
`main` uses the symbol. The tests that are known to be reached are still listed, because
they are worth running first.

* `commands`: run them as they are, with `axiom_run_tests`. They cover cargo, pytest,
  go, Maven, Gradle, vitest, jest, mocha, Playwright, jasmine and `node --test`. In a
  project with more than one runner for scripts, each test file goes to the one it imports,
  and to Playwright when it is in the `testDir` of its configuration. Each
  starts the build that the test is a part of, which in a repository with several is not
  always the one at the top: a `pom.xml` that no other names as a module, a Gradle build
  with its own settings, a crate that the workspace leaves out. The builds with a changed
  file in them come first. Another one may use what was installed of your code and not
  what you changed, so install it before you run those. Where a command would name more
  than 50 tests and at least half of a build, it runs all of it.

  Java, Kotlin and Scala tests are named by their outermost class, whatever its file is
  called. In Gradle each project is told its own, `./gradlew :core:test --tests GateTest`,
  since a project that is given a name it does not have ends the build. A source set beside
  `src/test` is run by the task of its name where a build file mentions that name. In Maven
  a class called `IT*`, `*IT` or `*ITCase` is for Failsafe, and gets a `mvn verify` of its
  own with `-Dit.test=`, where a `pom.xml` says that Failsafe runs in that module.
* `tests_without_a_command`: tests that no known runner has, which is all of C and C++,
  Java that neither Maven nor Gradle builds, and those whose name, or that of their file,
  has anything in it but letters, digits, spaces and `_-./:=@+,[]()`, since that may not be
  safe in every shell. An integration test of Maven without Failsafe and a Gradle source
  set that no build file mentions are listed here too, and `without_a_command_because` says
  so. It is only there then.
* `shown_in_part`: only there when a list was cut, with how many it really has. The lists
  end at 100, and `commands` at 40; `axiom affected --format commands` prints them all.
* `changed_and_untested`: changed symbols that no test leads to. A green run says nothing
  about them. Where one may still be run by a test, everything is.
* `assumed_not_read_by_a_test`: what changed and is there for people or for a tool, as documentation, the
  settings of an editor, an agent, a CI service or a static analysis, and source in which nothing but
  comments is different. No test names them, so they were left out. A test that reads
  the sources or the directory of the documents is run.

**What it does not see.** It reads the code as it is written. A test that gets to the
code by a name put together at run time, through a network, a database or a program that
something else built does not show up. Keep a full run on the main branch, where it
costs nobody a wait.

#### With a recorded run (Java)

In Java a method that most of the program calls leads to most of the suite, and no reading of
the code can say less. A run can:

```bash
axiom record --test-command "mvn test -DreuseForks=false"
```

This runs your own command once, with everything committed, and keeps in
`.axiom/ran.json` which test ran which methods and opened which files of the project. A test
that failed stopped early, so it counts as one that nobody saw: the classes are taken from
the reports that Surefire and Gradle write, and when the command fails and no report says
where, nothing is kept. `-Dmaven.test.failure.ignore=true` or `--continue` lets the modules
behind a failure run as well. It works by an agent that each JVM below it loads through
`JAVA_TOOL_OPTIONS`, so no build file changes; it needs a JDK of 11 or later. After that
`axiom_affected_tests` uses it by itself:

* **A changed method body** is only for the tests that ran that method. Everything else, a
  signature, a field, an import, a new method, another language, goes by the code as
  before, and so does a test that the recording has not seen, such as one with a tag that
  was left out. A body that nothing in the code leads to is for those that it has not seen,
  and no reason to run everything.
* **A test that ran or read what changed is added**, also when nothing in the code leads to
  it: by reflection, or because it reads the sources by a path.

The answer then has `recording`, with the commit it is of (`at`), `tests_left_out` and
`tests_added`, or `not_used` with the reason. It stays right as commits are added, because
all that changed since is taken into account, and it says less with each of them. When the
build changed since, it cannot say anything until the next recording, so make one where the
whole suite runs anyway, on the main branch, and hand the file on as a build artifact or in
a cache. One that is committed is not used: whoever sends a change could send a recording
along that says no test runs it.

What a JVM ran is charged to each test that ran in it, and to the test that started it.
So the recording tells apart what your build runs apart: with one JVM for all tests it says
nothing. Surefire has `-DreuseForks=false` for a JVM per test class, unless the `pom.xml`
says otherwise, and Gradle `forkEvery = 1`, with `--no-daemon` so that the JVMs are below
the command. What was killed before it could write is taken to have run everything.

Two things it cannot know: a method that a test runs only now and then, by a race or by
chance, and a child process that is started without the environment. The first is rare but
real: two recordings of the same commit of async-test-lib, whose tests are about races,
had 117,668 and 117,631 pairs of a test class and a method it ran, and 63 pairs were in
only one of them (2026-12-27).

---

### 3.10 `axiom_quick_tests`

Run tests of a Java project without its build, for a first answer while you work. Maven compiles
a whole module for one changed line. This compiles what changed and what uses a declaration that
changed, and runs the tests in a JVM that is started as the build started it.

* **Request**: `{"tests": ["PriceTest", "CartTest"]}`, or `{}` for the tests that the change can
  make fail
* **Response**, for a change to the body of `Price.total`:
  ```json
  {
    "signal": "RED",
    "tests_passed": 7,
    "tests_failed": 6,
    "tests_skipped": 1,
    "failures": [{
      "test": "app.CartTest::sums",
      "why": "java.lang.AssertionError: expected:<375> but was:<225>\n\tat org.junit.Assert.fail(Assert.java:89)..."
    }],
    "runs": [{
      "ran_by": "axiom",
      "seconds": 5.4,
      "the_build_took": 12.3,
      "compiled": ["core/src/main/java/shop/Price.java"],
      "confirm_with": "mvn test -pl \"app,core\" -am \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest=CartTest,OtherTest,PriceTest\""
    }],
    "note": "A first signal, and no verdict: tests ran, no other check of the build did, and nothing was recorded. Run confirm_with by axiom_run_tests before you rely on it."
  }
  ```

| `signal` | What it means |
| --- | --- |
| `RED` | A test failed, in `failures`, or source does not compile, in `does_not_compile` |
| `GREEN_SO_FAR` | Every test that was asked for ran and passed. It is a reason to go on, and no `PASSED` |
| `NOT_ESTABLISHED` | Nothing failed, and some of it did not run. `not_run` names the classes and why |

**It is no verdict.** Nothing is recorded, and there is no `task_id` to attest. Before you say that
you are done, run `confirm_with` by `axiom_run_tests`.

**The first call runs the build**, to learn from it, and so does each one where this cannot know the
answer. `why_the_build` says why: a `pom.xml` or a library changed, the classes of the build are not
what the compiler alone makes of the source, as with Lombok, a test has a tag that no run of the
tests was seen for. `next_time_the_build_again` is there when nothing could be kept, as when the
tests are given something that may be a secret, by its name or as `password=` in an address. No file of the project is changed for that, and `target` is only written
by your build. What was learned is in `.axiom/quick`, which can be deleted at any time.

* `tests`: names as Maven takes them: `GateTest`, `shop.GateTest`, `Gate*`, `GateTest#opens`.
  Without it, those that the change since `since` (`HEAD`) can make fail, in the build of what
  changed. Past 50 classes only the nearest ones run, and `beside_these` says how many there are more.
* `test_command`: what to run when the build is needed, in place of `mvn test` for these classes.
* `not_checked`: what the build refuses beside errors and was not looked at, such as
  `-Xplugin:ErrorProne` or `-Werror`. The build can be red for that where this is green.
* A class that your build does not run, as one that Surefire passes over for its name, is not run
  here either. The build is asked once, and again when the class changes.
* A class that can read `target` is left to the build, since what is in there is from before the
  change. So are integration tests of Failsafe, and classes in a build of Gradle.

Maven with Surefire is known, and JUnit 4, 5 and 6, with a JDK of 11 or later. Gradle, TestNG, Kotlin
and modules with a `module-info.java` are not.

`axiom quick` is the same on the command line. `--plan` runs nothing and says what would be
compiled and run, or why that needs the build. `--check` runs the build as well and fails when it
says something else. Do that once in a project before you trust it there.

In async-test-lib one changed line and 64 tests took a median of 9.2 s over five files, and 113.7 s by
`mvn test` (2027-01-02, a busy machine). In three projects 80 answers were compared with Maven's after
random faults. 2 were green where the build was red, both for the same parameter that Error Prone refuses, and
`not_checked` named it.

---

## 4. CLI Reference Commands

| Command | Purpose |
|---|---|
| `axiom serve` | Starts the native MCP server over `stdio` (JSON-RPC 2.0) |
| `axiom eval --symbol <SYM> -c <CODE>` | Compiles and runs a snippet in the symbol's own language, exiting non-zero if it fails or if nothing could be run. Not a sandbox outside WebAssembly |
| `axiom symbol --path <SYM>` | Queries AST node metadata and type signatures |
| `axiom blast-radius --symbol <SYM> [--depth N] [--format text\|json\|dot]` | The tests that can reach a symbol, and the percentage pruned. `json` is the whole answer with its causal paths; `dot` draws those paths for Graphviz, `\| dot -Tsvg > radius.svg` |
| `axiom affected [--since REV] [--format text\|commands\|json]` | Every test that the change since a git revision can make fail, and the commands that run them, or what makes a full run necessary. `--format commands` prints the commands alone, for a script. `HEAD`, the default, is what is not committed yet; `main` is the whole branch |
| `axiom quick [--tests NAMES] [--since REV] [--plan] [--check] [--test-command CMD] [--format text\|json]` | Runs tests of a Java project without its build, for a first answer in seconds. Without `--tests`, those that the change can make fail. Exits non-zero unless every one ran and passed. `--plan` says what would be compiled and run, and `--check` runs the build as well and compares. See [3.10](#310-axiom_quick_tests) |
| `axiom record --test-command <CMD>` | Runs the tests of a Java project once and keeps in `.axiom/ran.json` what each of them ran and read, for `axiom affected` to leave out more. See [3.9](#39-axiom_affected_tests) |
| `axiom cache-validate --samples <N> --depth <N>` | Breaks symbols on purpose, runs the project's own suite, and reports each test that really failed and that the blast radius did not select. Tests that fail without a change are left out. Ends with a table of what each depth and `axiom affected` would have found, and how many tests they select. `--symbol <SYM>`, more than once if need be, breaks that one instead of a sample. `--test-command <CMD>` is run by a shell. Which tests failed is read from cargo's output and from the JUnit XML reports written below `--path`. Surefire and Gradle write them, so `mvn test` will do, with `--fail-at-end` where there are modules. For pytest it is `python -m pytest --junitxml=report.xml --continue-on-collection-errors`: without the last one, a change that keeps one module from loading ends the run before any test. A command that fails and names no test is counted apart, since that may have been a compiler |
| `axiom cache-audit --path <DIR>` | Measures what a verdict cache would decide against what the blast radius selects, without caching anything or skipping any test |
| `axiom bench --iterations <N>` | Measures how long one Rust evaluation takes on this machine, reporting min, median, max and mean |
| `axiom demo` | Walks through query, blast radius, evaluation and record on a fixture in a temporary workspace, and prints how long each took |
| `axiom swarm --agents <N> --ops <M>` | Runs multi-agent Tree-CRDT swarm simulation |
| `axiom verify --symbol <SYM> --prompt <P> [--trusted-key K]` | Looks the provenance record up, checks the chain, and checks the signature against a signer you name |
| `axiom keygen --out <PATH>` | Generates an Ed25519 keypair for signing provenance records. Keep the private key outside any workspace you index |
| `axiom git-hook --verify [--strict] [--trusted-key K] [--since REV] [--expect-head SEAL] [--slsa FILE]` | Checks every seal, link and signature in the ledger of the nearest workspace and prints which file that was. Fails when a record that `HEAD` (or `--since`) has, or the record with the seal of `--expect-head`, is gone |
| `axiom mcp-config` | Outputs ready-to-copy JSON configuration for AI IDEs |
| `axiom scan --path <DIR>` | Scans and indexes a real codebase into the Merkle AST store. Follows the tree's `.gitignore` files; a `.ignore` file overrides them. A linked git worktree below the tree is left out |
| `axiom scan --scip <FILE> --path <DIR>` | Ingests a precise SCIP index instead of the heuristic scan |
| `axiom search --query <STR> [--mode literal\|regex\|auto]` | Text search across the repository, files without a parser included. Literal by default |
| `axiom watch --path <DIR> [--interval-ms N] [--once]` | Re-indexes the tree when it changes, polling a cheap fingerprint between scans |
| `axiom git-export` | Writes .axiom/export.md summarising the index. It does not touch git |
| `axiom dashboard [--symbol <SYM>] [--depth N] [--once] [--color auto\|always\|never]` | Agents' source writes and where they collided, the provenance ledger's chain, and with `--symbol` the paths from that symbol to each test it reaches. Live in a terminal, one frame in a pipe; see [the dashboard](#the-dashboard) |

### The dashboard

`axiom dashboard` puts what agents did to the workspace on one screen. In a
terminal it redraws every 2 seconds (`--interval`) until Ctrl-C, reloading the
index when a scan rewrites it; in a pipe, a file or an agent's shell, and with
`--once`, it prints one frame without colour. It is as wide as `COLUMNS`, else
100 columns, between 60 and 160. Three agents on one function, a ledger with a
record cut out of it, and `--symbol helper --depth 2`, at `COLUMNS=110` (the
path and the ages are illustrative):

```text
 axiom  /work/shop                                                                  18:25:23
 6 symbols · 2 tests · root 838af721ef50 · index scanned 4m ago

WRITES  4 agents · 3 writes landed · 1 symbol contended · 1 conflict, 1 change not landed
  ● src/lib.rs::parse  dave  1 written  2m ago
  ● src/lib.rs::target  not landed: bob  alice, bob, carol  1 written, 1 merged, 1 conflict  1m ago

LEDGER  3 records · chain breaks at #2 · none signed · 3 reported
  ✓ #1  target  reported  unsigned  alice  9m ago
  ✗ #2  target  reported  unsigned  alice  8m ago
      names predecessor 2b32c1a129, but #1 seals as 2b32fe4773: a record was removed or reordered
  ✓ #3  target  reported  unsigned  alice  7m ago
    whether a record is for a prompt: axiom verify --symbol S --prompt P

BLAST  src/lib.rs::helper  2 of 2 tests · 0.0% pruned
  helper  src/lib.rs
  ├─ middle  src/lib.rs
  │  └─ tests::middle_doubles  src/lib.rs
  └─ tests::helper_adds_one  src/lib.rs

 ● open conflict  ● several agents  ● one agent
```

* **Writes** reads `.axiom/source_writes.jsonl`, where every `write_source`
  mutation records its agent (`agent_identity`) and its outcome: `written`,
  `merged` or `conflict`. A row is red while some agent's latest attempt on the
  symbol was refused, and names them: Carol's write landed after Bob's was
  refused, but Bob's change is still not in the file. Yellow means several
  agents wrote the symbol; green, one.
* **Ledger** reads `.axiom/attestations.json` and checks each record's seal and
  signature, which is how an edited record shows, and that it names the seal of
  the one before it, which is how a removed or reordered one does. A `?` marks a
  record from an older axiom, whose seal needs its prompt. Whether a signature
  is by somebody you trust stays with `--trusted-key`.
* **Blast**, with `--symbol`, draws the path from the symbol to each test within
  `--depth`, from the same paths `axiom blast-radius --format dot` exports, and
  counts the tests that reach it deeper.
