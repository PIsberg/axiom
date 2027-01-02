# axiom-core

The MCP server. `src/mcp.rs` (2,687 lines) declares and dispatches every surface the agent sees:
10 tools, 3 prompts, 3 resources. The CLI is not a separate code path; every subcommand constructs
an `AxiomMcpServer` and calls these same functions, so a bug reproduced through
`axiom blast-radius` is the bug an agent sees through `axiom_get_blast_radius`.

## Declared and dispatched are two places that must be edited together

A surface declared but not dispatched fails at call time, not at startup. `tools/list` and the
dispatch `match` below it are the original pair; `prompts/list` with `handle_prompt_get`, and
`resources/list` with `resources/read`, are the same shape.

`tests/declared_tools_are_dispatched.rs` pins the tool set three ways: every declared tool answers
when called, the advertised set is the documented one, and every argument the schema advertises is
one the dispatch reads. The last one matters because the schema is all an agent has to go on. The
schema for `axiom_apply_mutation` once required `symbol` and `kind` while the dispatch read
`symbol_path`; `axiom_run_tests` advertised a `timeout_seconds` nothing read; and
`axiom_attest_commit` listed `ctop_task_id` as optional while the dispatch refused a call without
it. Each of those is answered with a complaint about a name the agent was never shown.

`tests/mcp_resources_prompts.rs` holds the same three properties for prompts and resources: every
declared prompt answers a `prompts/get`, every declared resource answers a `resources/read`, and a
prompt argument marked required is refused when absent rather than rendered as an empty string.
That last one is the tool-schema bug in the prompt surface: a prompt reading a missing required
argument as `""` hands an agent an instruction to refactor a symbol with no name.

## One resolver turns a name into a symbol

`resolve.rs` holds `resolve_symbol`, and every tool, resource and prompt goes through it. There were
four copies, and they split a CAS reference at the first `#`, which is inside every SCIP method key.
Its three refusals (`Unknown`, `Ambiguous`, `Stale`) carry what the caller needs to ask again; a new
surface that takes a symbol calls it rather than `ast_index.get_symbol`, which answers `None` for an
ambiguous name and a missing one alike. `tests/scip_symbols_are_reachable.rs` pins it.

## Index discovery walks up from the current directory

