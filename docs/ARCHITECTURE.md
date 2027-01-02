# AXIOM: Architecture

This document describes the system as it is built. Where an earlier version
described a component that does not exist, it now says so in
[Part 3](#part-3-designed-and-not-built) rather than in the present tense.

Re-derive anything here from the code before relying on it. Line counts and
crate boundaries move.

---

## Part 1: The shape of it

A Rust workspace of seven crates producing **one binary**, `axiom`, which is
simultaneously a CLI and an MCP server speaking JSON-RPC 2.0 over stdio. It
indexes a target codebase into an in-memory symbol graph, persists that graph to
`.axiom/index.json`, and answers queries against it.

Dependencies run one way. `axiom-proto` is the leaf; nothing depends on
`axiom-cli`.

```
axiom-proto ──► everything     wire types only: AstNode, CtopReport, ProvenanceAttestation
axiom-ast   ──► core           the indexer: parsers, symbol graph, blast radius, trigram search, disk I/O
axiom-vmm   ──► core, quick    the evaluator: wasmtime and native toolchain tiers
axiom-quick ──► core           the tests of a change to Java, without the project's build
axiom-crdt  ──► core           Tree-CRDT plus swarm simulation
axiom-core  ──► cli            the MCP server: tool schemas and dispatch
axiom-cli                      clap subcommands, all of which drive AxiomMcpServer
```

**The CLI is not a separate code path.** Every subcommand constructs an
`AxiomMcpServer` and calls the same crates the MCP tools use, so a bug
reproduced through `axiom blast-radius` is the same bug an agent sees through
`axiom_get_blast_radius`. That is why the CLI is worth having as a debugging
surface rather than as a second implementation to keep in step.

```mermaid
flowchart TB
    Agent[AI agent or IDE, an MCP client]
    CLI[axiom subcommands]

    subgraph Server ["axiom-core: AxiomMcpServer"]
        MCP[JSON-RPC 2.0 over stdio]
        Dispatch[tools/call dispatch]
    end

    subgraph Ast ["axiom-ast: AstIndex"]
        Parse[Line parsers per language]
        Scip[SCIP ingestion]
        Nodes[nodes: symbol to AstNode, BLAKE3 hashed]
        Rev[reverse_deps: symbol to dependents]
        Blast[Blast-radius traversal]
        Zoekt[In-memory trigram index]
        Disk[".axiom/index.json"]
    end

    subgraph Vmm ["axiom-vmm: evaluation"]
        T1["Tier 1: wasmtime, fuel- and memory-limited"]
        T2["Tier 2: the real toolchain, host privileges"]
    end

    subgraph Crdt ["axiom-crdt"]
        Ops[Commutative operation log]
        Lamport[Lamport clocks, deterministic tie-break]
    end

    subgraph Quick ["axiom-quick: a first answer for Java"]
        Watched[One build, watched]
        AtOnce[javac for what changed, and the JVM of the tests]
    end

    Prov[["axiom-proto: sealed, chained ProvenanceAttestation"]]

    Agent <-->|10 tools| MCP
    CLI --> Dispatch
    MCP --> Dispatch
    Dispatch --> Ast
    Dispatch --> Vmm
    Dispatch --> Crdt
    Dispatch -->|signal, no verdict| Quick
    Vmm -->|CtopReport| Dispatch
    Dispatch --> Prov
```

---

## Part 2: The components that exist

### 2.1 The symbol index

`crates/axiom-ast/src/lib.rs` is the bulk of the system, around 5,400 lines, and
holds several maps that must stay in agreement: `nodes` (symbol to `AstNode`),
`reverse_deps` (symbol to dependents), `symbol_to_file`, the type hierarchy and
the injection tables. Anything that inserts into one usually has to update the
others.

**Parsing is heuristics, not Tree-sitter.** `parse_file_content` dispatches on file
extension: C and C++ (`c_family.rs`), TypeScript and JavaScript (`script.rs`), Python
(`python.rs`), Go (`go.rs`), Rust (`rust.rs`) and Java, Kotlin and Scala (`jvm.rs`) are
read as tokens with their brackets matched, since a call and a prototype, or a test and
any other call, look alike on a line. There is no Tree-sitter dependency in the workspace.
Going by lines has already produced javadoc text hijacking a class name, methods
filed under the wrong nested type, `catch` clauses indexed as methods, and
machine-absolute paths written into symbol names. Each of those is now pinned by
a test, and each is one loosened match away from returning.

Comments and string literals are stripped before a line is examined for a
declaration, because a repository whose subject is parsing writes source inside
string literals constantly. `strip_comments_and_strings` preserves the line
count, which is what makes indexing stripped lines alongside raw ones safe; the
raw line is still what gets stored as the signature.

**A node's hash covers its body, not just its declaration line.** `source_span`
bounds a body by brace balance, or by indentation where the language does, from
the first line of a declaration that may take several. Hashing the declaration alone meant that editing what a function does
moved nothing, which defeats every hash-derived guarantee downstream.

**Symbol keys are relative to the scan root.** `key_under_root` returns the path
below the scanned root with forward slashes and no absolute prefix, so a Rust
symbol is `crates/axiom-ast/src/lib.rs::AstIndex`, not
`C:/dev/.../lib.rs::AstIndex`. That is what makes an index committable and a
Merkle root comparable across machines. The filesystem still needs the absolute
path, so the scan root is kept separately and re-derived on load from the index's
own location. The file is written in key order, so scanning an unchanged tree
again leaves a committed index without a diff.

**One walk decides what the source is.** `source_files` lists it for a scan and
for the fingerprint `axiom watch` polls: every file with a source extension that
the tree's own `.gitignore` and `.ignore` files do not name, outside hidden,
vendored and build directories and linked git worktrees. A `src/build` with no manifest
beside it is a module and not such a directory. The user's global git excludes are not read, since
they would make the index depend on the machine.

$$\text{NodeHash}(N) = \text{BLAKE3}\big(\text{declaration}(N) \,\|\, \text{body}(N)\big)$$

### 2.2 SCIP ingestion, the alternative to the heuristics

`crates/axiom-ast/src/scip_ingest.rs` reads a SCIP index that a language's own
indexer produced (scip-java, `rust-analyzer scip`, and the rest) and builds the
same `AstIndex` from resolved definitions and references. `axiom scan --scip
<file>` routes to `AstIndex::ingest_scip` and persists exactly as a scan does, so
every tool downstream is unchanged.

Edges come from charging each reference occurrence to the definition whose
`enclosing_range` contains it, keeping only references to symbols defined
somewhere in the index. `SymbolInformation.relationships` add edges an occurrence
scan misses, such as an implementation reaching its interface. A test is marked
by the SCIP `Test` role where the indexer sets it; scip-java does,
rust-analyzer does not for `#[test]`, so ingestion falls back to axiom's own
heuristic there, or a SCIP-ingested Rust project would have no tests in its blast
radius at all.

### 2.3 Dependency edges

**Java, Kotlin and Scala have a mechanism of their own.** `jvm_uses.rs` follows the
names within a file: a method depends on what its lines mention and on what the
helpers, fields and nested types it mentions do in turn, and a test also on what
runs before it. Once every file is read, the types that its calls and field reads
give are added, because a test calling `ctx.sharedRaceConditionDetector()` never
names the type. A type depends on everything in it and on its imports. What the name of
a type means then comes from the imports, the package and the types around it
(`jvm_names.rs`), as the compiler reads them, so a private record `Path` in one test is
not the `Path` that another file imports. Where that leaves a doubt, it means each type
it can. A string can name a type as well, as `Class.forName("a.Gate")` does.

**Go is resolved, not matched.** A name that stands alone is of the package and one
behind an import is of that package, so `go.rs` works out which declaration each means
once every file is read. A method is looked for in the type of the value it is called
on where the source says that type, and by its name alone where it does not.

**So is Rust**, by its modules, `use` lines and manifests (`rust/names.rs`). A method of a
value whose type is not written is any that could be called there: one that takes
`self`, is visible, and is in a package this one needs. Checked against rust-analyzer on
this repository, 5,476 of 5,509 real uses are edges, and 482 edges are none.

**Python follows its imports** (`python/names.rs`). A name that a file imports or declares is
the symbol it stands for there, through packages, stars and new names, and one that nothing
explains, as a method of a parameter, is everything called so.

TypeScript, JavaScript, C and C++ go through `record_references`
and, as Python does, `resolve_reference_edges`. References are collected per line while parsing,
then, once the whole tree has been read, each is charged to the symbol whose code
it is in and kept only if some indexed symbol answers to that name. Whose code a
line is comes from the parser where it records that (`extents.rs`), and is the last
symbol declared above it otherwise. Set-up code is charged to every test it runs
for. Python's `settle` adds what other files have a part in: which classes inherit a
`TestCase`, and which fixture a parameter of a test means. The pass runs
at the end of `scan_directory` rather than per file, because a file that
references a symbol defined further down the walk cannot be resolved when it is
read.

Before that pass existed, these languages recorded each file's `use` and `import`
lines verbatim as every node's dependencies, so `reverse_deps` was keyed by
strings like `anyhow::Result` and nothing resolved to an indexed symbol.

### 2.4 Blast-radius selection

Axiom keeps a reverse call graph and walks it from the mutated symbol outward:

$$\mathcal{T}_{\text{impacted}} = \{\, t \in \mathcal{V}_{\text{tests}} \mid \text{dist}(N_{\text{mutated}} \to t) \le k \,\}$$

`reverse_deps` is keyed by the name a caller writes and its values are full
symbol paths, so the traversal has to look up both on each hop. Depths beyond `k`
are surveyed and reported separately, so a caller can widen deliberately rather
than be silently over- or under-served.

**What it prunes is measured, not asserted.** Run
`.github/scripts/blast_radius_stats.py` against a scanned tree; the README quotes
its output for two trees. The short version: on an 11,427-test Java suite a symbol
selects a median of 7 tests, and on this 850-test repository it selects a median
of 3 (2027-01-02, depth 1). The saving scales with the suite, and no fixed percentage holds across
repositories.

**Ground truth comes from `axiom cache-validate`, not from the graph's opinion of
itself.** It breaks a symbol on purpose, runs the project's real suite, and
reports each test that failed and was not selected. Its first run here found a
real hole. Its latest, on 2026-12-27, broke 20 symbols drawn at random from those that no
earlier run had used, and 214 tests failed. Depth 2 names 8 of them, so the blast radius
says what to run first and not what is safe to leave out; `axiom affected` names all 214,
with half of the suite listed on average and two thirds run by its commands.
`axiom cache-audit` compares two readings of the same graph,
so a call the parsers never recorded is invisible to both walks at once; see
[verdict_cache_audit.md](verdict_cache_audit.md).

**A diff is another question than a symbol.** The blast radius ranks: what to run after
an edit, with a depth so that the answer stays short. `axiom affected` leaves out: each
test it does not name is a claim that this test cannot fail. So it has no depth, it
follows what was removed in the graph from before the change, and a change it cannot
follow makes it answer "run everything" with the reason. The graph from before is built
from the files as they are with the old texts of the changed ones, so nothing is
checked out.

**In Java the name of the method has a say.** The graph has types there, so a change to one method was
one for whoever has its class, and for whoever has one of those. A test is now left out when nobody on its
way to the class says the name of the method, unless something can run that method without its name: an annotation,
a type from a library above it, a library that reads properties, reflection, or JUnit itself when a test hands it a
class. Over the last 158 commits
to code of eight Java projects the median share of the tests fell from 100% to 32.8%, and no test that ran a changed
method was left out in the three of them that were recorded, 14,195 pairs of a method and a test class (2027-01-01). In a
library whose every test goes through the same runner, as in async-test-lib, this gains nothing, and a recording does.

**In JavaScript and TypeScript the imports have a say.** A name such as `describe` or `run`
connects nearly everything there. A test runs nothing that it does not load, so one that
loads none of the changed files is left out, and only when all that it loads is known.
In one project with 5,113 tests that took the median share for a changed symbol from 100% to
41.3% (2026-12-29).

**A recorded run is a second witness.** In Java a class name is as far as an edge goes
without a compiler, and a type that most of the code uses leads to most of the tests.
`axiom record` runs the suite once with an agent in every JVM that sets a flag at the
start of each method and notes the files that are opened. A test is then left out when
either the graph or the recording shows that the change cannot reach it, and added when it
was seen running or reading what changed. The recording may only speak about a method whose
body changed and nothing else, since a test that did not run it cannot tell the difference.
A new method, a signature or a constant can matter to code that ran and is the graph's.
The recording is of a commit, and what changed since that commit is asked of it, not only
what the diff has.

```mermaid
flowchart LR
    Diff[git diff, untracked files] --> Lines[Changed lines by symbol]
    Lines --> Now[Graph as it is]
    Lines --> Before[Graph from before, for what is gone]
    Now --> Tests[Tests that reach it, at any depth]
    Before --> Tests
    Recording[What each test ran, for a changed body] --> Tests
    Diff --> Why[Manifest, data, unread source] --> All[Run everything, and why]
    Tests --> Commands[Commands for the project's runners]
    All --> Commands
```

### 2.5 Trigram search

An in-memory trigram index, from each three bytes to the files that hold them,
built at server startup alongside the AST graph, answering literal and regex queries without
reading the files again. The search itself takes about a millisecond; what a caller
waits for is the look for edited files in front of it, about 120 ms on a tree of
3,415 source files (2026-12-30), where `git grep` takes 0.36 s and 1.05 s with `--no-index`. The scan and the startup
before the first search cost six to eleven seconds there. Figures in
[axiom_speed_comparison_report.md](axiom_speed_comparison_report.md).

The index holds the files a scan reads. All other text files of the tree, `pom.xml` or a
workflow, are read from disk by each search that has not found enough before it gets to
them, which took 70 ms for 1,649 of them. The answer names what was not searched. Until 2026-12-30 those files
were passed over without a word, and `maven-surefire-plugin` had 0 matches in a Maven
project (#148).

### 2.6 Evaluation, in two tiers

**Tier 1** is `wasmtime` with Cranelift, a fuel limit and a memory limit. WASI
preview 1 is linked so a module built for it runs, and it is given nothing: no
directory, no socket, no environment variable. Its stdout and stderr are captured
into the report. The module runs as a task of its own inside the server, so one that
crashes the host is an `EVALUATOR_UNAVAILABLE` rather than the end of the session.

**Tier 2** is the real compiler or interpreter for the symbol's language: `rustc`
for Rust, and the language's own toolchain for Python, JavaScript, TypeScript,
Go, Java, Kotlin and Scala. It is **not a sandbox**. Each runs as an ordinary
child process with the axiom process's own privileges.
[axiom_security_framework.md](axiom_security_framework.md) is the document that
states what is and is not contained; the short version is an environment
allowlist and a wall-clock deadline that kills the process tree, and nothing
else.

The language is resolved through the symbol, not through the caller's spelling of
it, because comparing a short name against stored keys returned `None` for every
short name and `None` meant Rust. An ambiguous name is refused with
`AmbiguousSymbol` and its candidates rather than compiled as whichever language
won.

`LANGUAGES` in `axiom-vmm` and `parse_by_language` in `axiom-ast` are twins that
live in different crates: one decides what is indexed, the other what can be run.
`every_indexed_language_has_an_evaluator` fails when they diverge, because Kotlin
and Scala sat on the first list and not the second for as long as the tier
existed.

### 2.7 Tree-CRDT concurrency

| Operation | Arguments | Property |
|---|---|---|
| `InsertNode` | parent id, node id, symbol, kind, content, clock | Commutative |
| `UpdateNode` | node id, new content, clock | Idempotent, last-write-wins on the clock |
| `DeleteNode` | node id, clock | Tombstone, deterministic resolution |

Ties break deterministically:

$$\mathcal{L}_1 > \mathcal{L}_2 \iff (t_1 > t_2) \lor (t_1 = t_2 \land \text{agent\_id}_1 > \text{agent\_id}_2)$$

so replicas that received operations in different orders compute the same Merkle
root. Measured with twelve agents mutating one workspace at once: twelve
operations recorded, none lost or duplicated, one identical root across four
replay orders. `axiom swarm --agents 10 --ops 50` runs 1,000 operations in about
9.5 ms with zero conflicts, inside one process and on no source file.

A source file is merged by line and not by this tree, see `source_write.rs`. What a
merge of lines cannot see is looked for by name: inside a symbol in `names.rs`, where
a clash is refused, and between symbols in `clashes.rs`, where each agent is told.

**The root that `axiom scan` prints comes from the CRDT tree, not the AST index.**
Keep the two apart when reading output.

### 2.8 CTOP, the evaluation report

Every tier serialises its outcome into one schema. `status` is one of `PASSED`,
`FAILED`, `TIMEOUT`, `COMPILATION_ERROR` or `EVALUATOR_UNAVAILABLE`. That last
one is the load-bearing variant: it says nothing was run, so nothing is known,
and it is deliberately distinct from `COMPILATION_ERROR`, which says the code was
read and rejected. Collapsing them tells an agent its snippet is wrong when the
truth is that nobody looked at it.

```json
{
  "task_id": "auth::service::validate_token",
  "engine": "tier1_native_rustc",
  "status": "PASSED",
  "execution_duration_ms": 0.001,
  "blast_radius_nodes": 1,
  "failed_checks": [],
  "passed_checks_count": 1,
  "passed_checks_basis": "assertion tokens found in the snippet text; not assertions observed to execute",
  "stdout": "Evaluated snippet: assert!(validate_token(\"secret\"));",
  "stderr": "",
  "memory_allocated_bytes": null
}
```

`passed_checks_basis` travels with the count on purpose. For the native tiers the
count is the number of assertion tokens in the snippet's text, because no
toolchain reports how many assertions ran, and a snippet with the word `assert`
in a comment counts it. A count that does not say what it counts reads as a
measurement.

### 2.9 The provenance record

`digest_for` in `axiom-proto` hashes every stored field but the seal and the
signature, each preceded by its length: both Merkle roots, the agent identity,
the symbol path, the CTOP proof hash, `verified_by`, `verification_detail`, the
trace hash, the timestamp, the previous record's seal, the signer's public key,
and the digest of the prompt. The ledger holds all of those, so a record can be
checked from the ledger alone. Seals without `v2` in them are from the first
format, over the prompt itself, and need it. Signing with Ed25519 is optional and adds a claim about *who*, which the seal
alone cannot make.

$$\text{Verify}(A) \implies \text{this record has not been altered since it was written}$$

That is the whole implication, and it is smaller than the one this document used
to state. Verification does not establish that the code is correct, that a build
was hermetic, or that the check the record names was adequate. It is not SLSA at
any level. [axiom_security_framework.md](axiom_security_framework.md) sets out
what a record does and does not carry.

### 2.10 Persistence and discovery

`save_to_disk` returns the path it wrote and verifies the file exists, and
callers propagate the error. When these were discarded under an unconditional
success banner, `scan` printed "Saved to .axiom/index.json" while writing nothing
and the server then served an empty index.
`test_e2e_disk_persistence_cross_instance` writes in one instance and reads in
another, which is the only shape that catches it.

`find_index_file` climbs parent directories looking for `.axiom/index.json`, and
the server records the directory it found so that every write lands where the
read came from. `axiom scan` and `axiom watch` are the deliberate exception: they
anchor to the local `.axiom/index.json` and nothing above it, because a scan
states what one tree contains and must not fold an ancestor index into it.

When it finds none, the server goes by the git repository around its working
directory and reads that when the first request comes, in memory. It used to answer
from nothing: a search for text that is in the repository returned 0 matches. It reads
nothing outside of a repository, because a client can start its servers in the home
directory or at the root of a disk. An index of nothing at all is never answered from,
and says why there is nothing.

The index records a hash of every file it was made from, and the server compares
them with the tree before each request. When something changed it scans again, in
memory: only `axiom scan` and mutations write `index.json`. An index from an axiom that
did not record this yet is not trusted, and its repository is read again. When it cannot, as
with an index that came from SCIP, the answer carries `index_stale` with the
reason and the files. Listing the tree is most of what that comparison costs,
and it is paid by every request: 130 to 170 ms on 3,314 files, against 14 to 26 ms
on 669. Watching the file system instead would be faster and would have to be
trusted not to miss an event.

---

### 2.11 Java tests without the build

`axiom quick` and `axiom_quick_tests` are for the time between an edit and the answer of the build.
The project's own Maven command runs once, with a Java agent in `JAVA_TOOL_OPTIONS` that writes down
how each JVM of the tests was started. What the build made is copied to `.axiom/quick`. After that an
answer takes four steps: find the source that changed by its text, compile it with the classes of
before on the class path, compile whoever uses a declaration that is another one now, and run the
tests as they were run.

It is a copy for a reason. Maven decides by what is in `target` and how old it is, so a class that
something else put there would be taken for its own. Nothing here writes there.

**The last version of a file is compiled first, and has to give the classes of the build, byte for
byte.** Where it does not, as after Lombok or a weaver, the build runs. So the cases that cannot be done
need no list. What is known to be outside of that proof is a `not_checked` or a `not_run` in the answer:
javac plugins, `-Werror`, tests that read `target`.

The answer is a signal. It has no `task_id`, nothing is written to the ledger, and `confirm_with` has the
command that gives a verdict. Cache keys for the build tools, a build that is kept warm and Gradle
were asked for with it (#217) and are not built.

## Part 3: Designed, and not built

Everything in this section appeared in earlier versions of this document in the
present tense, with latencies attached. None of it exists. The latencies were
never measured against anything.

| Described | Reality |
|---|---|
| Tree-sitter parsing into normalised syntax nodes | A token reader per language. No Tree-sitter dependency. SCIP ingestion is the precise path instead. |
| Tier 2 MicroVM snapshot engine: KVM/Firecracker, `<3MB vmlinux`, `userfaultfd` paging, `virtio-fs` DAX, `micro-init` over `AF_VSOCK` port 5200 | Not built. Those languages run as ordinary child processes on the host. |
| Zero-syscall memory cycling via `MADV_DONTNEED` | Not built. There is no guest RAM to cycle. |
| `<0.1ms` and `<15ms` sandbox latencies | A snippet is compiled and run. Rust median 220 ms on the development machine, or 125 ms when the compiled artifact is reused; `rustc` dominates. Measure with `axiom bench`. |
| Global CAS reuse of pre-compiled bytecode for `0ms` compilation | Built differently. The compiled artifact of a snippet is kept on disk and reused for the same source under the same toolchain (`crates/axiom-vmm/src/artifact_cache.rs`). It still runs, and nothing takes 0 ms. |
| `99.9%` of tests pruned, `1-3` tests in a 5,000-test repository | Depends entirely on the symbol and the suite. Measured medians: 7 of 11,427 on a Java tree, 3 of 850 here. Some symbols reach no test at all. |
| Optimistic staging pipeline re-evaluating merged CRDT deltas | Not built. The CRDT converges; nothing type-checks the merged result. |
| Synthetic dependency edges for `@Inject` and `@Provides` | Built for Java's annotations, read from the source like everything else (`crates/axiom-ast/tests/synthetic_di_blast_radius.rs`). |
| SLSA Level 4+ attestation | A provenance record tying a prompt, a symbol and a check together. Not SLSA at any level. |
| Zero-trust intercepting proxy | Not built. See [axiom_security_framework.md](axiom_security_framework.md). |

The design is not disowned by listing it here. It says where the system is
intended to go. It is separated from Part 2 so that nobody reads an intention as
a protection or as a benchmark.