`find_index_file` climbs parent directories looking for `.axiom/index.json`. The MCP server
inherits its client's working directory, which is the agent's project, not this repo. A server
that appears to know nothing about the codebase is usually one started somewhere with no index
above it, which is why `new` goes by the git repository around that directory when there is no index.
An index above is not used either when the directory is in a repository of its own that a scan from there does not go
into: `workspace_around`. An agent in `.claude/worktrees/w1` found that of the main checkout, was answered from it, and
its writes went into the files of the main checkout (#181). `axiom-cli/tests/a_worktree_is_its_own_tree.rs` pins it.

**A server can be asked from another checkout than its own** (`src/checkouts.rs`, #193). A client that gives its server
to a subagent in a worktree says nothing about it, and the write of that agent went into the main checkout. How each
client starts its servers was not tried. So a call names its directory in `workspace`, and `execute_tool` hands it to a
server for that checkout, which `others` keeps.

- **`with_workspace` puts the argument into every schema**, with the directory of the server in it, since a subagent may
  see the tools and not the `instructions`. A new tool gets it without being listed.
- **What would do harm in the wrong checkout asks** (`is_sensitive`), and only when there are several and the server is in
  the main one. A server that was started in a worktree was started for it. A new tool that writes source, gives a
  verdict on a tree or writes to the ledger goes in there. The last was missing at first (#201): the ledger of the main
  checkout had a record for code that was only in the worktree.
- **A prompt takes `workspace` too, and a resource cannot.** `with_workspace` adds it to each prompt. The text of a
  prompt and the answer of a resource name the checkout, while there are several.
- **Only a checkout of the same repository is read**, by the links that git keeps in both directions. A path in a call is
  no reason to read any directory of the machine.
- **What the `.git` of a directory says about itself proves nothing.** It can have come with an archive. A `.git` file
  that named another repository of the machine, a `commondir` in it, or a link in place of `worktrees` made the checkouts
  of that one ours: they were listed, and read when a call named them. `shared_by` takes only what git's own directory
  confirms: the `gitdir` that it keeps for a worktree, or `core.worktree` of a submodule. Where nothing does, as after
  `git init --separate-git-dir`, the directory is the only checkout.
- **A path on another machine is refused before the disk is asked** (`may_be_looked_at`). Windows logs the user in to
  `\\host\share` as soon as somebody looks whether it is there, and both a call and a `.git` file can name one.
- **The commands of the CLI go by where they are started.** Those that go through `tools/call` are none of the three.

`read_unscanned` in `src/fresh.rs` reads it when the first request comes, and not at the start: a client waits
for `initialize`, and most sessions ask nothing. On 2026-12-29 two of 34 repositories on one machine had an index,
and 1,173 transcripts had no call of an axiom tool outside of this repository.

- **Only a repository is read**, and none that is the home directory or has it in it. A client can start its servers
  at the root of a disk.
- **Nothing is written for a question**, as in `catch_up`. The first mutation writes the index, and `persist_symbol`
  scans for it again: with its one symbol alone the next server took that for the whole repository, and what is in
  memory can have changes that are only staged.
- **An index of nothing is not answered from.** `nothing_to_go_by` has the reason, for a search, for a name that is not
  found and in `index_stale`. `matches_count: 0` is an answer about text that was read. A tree without a parser for any
  of it still has text, so a search refuses only when it read no file at all.

`axiom-cli/tests/a_repository_nobody_scanned.rs` pins these on the real process.

## Writes go to the same `.axiom` the read came from

The server records the discovered directory in `axiom_dir` and derives the ledger, the op log and
the mutation index from it, through `ledger_path`, `op_log_path` and `index_path`. Before that,
reads walked up to find the index while every write used `<cwd>/.axiom`, so an agent working from
a subdirectory wrote where the next read would not look. `axiom verify`, `git-hook` and `export-slsa`
read only the ledger, through `attestation_ledger_path`: that of the nearest `.axiom` with a ledger or an
index in it. `git-hook` read the one beside the nearest index, and passed over a damaged ledger in a
workspace that was never scanned (#141).

`axiom scan` and `axiom watch` are the exception on purpose: they anchor to the local
`.axiom/index.json` and nothing above it, because a scan states what one tree contains and must
not fold an ancestor index into it. `tests/server_writes_where_it_reads.rs` and
`axiom-cli/tests/scan_is_anchored.rs` pin both halves.

## A damaged file is refused, not read as an empty one

`read_log` is the one reader for the ledger and the op log: missing or blank is empty, content that
yields no record is an error. It judges one reading and never "is it there" and "what is in it" apart: the first
record of another agent arrived between the two, and in 6 of 400 runs of six agents one was refused with the advice to
move the log aside (2026-12-27). `with_index` still builds a server over a damaged index or op log,
because `axiom scan` builds one, and `catch_up` makes every tool, resource and prompt answer
with the file's name until it is repaired. `append_record` closes off a torn last line before writing,
or the next record becomes the end of it. Patch memory is advisory: a damaged `fix_cache.json` does
not stop an attestation, which carries `fix_not_recorded` instead.

There is one op log, `crdt_ops.json`. A binary copy beside it was preferred on read and written with
its errors dropped, so whenever it fell behind, operations other agents had recorded were missing.
A `crdt_ops.bin` in an old workspace is a leftover and is ignored.
`tests/damaged_files_are_not_empty_ones.rs` pins each case.

## Every request catches up with the code first

`catch_up` in `src/fresh.rs` runs before each tool, resource and prompt, and before each CLI command
that reads the index itself. It reloads an index another process wrote, replays an op log that grew,
and scans again when a source file changed. The index used to be a snapshot of the last scan, so a
server went on answering with a function that had been deleted, with nothing to show for it (#105).

- **It does not write the index.** The file may be under version control, and asking a question is not
  a reason to change it. Mutations and `axiom scan` write it.
- **An answer it could not bring up to date says so**, in `index_stale` with a reason and the changed
  files: a tree a SCIP indexer read (a scan would replace what the compiler resolved), one that cannot
  be read, `AXIOM_AUTO_REFRESH=off`, or an index from before the files it was made from were recorded
  that is in no repository.
- **An index that does not say what it was made from is made again**, in memory (`read_in_place_of_an_old_index`). It
  was answered from with `index_stale` and the advice to run `axiom scan`, which no tool does. The index of
  async-test-lib was of August until 2026-12-30, and so was each answer about it. `persist_symbol` replaces such a file
  as a whole: with one symbol added to it, it would go on not saying it.
- **A symbol that is gone is not one nobody had heard of.** `gone` remembers when each symbol left the
  index, so a test run from before that does not attest it.
- **Staged changes come off before a scan and go back on after**, or a rollback would restore the text
  from before the edit.

A new surface that reads the graph goes through `catch_up`; in the CLI that is `index_now`.
`tests/answers_follow_the_code.rs` pins each of these.

A test that puts symbols in memory, or saves a mutation, needs a workspace of its own, as in
`tests/mcp_test.rs`. `with_index(None)` is the `.axiom` of the crate's directory, and a server reads what
another test saves there.

## What a diff can break is asked in `affected.rs`, and it may not leave a test out by mistake

`Affected::since` is `axiom_affected_tests` and `axiom affected`. A test it does not name is not run, so
each thing it cannot follow is a reason to run everything, and the answer says which. When a new case
comes up, the default is a reason, never silence.

- **Every changed line counts.** `AstIndex::file_change` gives each to a symbol, to an import or to the
  file. A line that ended up with nobody would be a change without a test.
- **"No test" is an answer only where that is certain.** A changed symbol from which nothing leads to a test is a
  reason to run everything, unless `untested` says that nothing out of sight can run it, or the recording was asked
  about it. A view of Django and a program that a test starts used to come back with no tests and no reason.
  `Services` reads `META-INF/services` for the index, since a scan reads only source.
- **A service file in test resources counts for the tests that can have it** (`services.rs`, #173), and it ran for every
  test of the tree. Those are the tests of its module and of each module whose build takes its test resources in, which
  the directory does not show: 52 `pom.xml` of async-test-lib name the one of another module. A mention is *firm* where
  it can only mean the tests: a path that leads out of a module, a `test-jar` or a classifier, the output of a source set.
  A plain dependency is *loose*. It brings the jar, and no test resource is in that, so it counts only behind a module that
  puts them into its own. 502 manifests there have the main module as a dependency, and with that as a reason the rule
  gained nothing. What cannot be told counts: a property nobody gives a value, a manifest that cannot be read, a build
  that is included from outside the tree, a build tool that is not Maven or Gradle.
- **What is there for people is not for a test** (`is_documentation`, `FileChange::is_for_people`, 2027-01-01): pages in a
  directory of documents, the rules of a static analysis, `.gitignore`, and source in which only comments are
  different. Of the last commits of eight Java projects, 158 in all, 65 ran everything and now 29 do. A test that names it
  or its directory in code still runs, and `docs/` in a path with `main` or `test` in it is a module. The name of a package
  is no directory: the files for `opennlp.tools` stand in `opennlp/tools`, and the word `"opennlp"` selected 706 tests.
- **A resource is for who names it** (`is_resource`), and only in `src/main/resources`. `BY_THEMSELVES` has what a framework
  looks for with nobody naming it, and that is a reason to run everything, as is all in `META-INF`. A service file there is
  a change of the service (`service_of`), since whoever asks for it names that.
- **What is gone is followed where it was.** `AstIndex::as_it_was` scans the tree with the old texts of the
  changed files in place of the new ones. It was a checkout in a temporary directory, which took 43 of
  the 52 s that a commit of 34 files needed on a tree of 3,300; now that commit takes 21 s.
- **Each answer reads the tree anew, and a server gives it what the last one read out of the files** (`since_beside`). The
  server's own index is not used for the rest: it can have come with a clone. `Manifests::look_ahead` asks for all manifests at
  once. In a tree with 900 directories of Java they are 11,000 questions to the disk, most of them for files that are not
  there, and one after the other they took 1.5 to 3 s of an answer.
- **`commands.rs` writes for a shell.** An agent runs its output, and a repository names its files. Nothing
  goes into a command that `can_be_said` did not pass; the rest goes to `by_hand`. It lists what a name may have in
  it. The list of what it may not have lacked three characters that PowerShell takes for a double quote, and there are
  letters that a code page of Windows makes a quote or a `!` of (`is_letter`). A new runner goes
  through it too, and gets a case in `a_class_name_or_an_option_is_no_part_of_a_command_either`. An option with a dot
  or a comma in it stands in double quotes: PowerShell made two arguments of `-Dsurefire.failIf...` and refused
  `-Dtest=ATest,BTest`. In quotes both arrive whole in bash, cmd, PowerShell 5.1 and 7 (2026-12-27).
- **A test is run by the build it is a part of.** Of the 515 `pom.xml` files of async-test-lib three are
  modules of the root. Maven that is started there with `-Dtest=` and a class of one of the others finds no
  test and exits 0, which is a green run of nothing. `Manifests::build_of` goes up only as far as a manifest
  names the one below it, the same for a Cargo workspace and what it leaves out.
- **One `package.json` can have two runners.** vitest that is given a file of Playwright fails in it, and the other way
  round nothing is found. `script` goes by what a test file imports (`RUNNERS`), then by the `testDir` of Playwright, and
  only then by the first runner that the manifest names.
- **A command that finds no test can be green.** `commands/jvm.rs` holds what was tried on real builds with Surefire and
  Failsafe 3.6.1 and Gradle 9.9.1 (2026-12-28). A test was named by its file, and Maven ran nothing for `Cases.java` with a
  `class ApartTest` in it and was content; Kotlin and Scala have files like that all the time. `outer_class` is what a runner
  knows a test by, and it finds the nested ones from there. `./gradlew test --tests CoreTest` goes through all projects and
  ended in the first one without a `CoreTest`, so each project is told its own. Surefire runs a `GateIT` when it is told to,
  before there is a jar, so that goes to Failsafe (#161). It does only where a `pom.xml` binds it: `runs_later` follows
  `<parent>`, and does not go by `pluginManagement`, a profile, a comment or `skipITs`. Where nothing says that it runs
  the test is listed as one without a command, because `mvn verify` would be green without it.
- **Half of a build is all of it.** Past 50 tests and half of what a build has the command is the plain one.
  Eight Maven commands of 6,000 characters each ran 98.5% of a suite.
- **A class can be in several files.** `by_file` has them all. The graph keeps one file for a key, and
  a `com.example.ClientTest` of each of ten builds was run in one of them.
- **What an answer leaves away it counts**, in `shown_in_part`: 40 of 325 commands look like all there are.

### A recording may leave a test out for a changed body and for nothing else

`recording.rs` reads what `axiom record` kept. On async-test-lib the median symbol of the main module leads to 79% of
the tests by the graph alone (2026-12-28), and it was all of them. Each rule here is one way in which a test was, or would
have been, left out that should run:

- **Two answers are intersected, and each is about its own past.** The graph speaks of the diff that was asked
  for, the recording of all that changed since its own commit. A test is left out when one of them is enough.
- **Only `FileChange::bodies` is asked of it.** The head of the method is the same, no import changed for it,
  and it is a method: another member of an enum constant's body can be called by code that ran.
- **A test it did not see is in question whatever changed**: a tag that was left out, a JVM that was killed, a class
  that failed. So is each test of a JVM that wrote nothing, and what nobody owns belongs to all.
- **What it did see counts against the graph too.** A test that ran or read what changed is added, reflection
  and tests that read the sources by a path included.
- **Who opens a file by its path is asked of it as well**, where only bodies changed in that file (`recorded`). The first
  version of `symbols_that_open` did not, and ran tests that the recording had left out. `SourceTest` in
  `record_says_what_each_test_ran.rs` puts its path together, so that only the recorder can see it: with a plain path the
  code finds it too, and nobody would notice a recorder that no longer notes what is read.
- **The test's own lines say that it ran**, not its class: one method of a class can be left out by a tag.

- **One that is in git is not gone by**, and neither is one behind a link (`is_not_ours`): whoever sends a change
  could send a recording that says no test runs it. That goes for any name that opens it. `.axıom` is `.axiom` to a
  disk that does not go by case, which `folded` in `git.rs` knows for the gate as well, and `AXIOM~1` is on Windows,
  which only the disk knows. Before that rule it was refused by luck, since the file had
  itself changed since the commit that it names.

A rule that asked which tests mention `ClassReader` was tried for the tests that read class files. One import
line stands for its file, and it selected 10,733 of 10,896 tests, so the recorder looks at what is opened.

`git.rs` is the one place that starts git, here and in the gate: without the `GIT_DIR` that a hook has.
`tests/affected_tests_of_a_diff.rs` works in real repositories.

## `axiom quick` gives a signal, and `quick.rs` has what it may say

`Quick` is `axiom_quick_tests` and `axiom quick`: which test classes, by which build of Maven, and the answer.
`axiom-quick` compiles and runs them, and its `CLAUDE.md` has the rules for that.

- **It never says `PASSED`, and gives no `task_id`.** Tests ran and nothing else of the build did, so there is nothing to
  attest. `confirm_with` is the command for `axiom_run_tests`.
- **Green is every test that was asked for.** One that did not run is in `not_run` with the reason, and then the signal is
  `NOT_ESTABLISHED`. Another build that the change reaches is in `beside_these`.
- **What goes into the command is what was looked at.** `split` and `maven` take the name of a test from `name_for_maven`.
  They read two different ones at first, the name of the file and that of the class, and a class of Kotlin could put
  `$(...)` into a command that is run here and not only shown.
- **`compare` says nothing about what the build did not get to.** Maven ends at the first red run of tests, and with that as
  a difference half of all comparisons were wrong.

## Seeding is asked for, not automatic

`AxiomMcpServer::new` once inserted two fixture symbols whenever the index was empty, which made a
workspace nobody had scanned answer confidently about a symbol in no real codebase. That is now
`seed_demo_workspace`, called only by `axiom demo`, so a server that has nothing to read answers
nothing rather than answering a fixture.

`axiom_query_symbol` returns `total_symbols_in_index` only on its not-found branch, beside the
error; a successful lookup returns `dependencies`, `docstring`, `hash`, `id`, `kind`, `signature`,
`source_range`, `symbol_path` and `source_text` (or `source_text_unavailable` with the reason)
and no count. So the count is there to read when a symbol misses,
which is exactly when telling a real index from an empty one matters, but do not expect it on a
hit. To check the index directly, run `axiom scan` and read the symbol count it prints, or look
for `.axiom/index.json` above the working directory.

## An index-only mutation is one path, and it is exact

`record_mutation` serves both a plain mutation and `commit_staged`: replay the op log, append, change
the node, save the one symbol, and answer `INDEX_NOT_SAVED` with an `error` when the last step fails.
The two used to be copies that printed that failure to stderr and answered `APPLIED`. The symbol goes
through `subject` first, because a short name used to add a second symbol beside the real one.
`StagedMutation` keeps the whole node, since restoring a signature through `index_node_at` gave the
symbol a hash it never had, and `AstIndex::set_content` changes content without passing a one-based
`source_range` back as a zero-based one. `tests/mutations_are_exact.rs` pins each.

## A source write merges or refuses; it never writes what it was sent

`axiom_apply_mutation` changed only the index and the op log until `write_source`, so two agents
on one symbol had nothing to merge: the second overwrote the first in the index and the code saw
neither. `write_source` in `src/source_write.rs` now takes the caller's `base_content` (the `source_text`
a query returned) and its `content`, finds the symbol in the file as it reads now through
`AstIndex::source_extent`, and runs `merge_statements_3way(base, current, content)`. A clean
merge is written; a conflict is returned with `current_content` and the file untouched.

`edit` makes it add a symbol or delete one, which agents did in an editor before, past the merge and
the lock (#106). A deletion merges nothing: whatever changed there is in the lines that go, so its base has
to be all of the current text, attributes included.

Four things hold it together, and each has a test that goes red without it:

- **The workspace lock** (`.axiom/source_writes.lock`), held from the read through the op-log
  append. Without it, `edited` in `concurrent_agents_check.py` lost 4 or 5 of 8 edits in every
  repeat, and `many_agents_editing_one_function_at_once_lose_nothing` failed 5 runs in 5.
- **Locating in the current text**, never from `source_range`, whose line numbers date from the
  scan. `a_symbol_moved_by_an_edit_since_the_scan_is_still_the_one_written` pins it.
- **A merge that refuses what it cannot order.** Writing `content` as sent, the obvious shortcut,
  fails three of the tests in `tests/mutation_writes_source.rs`; the merge's own cases are in
  `axiom-crdt/tests/merge_refuses_what_it_cannot_order.rs`.

- **The rest of the file stays what it was.** `AstIndex::replace_lines` reads the result with the parser
  before it is written, and refuses it when the code around the new lines reads differently, their
  brackets do not close each other, a symbol outside them is gone, or one is declared twice.

Every outcome, a refusal included, is appended to `.axiom/source_writes.jsonl` under the same
lock, with the caller's `agent_identity` run through `agent_identity_of`: it is caller-set and
`axiom dashboard` prints it, so the control-character rule below applies. A refusal changes no
file, index or op log, so without this log a collision is seen by one agent and nobody else.

**What the request read before it had the lock may be old by then.** Whoever had the lock before wrote something, so
`write_source` asks `is_behind_the_log` and catches up again under it. Without that both of two agents, one with a new
parameter for a function and one with a call to it, heard nothing of each other.

## Changes that merge and do not fit together

Found on 2026-12-29 with two servers in one workspace: in six cases of six both agents were told `WRITTEN`, and what
they left did not compile. There are two answers to it, and `tests/agents_that_clash.rs` has the cases.

- **Inside of one symbol it is a `CONFLICT`** (`names.rs`, `apart`). One takes a name away that the other uses, or both
  declare one in the same block. It reads words and no grammar, so that it works for every language, and it is made to
  say too little: over the last 150 commits of 15 repositories, each change of a symbol split between two agents, it
  refused 6 of 9,846 merges. A refusal costs an agent one more write.
- **Between symbols nobody is refused, and everybody is told** (`clashes.rs`). To change a function and then its callers
  is how it is done, and refusing the first half would stop it. `used_elsewhere` goes to who changed a declaration,
  `others_changed` to whoever wrote something that uses it, once each.

What holds the second one together:

- **Compare after everything is read, once per request.** `index_written` puts a symbol in the index with the first
  line of its declaration, and a neighbour that saw that heard of a change to the type with every write.
- **What the agent did itself is no news to it**, whether the index says so now or after the next `catch_up`: `written`
  and `wrote` hold what this server wrote.
- **A declaration is compared as it is promised** (`promised`): without its body, its value or its layout. An answer
  that names something with every write is one that no agent reads.
- **Agents that share a server are one agent unless they give an `agent_identity`.**

Not seen: another meaning under the same declaration, the fields of a class in Java or Python, and a Go function that is
added twice in two files of a package. An agent that makes no more calls hears nothing.

The op log is replayed before the write's operation is stamped, so its Lamport time is later than
every recorded one and last-writer-wins agrees with the file. The saved index keeps the old positions
of the other symbols in a written file; `catch_up` reads that file again before the next answer.

## A caller-supplied field that is printed is an injection surface

`agent_identity` reaches `axiom_attest_commit` from the caller and is rendered by `axiom verify`
as one of a column of labelled lines. A value carrying a newline could add lines of its own,
showing a `Checked by: sandbox` line above a record whose `verified_by` says `reported`.
`agent_identity_of` refuses control characters and bounds the length where the value enters,
rather than escaping it at each place it is shown. The same reasoning applies to any future field
that is both caller-set and displayed.

Note what makes storing an unverified name acceptable at all: it is hashed into the seal and
covered by the signature, so it cannot be edited afterwards.

## `axiom_run_tests` is the third verification kind

It runs the project's own test command in the workspace and records the outcome as `executed`:
axiom ran it and saw the exit code, so it can vouch for it. That sits between `sandbox` (axiom's
own evaluator ran it) and `reported` (an agent says it ran something). The command runs with the
confined environment `run_with_timeout` gives every evaluation, so it cannot read the signing key,
and is killed as a whole process tree past `AXIOM_TEST_TIMEOUT_SECS` (default 600, separate from
the evaluator's).

## A check vouches for what it ran, and for nothing else

`tests/a_check_vouches_for_what_it_ran.rs` holds the ways a record was once issued on a check that did
not support it. Four rules came out of them:

- **A zero exit is not a test run.** `axiom_vmm::test_count` reads the runner's own summary; zero is
  `NO_TESTS_RAN` and records nothing, and unrecognised output is an unknown count, never zero.
- **An id stands for one outcome.** Generated ids come from `next_task_id`; a rerun under a chosen id
  replaces the old outcome with one that did not pass before it starts, and only a pass replaces that;
  `axiom_record_verification` refuses an id axiom ran itself.
- **A check that named a symbol attests that symbol** (`check_covers`), and a test run only while the
  symbol's source is what it was when the run started. That is compared per symbol, so another agent's
  edit elsewhere in the file does not void it, and with the attributes above the declaration, where a
  `#[cfg]` or `#[ignore]` goes (`AstIndex::source_extent`). Where the run held no text to compare, an edit to the file since it
  started is enough, and for a symbol with no file the record says nothing was compared. The record
  holds the resolved key, never the caller's short name. What the symbol calls was tested as well, and another agent
  may have changed that since. It is no refusal, or nobody could issue a record while others work, but
  `verification_detail` names it (`changed_below`): by symbol where the run named one, else by file, and what is gone
  by its key. A file is named by its path from the root, never by one of this machine.
- **What a caller sends is one line in a record.** `required_line` refuses control characters in names
  and ids; `on_one_line` escapes them in a command, since a command of several lines is valid.

## The docs go stale silently, and tests stop the parts that can be checked

`axiom_run_tests` shipped while the README said seven tools and USAGE_GUIDE.md documented seven;
`cache-validate` shipped and the README's command table listed `cache-audit` alone. Both are
surfaces an agent reads to decide what to call, so a gap there is not untidiness.

`tests/docs_name_every_tool.rs` checks the README and the usage guide against `tools/list`, and
`axiom-cli/tests/readme_lists_every_subcommand.rs` checks the README's command table against clap
in both directions. Code is the source in both; the docs are checked against it, never the
reverse. What no test can check is a number in prose: every measured figure in the README and the
speed report carries the date it was taken, and `.github/scripts/blast_radius_stats.py` exists so
the blast-radius numbers are re-derived rather than remembered.
