# axiom-ast

The indexer: parsers, the symbol graph, blast radius, Zoekt search, disk I/O, SCIP ingestion.
`src/lib.rs` is 3,883 lines as of 2027-01-02 and holds several indexes that must stay in
agreement: `nodes` (symbol to `AstNode`), `reverse_deps` (symbol to dependents), and the
type hierarchy and injection tables. Anything that inserts into one usually has to update the others.
What only serves to work out edges at the end of a scan (`extents`, `jvm_files`, `pending_refs`) is not saved.

Read this before changing a parser, a symbol key, or the reference-resolution pass. Every entry
below is an incident that reached main, with the test that now stops it.

## Parsers are heuristics, not compilers

Every language is read as tokens with its brackets matched, through `src/tokens.rs` for all but C, after the
line parsers they had were measured against a compiler. None of them is one. Going by lines has already
produced: javadoc lines containing the words "the class Javadoc" hijacking the enclosing class
name; methods filed under the last nested type because brace depth was not tracked; wrapped
parameter lists dropping a method entirely; construction sites and `catch` clauses indexed as
methods; and the `current_class`-empty fallback writing machine-absolute file paths into symbol
names. Each is now pinned by a test. When adding a language or loosening a match, assume those
five are one edit away, and check the resulting index for symbols whose owner is not a valid
identifier.

`parse_by_language` dispatches on extension through `PARSERS`, which is the one place a language
is added. `AstIndex::indexed_extensions` is derived from that table and read by
`every_indexed_language_has_an_evaluator` in axiom-cli, so a parser added here without an
evaluator in axiom-vmm goes red rather than silently shipping a language that can be indexed and
not run. `SOURCE_EXTS` is wider on purpose: `json` and `toml` are walked for the environment
fingerprint and have no parser.

### `source_files` is the one list of what a tree's source is

A scan, `tree_fingerprint` and anything else that asks "has the tree changed" take their files from
`src/sources.rs`. There were two walks with a copy of the rules each. The list leaves out what the
tree's `.gitignore` names: reading past it made a repository of 709 source files a scan of 6,634, with
343 MB of generated JSON in the trigram index. It never reads the user's global excludes, because the
index has to be the same on every machine. A root that is not a directory is an error, since zero
files from a mistyped path reads as an empty project, and a file that cannot be read is named in the
summary and keeps what was known about it. `source_in` is how each of them reads one: UTF-8, or UTF-16 with
its mark, which is what PowerShell writes. What has no parser is only searched, and there a byte that is no
text is replaced. One JSON fixture in UTF-16 was a file that could not be read, and that was a reason to run
all 2,108 tests of a project after every change. `build`, `dist`, `target` and `vendor` are left out by their names,
and that hid `src/build/elf.rs` of the `object` crate and would hide a Java package `com.dist`. In `src` or
`tests` one is source unless a manifest is beside it. A linked worktree is the same repository again, and with a
few of them below the main one no name was unambiguous (#181); its `.git` is a file that leads to `worktrees`, and
that of a submodule, which is source, to `modules`. The walk asks no directory whether it is one: that was 140 of the
400 ms of each request in a tree of 5,500 directories (2026-12-30). `said_worktrees` reads what the repository keeps, and
the `.git` file of any other shows after the walk, unless the tree ignores such names. `tests/scan_skips_vendor_dirs.rs`
pins all of it.
`goes_into` asks the same walk whether it gets to one directory, for the discovery of an index in axiom-core.

### A lock is taken over by one, and given back at once

`IndexLock` is a file with a heartbeat, and one that nobody touched for 2 s is dead. Two things were wrong with it
until 2026-12-29. Everybody who waits finds it dead at the same time, and each removed it by its name, so that the
second one removed the new lock of the first and both had it: `remove_dead` looks again under a lock of the system.
The file for that can be a link that came with the repository, so it is never truncated and a link is not followed.
And the heartbeat slept in steps of 50 ms, which each release waited for with the lock still held: a write to a small
file took 159 ms, and takes 29 to 40. `tests/lock_of_a_dead_agent.rs` and `tests/lock_heartbeat.rs` pin them. The first
needs bad luck to fail: with the old code 2 of 4 runs did.

**Nothing outside the tree is read.** A repository can hold a link to anywhere on the machine it is
cloned to, and an agent that may not open `~/.ssh` may still search the index. The walk follows a link to
somewhere else in the tree and names one that leads out in the summary. A saved index and a SCIP file
name files too, and `inside` holds those to the same rule; every path that comes out of either goes
through it before it is opened, `file_of_symbol` included.

The files of a tree that SCIP indexed are listed by name, through `files_named`. An indexer can read a
language there is no parser for here, and the walk passes those over, so an edit to a C# file went
unnoticed.

### A declaration is decided from stripped text; only what is stored comes from the raw line

A repository whose subject is parsing writes source inside string literals constantly, and
matching the raw line indexed those fixtures: `blast_radius.rs::looks_like_a_pattern` existed as a
symbol because a test writes a Rust fixture as a string, which made the real function ambiguous
and got a lookup by that name refused.

`strip_comments_and_strings` preserves the line count, which is what makes indexing the stripped
lines alongside the raw ones safe, and `stripping_preserves_every_line` pins that. The raw line is
still what is stored, so a signature keeps a string the declaration genuinely contains, and
`a_declaration_containing_a_string_keeps_it_in_the_signature` pins that half.

The stripper must not move a line, and twice it did: a Rust lifetime opens with an apostrophe and
never closes one, and a backslash continuation inside a string escapes a newline.
`stripping_preserves_every_line` pins both, and runs over this crate's own source.

**`src/strip.rs` reads each language by its own rules**, chosen by the file's extension. One reader
served them all until 2026-12-24, with `//`, `/* */` and the double quote as the only marks it knew,
and a quote it misread turned the rest of the file inside out: one `/"/g` in JavaScript, one raw
string in Rust or Go, or one template literal hid every declaration below it. A 700-file TypeScript
tree was missing symbols from 23 of its files, eight tests among them. Two rules follow for anyone
adding a language or a literal:

- A quote that has to close on its line and does not opens nothing. That bounds what a shape nobody
  thought of can cost to one line.
- Code inside a string is code: `${helper()}` in a template or a Kotlin string and `{helper()}` in an
  f-string are calls, and a test that makes them has to be selected.

`tests/strings_are_not_code.rs` holds a file per shape, and Python's own half: that parser matched the
raw line after the others had stopped, so an example in a docstring was a declaration.

A backslash takes the end of its line along, and in a Windows file that is two characters. The string ended after
the first of them and its closing quote opened the next one. One such string hid 89 functions of CPython's
`test_tokenize.py`, on Windows only.

An identifier can have any letter in it. `extract_call_names` went by bytes, and the last one of `な` is a letter
in Latin-1, so `な(` was cut in the middle of a character and one such file ended the scan.

### Java, Kotlin and Scala are read by where a declaration can be

`src/jvm.rs` replaced a parser that went by single lines and wanted a modifier, an annotation it knew and a brace on
the same line. A package-private method, a parameterized test whose table takes several lines, a Kotlin test with a
sentence for a name, a `data class` and every method of a class with its brace on the next line were not in the
index. The other way round, what an anonymous class overrides was a method of the class around it.

It reads tokens, only in a file and in a type, and passes over the body of a method. Java is told by shape, up to a
brace or a semicolon; Kotlin and Scala by keyword, where lines and their indentation end what has no brace, Scala 3
included. The keywords of the two are never looked for in Java, in which `fun` and `def` are ordinary names;
`tests/jvm_symbols.rs` pins that, and `tests/jvm_layouts.rs` the shapes.

Checked against javac's own parser (2026-12-25), on 2,766 files of JDK 21 and the 3,288 of a project with many
tests. JDK: 28,251 of 43,745 methods before and 43,743 now, and 1,801 symbols that do not exist before and none now.
The project: 8,596 of 8,679 tests before and all now. What is still missing is the compact constructor of a record,
which is part of the record.

- **A definition outside a type is the file's.** The name of the file is the owner, close to what Kotlin does itself
  in compiling a top-level `fun` in Gate.kt into `GateKt`. It is checked to be a name first: an empty owner is
  exactly the condition under which this parser once wrote machine-absolute paths into symbol names.
- **An annotation makes a test when the last part of its name ends in `Test`**, as `@AsyncTest` and
  `@org.junit.jupiter.api.Test` do. A class called `...Spec`, `...Suite` or `...IT` is a test as a whole, since what
  is in it for ScalaTest and Kotest are calls.
- **The hash of a method covers its annotations**, because a test is what it is given as well.
- **A type that does not close has nothing in it that a write may replace.** With one brace missing, every method
  below ends at the wrong one.

### A Rust test is marked by its attribute, not by its name

`is_test` read only the declaration line, and `#[test]` sits on the line above. This repository mostly
names its tests descriptively, so on 2026-09-11 it held 305 test attributes, 95 of them
`test_`-prefixed, and indexed 94 tests. 210 of its own tests were filed as ordinary functions.

The cost is not mainly the count. `compute_blast_radius` only records a node whose kind is `test`,
so a test the parser did not recognise could never be selected, and a change would get back a
small, confident impacted set with the tests that actually cover it missing. That is a recall
failure, and the fifth idea in the root CLAUDE.md is explicit about which direction is unsafe.

An attribute makes a test when the last part of its path is `bench`, `quickcheck` or has `test` in it
(`makes_test`), in a `cfg_attr` too, and `quickcheck! { ... }` makes one of each function in it. The list used to be
three spellings with their closing bracket, so `#[tokio::test(flavor = "multi_thread")]` and `#[rstest]` made ordinary
functions. A name that starts with `test_` made a test until 2026-12-27, and three functions of this repository were
tests that no runner knows. It counts beside an attribute that is not known here, and for nothing else.
`tests/rust_tests_are_recognised.rs` pins both directions, a fixture in a string literal and a function
that follows a test included.

### C and C++ are read by their braces, and a call is not a declaration

`src/c_family.rs` replaced a parser that went by single lines and took one with a parenthesis that ended in
`;` for a function. A call looks like that. So `helper(y);` in a body declared a second `helper`: the name was
refused as ambiguous, and since the symbol stood where the call should have been, nothing led from a function
to what it calls. A definition with its brace on the next line was not indexed at all (#137).

Declarations are now read only where they can be, in a namespace, a type or the file, and a body is passed
over. An `#else` starts from where its `#if` was, or the two spellings of one header open two braces and close
one. A function at the margin while something is still open means that a macro held the brace, and reading
starts again there. A prototype has the kind `declaration` and is dropped at the end of a scan when the tree
defines the function, because the two are one function and one name.

Checked on zstd 1.6.0 against the 2,030 definitions `gcc -aux-info` lists (2026-12-25): the old parser had
1,299 of them and 1,208 more that do not exist, this one has 1,817. Those still missing have names that a
macro puts together, and the 162 it has beside them are in branches for other platforms or are renamed by a
macro.

### In JavaScript and TypeScript a test is a call, and set-up code belongs to every test it runs for

`src/script.rs` replaced a parser that knew the lines a few keywords start. `it('adds up', () => ...)` is not
one, so a project tested with Jest, Vitest, Mocha, Playwright or node:test had no tests in its index, only
their helpers, and every blast radius in it was empty or named functions that nobody runs. The reader works on
tokens with matched brackets. A case is keyed by its titles, `src/cart.test.ts::cart::adds up`, which is what
`-t` takes, and only in a file that is a test's or binds the runner's name by an import. Methods, accessors,
functions passed to a wrapper, assigned to `exports` or a prototype, and constants are symbols too.

Checked against the TypeScript compiler's own tree of a 662-file project (2026-12-25): 4,951 of 4,954 cases,
565 of 565 methods and 1,507 of 1,507 functions, where the parser before had none, none and 1,501. The three
cases that are missing share a title with the one beside them, and one key.

Four rules came with it:

- **A title is any text, and mostly the name of what is tested.** `is_titled` tells such a test from a
  declared one, and `keys_named` lets it answer to a short name only when nothing declared does. Without that
  `it('sum')` made `sum` ambiguous, and the edge from the test to `sum` was dropped as a symbol depending on
  itself.
- **`src/extents.rs` says whose code a line is.** The last symbol declared above it is still the answer where a
  parser records nothing. A `beforeEach`, the body of a `describe` and the top of the file are charged to every
  test under them. They were charged to the test above. A line in a nested function counts for the functions
  around it as well, and an import counts for nobody. Lines are all it knows, so where two symbols have one in
  common, `const a = f(), b = g()` or `a, b = f()`, the last is charged and `on_one_line` gives the others all it has.
- **A constructor is called by the name of its type.** `names_of` adds that name, for `constructor` and
  `__init__` alike.
- **What a bare name means is read from the file's own imports.** `app.get('/', handler)` uses `handler` without
  calling it, and `{ list: listItems }` renames `list`. The reader knows both, which looking for `name(` does not.

### Which Python tests there are, and what runs for them, takes all files

`src/python.rs` replaced a parser that kept one class name. `testOpens` in a `TestCase` was a function nobody runs
(#139), a nested class or function lost its owner, two functions called `wrapper` in one file were one symbol, and
nothing led from a test to a fixture, to `setUp` or to a constant.

Checked against Python's own `ast` (2026-12-25), on the 4,893 files of the standard library, networkx, numpy, scipy,
scikit-learn, matplotlib, pyarrow and fsspec that Python 3.11 can read: 101,689 of 125,116 functions and 13,761 of 19,581 classes before, 23,044
symbols that do not exist, and all of them now with none beside them. 12,437 module-level variables are new.

A file is read statement by statement, with its indentation, and what depends on others waits for `settle`:

- **Which methods are tests.** unittest runs `test*` in what inherits its `TestCase`, wherever that is written, and
  pytest runs that and `Test*` classes. `FakeGate::test_mode` is neither. The test that pins this was checked
  against what pytest collects.
- **A class that inherits tests is one**, as for Java, since they run under its name.
- **What runs for a test** is a dependency `x::`, all that `x` has and no step further away: `setUp` and the like of
  its class and of those above, the fixtures it asks for by a parameter or a string, and the automatic ones. A
  fixture is looked for in the class, the file and each `conftest.py` above, as pytest does, and anywhere when it is
  in none of them, because it can be imported. A parameter with a default asks for none.
- **A `pytest_*` hook is not a part of a test.** For one version it was, and one `.get(` in networkx's `conftest.py`
  made every method called `get` select all 3,611 tests.
- **A property is reached by its name**, as a method is, and what has two underscores on both sides by the name of
  its type.

**A name in Python means what the file says it means** (`src/python/names.rs`). By the last name alone each `main()` of
a project led to whoever loads the package that has a module called `main`, and `job.run()` to every `run`. Now
`names::Tree` follows an import to its module, through `__init__.py`, stars and new names, and gives keys. Easy to lose:

- **What nothing explains is all that are called so**: a parameter, a variable, a module that makes its own names
  (`globals()`, `exec`). More than `FEW` of them are one edge, the plain name.
- **What is not known has the name that it has there**, not the new one: `from made import thing as t` is every `thing`.
- **One import is `MOST_MODULES` modules at most**, and more are every one of that name. A new name that one of so many
  has for something is not seen then.
- **`import a` gets the package `a/__init__.py` and not `a.py` beside it**, as Python does.
- **A function can call another one of its name**, `def stop(): gate.stop()`, and in Python that is an edge. It is no
  reason to think that the method is used, or `super().draw()` would hide that nobody else names `draw`.
- **A method that is read and not called is handed on**, and counts when there is a method of that name.

Judged against what ran: the calls that 3,611 tests of networkx make themselves were recorded with `sys.setprofile`.
Of the 6,283 to something the test names, 4,935 were in the graph and 6,260 are. Of all functions that a test runs,
however deep, depth 1 selects 20% instead of 9%, and 48% of what it selects does run the function, where 59% did.
What it cannot see is an operator on a value whose type nobody writes, `G[1]` or `len(G)`.

### No file takes the server down or keeps it busy

A repository can hold any file. A parser that calls itself for each bracket overflows its stack on a 60 KB file of
open brackets, and that ends the process; one that reads on from each bracket to the end of the file takes
minutes over it; one that copies what it has read at each `#if` runs out of memory. `script.rs` and
`c_family.rs` did all three until an automated security review pointed at the first (2026-12-25). They now stop following
declarations in declarations at a depth nobody writes, look ahead a number of steps that is proportional to the
file, and store a declaration's own text and not its line, which in a minified file is all of it.
`tests/hostile_sources.rs` gives every parser 60,000 levels of each shape. Add the shape there when a parser learns
one. It hands the text over directly, because through the disk it times the virus scanner.

Two more ways were found by looking for the pattern after a second review. **Two lists that multiply:**
`Map<A, B, ...> a, b, ...;` kept each name with each type, and 40 KB of that ran for over ten minutes. Keep the
two lists, and charge a limit for what is written and not for what is read: a third review found one name that
3,000 imports end in, and one method that gives 3,000 types to each of its 3,000 callers. Set-up code and the tests
it runs for are such a pair in every language, which is what `share` is for: the first test gets it all, and the
others have what the first one has. An import that names 3,000 things and its 3,000 users are another, and so is
`a0 = a1 = ... = 1` with the hash of the statement for each name; `Text::import` and `Text::body` keep a digest of
what is long. **A name that is copied for everything below it:** a key has the names of what is around it, so a class
with a name of 20 KB and 3,000 methods made 60 MB of keys. A name of over `LONGEST_NAME` bytes is none, a title
is cut there, and `fits` holds every key to `LONGEST_KEY` beyond the path of its file.

### A test is a test by the name of its file or directory, in whole words

`is_test_path_or_file` is the one place that says which files are tests. C and TypeScript looked for "test"
anywhere in the path, which `src/latest.c` and `src/inspector.ts` have, and the directories were looked for
between two slashes, which `tests/a.rs` at the root does not have. Where a file declares its tests with a
framework's macro, by GoogleTest, Catch2, doctest or Boost, those are the tests and its functions are helpers.
The key has the name the framework runs the test by: `Suite.Name` or the title. JavaScript is the same.

### In Go a name says what it means, and an edge is a key

`src/go.rs` replaced a parser that knew `func` and `type` at the start of a line. A type in `type ( ... )`, every
constant and variable, benchmarks, fuzz tests and examples were not in the index or not as what they are, and
`t.Run` in a test led to each method called `Run` in the tree.

Go is the one language here that can be resolved without a compiler: a name that stands alone is of the package,
which is the directory, and one behind an import is of that package. So `settle` gives keys and not names, once
every file is read, and `record_references` leaves Go alone. `go.mod` says which directory an import means, and
without one it is the directory the path ends in.

- **A method is looked for in the type of the value it is called on**, where that is written: a parameter, `var x T`,
  `T{}`, `&T{}`, `new(T)`, a conversion, or what the function that made it says it returns, read in that function's
  own file. `Local` keeps this block by block, because `x` in an `if` or a `case` can be something else. A value
  that does not say it goes by the name of the method, as in the other languages, and that is never narrowed by a
  guess.
- **What nobody calls by name belongs to its type.** `String`, `ServeHTTP` and the like are called by Go's own
  packages, so whoever mentions the type has them.
- **What runs for a test**: `TestMain` and each `init` of the directory, what `var _ = Describe(...)` holds, and the
  methods of a suite for the test that hands it over, with those of the types in it.
- **A test is what `go test` runs**: in a `_test.go` file outside `testdata`, with the right parameter, and an
  example only when it says what it prints.

Checked against `go/parser` on Go 1.24's own source (2026-12-26), 6,976 files: 56,112 of 56,112 functions, 27,569 of
27,576 methods, 13,514 of 13,514 types and 113,756 of 113,760 constants and variables, with none invented outside
files that are wrong on purpose. The parser before had 27,442 methods, 12,452 types and 1,046 that do not exist.

Judged against what ran: 1,113 tests of 23 packages were each run alone with coverage (2026-12-26). All are in the
index, where 966 were. Of the 32,227 functions they ran, 2 cannot be reached from their test. At depth 1 the answer
is right for 14.8% of what it selects, where it was 7.0%, and at depth 8 it has 96.8%, where it had 87.6%.
Knowing the types of values halved what depth 1 selects. The 194 hits that left depth 1 with it are at depth 2 to 4,
where the call is: they had been found by a name that something else shares.

`tests/go_symbols.rs` and `tests/go_edges.rs` pin the two halves.

### In Rust the modules and the `use` lines say what a name means

`src/rust.rs` and `src/rust/names.rs` replaced a parser that went by lines and kept the names it saw. `Vec::new()`
led to every `new` in the tree, so each test of this repository was selected for most changes, and constants, type
aliases, macros and what is declared in a function were not in the index, so nothing led through a table such as
`PARSERS` (#136). `settle` gives keys, as for Go, and `record_references` leaves Rust alone.

- **A path is followed through what `mod`, `use`, globs, aliases and `Cargo.toml` say.** `crate::` is the crate that
  the file is in, a library goes by the name in its manifest, and a workspace can call a package something else. A
  `use` that leads nowhere can mean the one thing here that has the name, since a tree can be a part of one.
- **A method is looked for in the type of the value it is called on**, by `Locals`, block by block, which Go has as
  well. Where nothing says the type, it is any method that can be called there: one that takes `self`, that is not
  private to a module elsewhere, and that is in a package this one needs. Those are the compiler's own rules, so
  none of them loses an edge. `Files` that no `mod` leads to are not held to them.
- **What nobody calls by name belongs to its type**: `fmt`, `drop` and whatever else a trait from outside asks for.
- **A test that starts a program** by `CARGO_BIN_EXE_name` or `cargo_bin` depends on its `main`.
- **A name from outside is a dependency too**, as in Go. The first version of both dropped it, and a verdict key was
  given that no upgrade of a library moves. A glob or a trait from outside has no name to write down, so what is
  unexplained beside one depends on the `use` itself.

Checked against `syn` (2026-12-26) on 384 crates, 11,728 files: 566,322 of 566,339 declarations, and 2 that are not
there. All that are missing but one are in a directory called `build` beside a manifest. The parser before had
191,047 of them, one constant among 280,268 included, and 31,537 that do not exist.

Judged against rust-analyzer's references in this repository: 5,476 of 5,509 uses of one declaration by another are
in the graph, and 482 that are not uses, most of them `.as_str()` on something whose type nobody writes. Before
there were 31,688 edges and 4,292 of them were right.

**Measure the time on real crates and not only on hostile ones.** The first version took 20 seconds for typenum, which
is 1.2 MB: every mention walked all impls that share a method's name. What is looked up by name is now a table by
owner and name, and a list goes no further than what shows that there are more than `FEW`.

What still goes by its name alone is what a macro writes, and the parts of a tuple or of a `match` on something whose
type is not written.

`tests/rust_symbols.rs` and `tests/rust_edges.rs` pin the two halves.

## Symbol keys

### A key is relative to the scan root

`key_under_root` returns the path below the scanned root with forward slashes and no absolute
prefix, so a Rust symbol is `crates/axiom-ast/src/lib.rs::AstIndex` and not a path starting at the
drive letter. That is what makes the index committable and a ledger's `commit_merkle_root`
comparable across machines; `tests/keys_are_portable.rs` pins that the same source under two
directories indexes identically.

The filesystem still needs the absolute path, so the scan root is kept in `scan_root`, the
per-file root in `file_roots` (one index can hold two subtrees scanned separately), and re-derived
on load from the index's own location, the parent of its `.axiom`, so a repository that moved
still resolves. `file_of_symbol` joins it back on and returns an absolute path, and it is the one
accessor that reaches a real file; a test that read the key prefix as a path directly had to move
to it.

### A nested type has the types around it in its key

`a.Gate.Key::turn`, and not `a.Key::turn`, since 2026-12-28. Two types in one package that both have a `Builder` were one
symbol before, with the edges of both. What is in a companion object without a name belongs to the type around it, as
Kotlin code writes it. A recording from before has the short keys, so its tests of nested classes are new to
`axiom affected`, and it runs them until the suite is recorded again.

### A Rust symbol is keyed by every block it sits inside, and `mod` is one of them

`impl` and `trait` were tracked and `mod` was not, so two modules declaring the same function were
one key: the second `index_node_at` overwrote the first and the surviving node carried the second
declaration under a name that reads as either. A key has everything around it, so a
function inside an `impl` inside a `mod` carries all three, and so does one inside a function. A bare module
declaration with no body has nothing in it, or every symbol below it is filed under a module
whose body is in another file. An `impl` is named by the first name in its type, `unit` when it has none.

Twins guarded by mutually exclusive `cfg` attributes stay one key on purpose: they are one name in
one scope and only one is ever compiled, so a single node with both declaration lines recorded is
honest rather than a gap.

Before the enclosing-block fix, the two `search` methods then in `lib.rs`, one on `AstIndex` and one
on `ZoektIndex`, were one key: the second overwrote the first, and the declaration line recorded for
the key moved with it, so every call inside the first was charged to whatever symbol preceded it.
`symbol_lines` therefore keeps every declaration line for a key rather than the last one parsed.

### A short name is not the last dot-separated segment

`simple_name_of` distinguishes a package-keyed symbol from a file-keyed one. Splitting on the last
dot unconditionally took the file extension for a package separator: every Rust symbol reduced to
`rs`, and the fallback search matched that against every Rust symbol in the index. The blast
radius for anything in this repository was every test in it. A Java-only fixture suite cannot
catch this, which is why the tests scan Rust and Python side by side.

The fallback reads the symbol path, and only the symbol path. `signature` holds the declaration,
and matching a name against that would put every test whose declaration mentions it into the
answer, which is the same loosening wearing a different hat.

### A node's hash covers the body

It used to cover the declaration line alone, so editing what a multi-line function does moved
nothing, which defeated the verdict cache at its foundation: `closure_hash` is a digest over node
hashes, so a changed body left the key where it was and a cache would report a pass for code that
changed, past every guard because the closure still looked complete.

`source_span` bounds a body, wrapped declaration included, with `body_span` for what it cannot
close, and `index_node_at` takes it as a separate argument so `signature` and `source_range` keep
meaning the declaration. Until 2026-12-24 it was `body_span` alone, which follows indentation when the
declaration's first line opens no brace: a parameter list wrapped by rustfmt or black ended the body
before it began. The test guarding the property could not see it break: its fixture was a
one-line function whose body sat on the declaration, so the hash moved for the wrong reason. It is
multi-line now. Any cache-audit or cache-validate figure taken before this rests on hashes that
did not cover the code and is not comparable with one taken after.

### One key can stand for several declarations, and the same tree gives the same index

An overload, the two halves of a `cfg`, and a Java class that several modules declare each share one
key. `joined` makes one node of them: it depends on what any of them depends on, is a test when any is,
and its hash moves when any changes. Keeping only the last one lost the edges of the others.

"The last one" was also not the same one twice. Files are parsed in parallel, and each is parsed into
an `AstIndex` of its own so that `absorb` can add them up in the order of their names; parsing straight
into the shared index left a key to whichever thread finished last. `node_hash` covers the
dependencies in the order they are listed, so nothing that builds that list may iterate a hash set:
the Java parser did, and gave every Java symbol a new hash on every scan.
`tests/scan_is_deterministic.rs` pins both.

### `source_range` is a line range and `signature` is the declaration

`source_range` is one-based and inclusive over the file `symbol_path` names, so a line range
printed from that file shows the declaration, and it spans several lines for a wrapped parameter
list. A zero range means no position was recorded, which is what a node inserted by hand through
`index_node` has. `tests/source_positions.rs` pins both against the fixture files it writes.

They used to hold a length rather than a position, and a copy of a field the response already
carries. That was not cosmetic: `cache-validate` located symbols by `source_range`, edited from
line zero to that length, which on a short file is all of it, and reported that mutating an
unrelated symbol broke a test only one other symbol reaches. What still cannot be read off the
node is where a symbol ends: the range brackets the declaration, not the body, and it describes
the file as it was scanned. Anything mutating a symbol has to find it in the file as it is now, with
`locate_source`.

`locate_source` is the one that decides which lines of somebody's file a source write replaces. It
parses the current text again with the same parser, so the symbol is recognised by its index key
rather than by a first name match, and refuses a symbol that is gone, declared twice under one
key, or whose end its brackets do not show. `source_extent` also says where what is above it starts, in two
ways: `above` reaches back to the item before, for a check that must not miss an attribute, and
`leading` holds only what is the symbol's own, for an edit that must not take a section comment or an
`#endif` along. `replace_lines` in `src/edit.rs` makes the edit and refuses one that changes what the rest
of the file declares. `tests/source_extent.rs` pins the shapes.

## Dependency edges

### A Java method has what its own code can get to

Every node of a Java, Kotlin or Scala file used to have every import and every type of that file, and the
return type of an accessor was looked up when a question was asked, in one table for the whole tree that
held one type per method name. All tests of a file were selected together, and `analyze()` on 90 detectors
returned whichever was parsed last. Two steps replaced both (#142):

- **`src/jvm_uses.rs` follows the names within the file.** A method has what its lines mention, what the
  helpers, fields and nested types it mentions do in turn, and what is written on the types around it. A test
  also has what runs for it without a mention: `@Before...` and `@After...` methods, initialised fields,
  blocks, constructors, what overrides a method of a class above, and what `@MethodSource` names. A type has
  everything in it and every import, which is what `closure_hash` needs. Where a method says what it is called it
  mentions nothing (`named_at`): `empty()` in two `@Nested` classes of one file had each other's edges, so a change
  selected both. Of the 37,750 symbols of async-test-lib 512 had such edges, and no test that ran a method is missed
  without them (2026-12-28).
- **`Tree` works out what a call gives, when all files are read.** `door.check().verdict` names neither type.
  Each type's methods, fields and record components are kept with the types they give, and looked up for the
  types a declaration mentions and those above them, until nothing is added.

A class called `...Test` was a test itself and stood for all that is in it, which selected whole classes again.
It is a class now when its tests are in the index. One that extends a type with tests in it stays a test, since
those run under its name and no symbol says so. A Kotlin or Scala function outside a type has the kind
`function` and is reached by its name alone.

Following is limited per file, or one in which every method calls every other takes the square of its size. No
limit drops an edge in silence: a method that ran out has a dependency `pkg.Type::`, all of that type, and the
walk treats it as just as near; a function in no type points in the same way at the first one that ran out,
which has all that the file mentions; and of the declarations whose calls give too many types, the first has
every type that any call gives, and the others point at that one. Measure what real files need before setting
such a limit. The first was 200 steps for each word, and cut 2,600 methods of the JDK short. Set one for each
declaration where the work is shared between threads: what is left of a common one depends on who came first.

The walk has to follow a `::` when it meets the name in front of it and not when it goes on from there, or
something else at that depth has led to the same place by then, one step further away.
`a_call_that_gives_too_much_misses_nothing` found that.

Judge a change here against bytecode and not by the size of the answer. On async-test-lib (2026-12-25), 6,249
tests reach 18,246 types within their class according to `javap`. The edges held 14,389 of those before, with
whole classes selected, and 18,230 now, while the tests selected for those types went from 83,369 to 67,771.
The first version of this passed every fixture and had lost 1,259 real edges, all through types that a call
returns and nobody writes down.
The index of that project went from 223 to 41 MB, and of the JDK's 2,766 files from 243 to 77 MB.

`tests/jvm_edges.rs` pins each way a test gets to a type. Comments and string literals are stripped first,
because matching raw file text turned every javadoc mention into a dependency.
`test_e2e_comment_stripping_and_class_literal_dependencies`,
`test_e2e_same_package_dependencies_blast_radius` and
`test_e2e_accessor_return_type_dependency_resolution` pin that from the outside.

### In Java, Kotlin and Scala the imports say what a type name means

Types went by their last name until 2026-12-28. One private `record Path` in a test of async-test-lib stood for
`java.nio.file.Path` in each file that reads one, and `Key`, `Entry` and `State` did the same, so half of the graph was
edges that no compiler sees (#160). `src/jvm_names.rs` says what a name can mean, once every file is read:

- **An import hides the package and every `*`**, and one that leads out of the tree means nothing here. In Scala it
  hides nothing, since it can be inside the one method that it is for.
- **A type declared around the name comes before an import**, and one that a type above has is added to what else is
  found. A class without a name or in a method can inherit one too, and the reader notes that (`extends_inside`).
- **Where the rules leave a doubt, a name means all that it can.** `gate.new Key()` is a `Key` in any type, a module
  that is imported can have any type, and in Scala a name that is found nowhere is each one of that name.
- **A dependency has a mark in front while a scan runs**, `WHOLE`, `INHERITED`, `MEMBER`, `STRING`, `IMPORT`, `CARRIED`
  and `BROUGHT`. None is left in the index.
- **What an annotation carries is for who carries it** (#169). `@ExtendWith(Ext.class)` on `@AsyncTest` runs for a test
  with `@AsyncTest`, so `brought` gives it to that test and not to the annotation. As an edge of the annotation it led a
  listener that asks `isAnnotated(test, AsyncTest.class)` to all that the annotation brings. In Java an `@` shows who
  carries one. In Kotlin and Scala any mention counts as that, and so does a class literal that goes to a method which is
  not in `ASKS_FOR_IT`. An annotation that would bring more than 100 names, or more than 3,000,000 in all, has them itself
  again, which selects more and misses nothing.
- **The supertypes and the injected types are keys as well**, and a type from outside goes by the path of its import.
- **A name can stand for 100 types and the names of a file for 1,000,000**, counted at each mention, and past that a name
  is its last name again, which selects too much and misses nothing. The largest count in 10,000 files that people wrote
  is 235,000. Without the second limit a file of 1.1 MB took 2.8 GB and more than a minute.

**A string can name a type**: `Class.forName("a.Gate")`, `@MethodSource("a.Gate#cases")`, `ROOT + "Gate"` in what writes
bytecode. The old graph had none of these, and it did not show: chance had linked the same code by some last name.
Without strings 253 pairs of a method and a test class that ran it were missed in async-test-lib, in 142 classes.
Nothing is called on a type that only a string names, so `given_by` leaves it out. `src/jvm_strings.rs` takes out the
strings by which nothing is loaded, and only where the file itself shows that (#168):

- **What an annotation tells people or the compiler.** All 44 annotations of VibeTags have the retention SOURCE, looked up
  in the jars from 1.0.0-RC3 to 1.5.0, and nothing loads what `SuppressFBWarnings`, `Disabled` and `DisplayName` say.
  The import has to say that it is that one. `@AIKeepInSync(mirrors = ...)` had led to the tests of another class.
- **What a name is only compared with**: `name.startsWith("a.Gate")`, a private constant of which every use is one, and a
  private list that a loop compares one by one. `SiteCapture` of async-test-lib looks for a list of its own classes in each
  frame of a stack, and 1,447 tests led to them by that. This is not done in a test, which compares with what has just run,
  nor in Scala, nor in a file with a word like `forName` or `load` in it (`LOADS`), since a name can be loaded once it
  was compared.

Judged against class files (2026-12-28), as "the graph had this edge and has it no more": 3 of 30,674 on
async-test-lib, 11 on guava, 5 on jackson-databind, 0 on caffeine. Each was there by chance, as another type of that name was
mentioned, and each is still reached, in two steps. The edges in all went from 438,160 to 265,709 there, from 251,279
to 189,994 on guava and from 2,780,430 to 2,033,681 on JDK 21.

`tests/jvm_names.rs` has a tree for each rule, with what a name must not mean beside what it must.

### Everything else is resolved by name

What a name in Python means is looked up first, see above; this is for what that leaves open.
Python, TypeScript, JavaScript and C/C++ had none of that: their parsers recorded each
file's import lines verbatim as every node's dependencies, so `reverse_deps` was keyed by strings
naming crates outside the tree and nothing ever resolved to an indexed symbol. `record_references`
and `resolve_reference_edges` supply the missing pass: references are collected per line while
parsing, then, once the whole tree is read, each is charged to the symbol whose code it is in, by the
extents its parser recorded, or else to the last symbol declared above it,
and kept only if some indexed symbol answers to that name. The pass runs at the end of
`scan_directory` because a file that references a symbol defined further down the walk cannot be
resolved when it is read. `tests/blast_radius.rs` pins it.

### `reverse_deps` is keyed by the name a caller writes; its values are full symbol paths

The traversal has to look up both on each hop. Looking up only the path found nothing after the
first step, so every transitive layer was silently empty for the file-keyed languages.

Its entries are in the order of the symbols, and everything else `compute_blast_radius` takes out of a hash
map goes through `in_key_order`. Which path is given for a test is the first one the walk meets, so without
that the same question had another answer in every process.
`the_same_question_has_the_same_answer` pins it.

### What may be left out is not what to run first

`compute_blast_radius` stops at a depth, so a test it does not name may still fail. `tests_reaching` in
`src/affected.rs` follows every edge from many symbols at once, and is what a run that leaves tests out has to ask.
It adds one rule: a member that nobody names belongs to its type, because a base class outside the tree or a name in
a string can call it. It goes through the users of a name once, since every method of a Java class has the name of
its class.

What a diff changed is worked out in `src/change.rs`: `file_change` cuts the old and the new text of a file into the
lines of each symbol and the rest, and compares those. A type stands for its header and not for its methods, or an
edit to the last line of a class changed the class and all who mention it. An import is given back as the names it
brings in. Rust and Go resolve a name by what is declared around it, so there `differs_from` compares the graph with
the one from before. `tests_to_run` adds the tests that read files by a path they put together
(`WHERE_IT_IS`, and `WHERE_IT_STARTS` for `Path.of("")`), which no edge can show. Before the second, 61 test files of
async-test-lib that look for the root from there were selected by chance or not at all. It is matched as a whole call,
since `setContextPath("")` has `Path("")` in it, and `accept(new File("."), "a.txt")` opens nothing. That one line ran
1,088 tests more for every change; now 195 of 10,919 always run. `tests/change.rs` and `tests/affected.rs` pin these.

**A test of the JVM that opens the changed file by its path is one of them** (`src/opens.rs`, #207): `Path.of("src/main/java")`, a
constant with that in it, `new File("../core/src")`. Maven and Gradle start a test in the directory of its module, so such a string leads
into this tree, and it counts for the files that it leads to and for no others. What is told to something else does not count,
`dir.resolve("src/main/java")` or `write(dir, "src/main/java")`, since a made-up project is written like that and `dir` is found by
`WHERE_IT_IS` where it is this tree. Judged against the files that recorded tests opened (2027-01-02): with a comment changed in each of 149 files of codekoll, 148 of 149
pairs of a file and a test class were missing and now 24, and with a new method in each of 29 files of async-test-lib 27 of 147 and
now none, for 1,146 tests on average where it was 1,105. Over 158 commits of eight projects the mean stays at 47.6%. The 24 are one test that runs
a program, and the program looks around itself. Only a recording shows that. Python, Rust and Go have the same gap, which is open (#215).
A path into `target/classes` or `build/classes` leads to the sources that are compiled to there (`sources_of`), by the package and the class
if it has one; Kotlin and Scala may leave directories of a package out, so there it is all of the module. None of ten cloned projects has
a test like that for its own classes, so this is pinned and not measured. It selects no test more in the 158 commits.
Who uses ArchUnit, `ApplicationModules` of Spring Modulith or Konsist reads a whole project and always runs (`WHERE_IT_IS`).
`a_test_that_opens_the_sources` in axiom-core has a case for each rule.

**What runs without a call is in `src/loads.rs`.** A view of Flask, a Spring controller behind `MockMvc`, a function
that a module calls at its end, an `init` of Go, a hook of pytest and a set-up file of vitest all came back as changes
without a test (2026-12-27, 13 of 20 small projects). `walk` asks it at each symbol. It is read from the texts when
somebody asks, is not saved, and `compute_blast_radius` leaves it alone, because whoever loads a file is often
everybody. Rules that are easy to lose:

- **Only a call runs something on load**: a name that is called or given to a call outside every function body. What
  is asked of a name from outside the tree is not ours, or `os.environ.get` runs each `get` there is.
- **A decorator that is a function of a module keeps nothing.** `@app.route` hands a function over and
  `@nx._dispatchable` does not. When `import networkx as nx` was misread, a change in networkx selected 92% of the
  suite.
- **A name can be another one on the way.** `from m import a as b`, a default import and `export { a as b }` are
  followed, and a name that the file declares itself means that one.
- **Who reads the tree is followed without it** (`tests_that_read_the_tree`). An extension that JUnit is told of by a
  service file looks for its own directory, and it runs for every test. Followed by `loads`, that made each of them a
  reader: a line in a workflow of async-test-lib selected 10,856 tests, where 10 have something to do with it.
- **A service for tests is for the tests that can find it** (#173). `provides_in` takes the files of those, which
  `services.rs` in axiom-core reads out of the builds. Who names the service in the tree is followed as well.
- **An annotation processor is for who has what it writes** (`loads/processors.rs`). The compiler runs it, and its service
  is one of the JDK, which is for all tests. It has the code that it writes in strings as well, so a change in what that
  names selected all of blindbean: 325 tests for one line of the processor, where it is 94 now. Three kinds of code count:
  what has one of its annotations, what names a class that is nowhere (`lines_for`), and what starts a compiler. One
  that does not say its annotations in strings, or that writes more than classes (`GOES_FURTHER`), is for all as before,
  since what it writes can be found by more than a name. A name is nowhere by the rules of Java: a class of that name in
  another package does not explain it, and after `import java.util.*` one that looks made, with a piece of a string of the processor or
  the name of a type in it, is taken for one that is. `@AutoService` registers as a service file does, and had not been
  read before. What KSP runs is for all.
- **A container leads to what names it and not to the whole file.** The symbols on the lines whose code names something of
  `STARTS_A_CONTAINER` count, and the file as one that is loaded. A comment, a string and an import start nothing. A
  class with tests in it is not looked for either, unless its annotation makes a bean: `@DisplayName` on a test led
  through every test that starts Spring. Without these two, a change to a test of async-test-lib at `4324b18cd`
  selected 43.3% of the suite on average, and with them 22.3% (2026-12-27, 301 tests sampled).
- **`untested` says whether it is certain.** In Rust, Go and C it is, unless the way led to a `main`. Elsewhere no edge
  is no proof, and `axiom-core` makes it a reason to run everything.

`tests/runs_on_load.rs` pins each, with what must not be selected beside it.

Checked for processors on blindbean (2027-01-02), whose tests use eight generated classes: of 836 pairs of a method and a
test class that ran it none is missing, before or after, and a change to one method selects 15.4% of the tests on average
where it was 29.2%. Over 156 commits of eight projects the mean went from 47.5% to 43.6%, and none selects more. What really fails
was asked as well: a fault at random in the main code, and the whole Maven suite for each. Of 62 faults in three projects (common-license-lib,
codekoll, blindbean) 22 broke something, and of 102 pairs of a fault and a test class that failed by it none was missing.

**What is in a file for tests of Python counts for the tests that can load it** (`src/loads/apart.rs`). A helper called
`_run` has the name of a method the program calls, so a change led into it and on to the tests that use it, file after
file: in a project of 2,108 tests, every one of them for the median function. The walk puts such a file aside and goes on
from there for the tests that can load it, and at the next such file for those of them that can load that one, too.
Rules that are easy to lose:

- **A test that loads something and does not say what can load anything** (`loads_unknown`), and so can whoever loads it.
  `import_module("shop.gate")` says it, and `pytest.main([__file__])` runs its own file.
- **`conftest.py` is loaded by all tests below it.** Tests in other languages are looked for without this limit.
- **Only files for tests are such a limit.** A test can come to a module of the program without an import that leads there.
- **There are `MOST_GROUPS` walks at most.** The files that are left then are one group, which can find a test too many.
- **A function that runs on load and only keeps what it is given leads nowhere.** `globals().update(table)` in an
  `__init__.py` ran every function in the table for whoever loads the package. `Reader::runs` says what one runs, and
  gives up when it calls a value, gives a table away, has a `lambda` or stands on one line, `def go(): tool.run()`.
  For one commit such a line was not looked at, and what it runs had no test.
- **`__file__` after `sys.path`, in `pytest.main` or in front of the name of a file reads no tree** (`goes_on_from`), and
  a changed file that is no source is looked for by its name. It made 2,108 of 2,108 tests always run, and now 113.

Checked on 2026-12-29 against the functions that each test really ran, recorded with `sys.setprofile`. Of the project
with 2,108 tests 300 functions and classes were drawn: a change selects a median of 993 tests where it was all of
them, and 1 of 9,132 pairs is missing, a class that a program only defines. For 337 of networkx the mean went from 1,801 to
1,347 of 4,258 tests, and for all 398 of glom from 153 to 131 of 182, with 0 of 23,393 and 0 of 3,714 missing. It costs
some time: on sympy and pandas together, 71,996 symbols, 60 answers take 33 seconds where they took 29, and a scan 2.0
where it took 1.7. Compare two versions one after the other: a busy machine made the old one look twice as slow.

**In Java a method is for who says its name** (`src/jvm_calls.rs`, 2027-01-01). The graph has types there: whoever mentions a
class was a user of each method in it. So a line in a small method selected all who have the class, all who have one of
those, and so on. Two rules narrow that, as the least answer over sets of tests, and only among the tests that the walk finds:

- **A class is for who says it in their own lines**, and for those who can get to one of them. The graph has more: a test that
  gets a `Gate` from `hall.gate()` depends on `Gate`, and here it comes by `hall`, which says it.
- **A method is for who says its name and has one of the types that it can be called on**, its own, those above and those
  below, or is in one of them. That last part has the type itself in it: a field, a `static` block and the short constructor of a
  record are a part of that. For one evening they were not, and 93 test classes of codekoll that run `RuleId::isValid` were
  left out.

What is not understood goes by the class, as before. Each of these is a way to miss a test, with a case in `tests/jvm_calls.rs`:

- **What is called without a name**: a method with an annotation, unless that is for people or the compiler (`SAYS_NOTHING`),
  those in `FOUND`, and what can override a method of a type from outside. What the types of the JDK call is in `called_by`,
  and that goes by the imports of the file, since `org.bus.Function` is none of them. A type that is above one below asks too.
- **A name in a string** (`names_in`), with `get`, `is` and `set` in front of it, and in C, C++ or Rust that looks for methods
  (`FROM_NATIVE`).
- **Getters, setters and the parts of a record where something in the tree reads properties** (`READS_PROPERTIES`): Jackson
  calls them all.
- **What a file without a parser names**, a `.xml`, a `.yml` or a template (`NAMES_CODE`), is for all. Nobody scans those, so
  `loads` compares their stamps when somebody asks. One that is not read, for its size or for a key in it, can name anything
  and ends all this for the tree.
- **`getMethods` and `invoke` in one file** can call any method. In async-test-lib that is the runner of most tests, and without
  the rule 15 pairs of a method and a test class are missed there.
- **Who reads the file of a class reads all its methods** (`READS_CLASSES`, a string that ends in `.class`, and one in `.java`
  beside `getName`), and calls none.
- **Who says a class with tests can run those** (`those_that_run`): `selectClass(GateTest.class)`, also for a class below it or
  around it. A logger in the class says it as well and runs nothing.
- **Who inherits a test runs it under its own name**, and tests that go on from each other (`GOES_ON`) select each other.
- **Kotlin and Scala are users wherever the graph has them as some**, since a property and an operator say no name of a method.
- **A caller that nobody is seen to call is for whoever has its class**, also in the middle of a way.
- **A file that says more than `MOST_WORDS`** ends all this for the tree, since any call could be in it.

Three things keep it fast. Users that many methods have in common are one node (`NAMED`, `CUT`, `ANY`, `OTHERS`, `SAID`), those who
hand on come first (`in_order`), and what a file says is kept by its hash (`KeptByFile` in `src/kept.rs`). The first version took
the last one off a list, and one answer on async-test-lib took 30 s. The third did nothing until 2027-01-02: `axiom-core` makes a
new index for each answer, and only one that comes from `beside` has what the last one read. Put into it only what follows from
the name and the text of one file, or an answer is about code that is no more. `who_says` has two ways to one answer and takes the shorter one, so a hole in
one of them does not show in a small tree: `both_ways_to_the_callers_give_the_same` is for that.

**A recording does not show all.** It has the methods that a test ran, so the two rules above, of the class file and of who runs a
class with tests, were missing with 0 of 14,195 pairs missed: a test that reads bytes runs nothing, and the second was hidden by a
rule that selected too much. `tests/record_says_what_each_test_ran.rs` in axiom-cli was red for the first, and looked like a test
that only had to get new numbers.

**Break a rule and see a test go red before trusting this file.** The first 15 tests let nine of the rules go unnoticed, since a
method without any other caller falls back to its class and is right by luck. Each fixture has a direct caller beside the other one.

Judged against recordings (2027-01-01): of 14,195 pairs of a method and a test class that ran it, in three projects, none is missing,
before or after. In codekoll a change to one method selects 29.5% of the tests on average where it was 40.5%, in blindbean 29.2% and
34.2%, and in common-license-lib 15.5% and 21.5%. In async-test-lib 1 of
18,892 is missing over every 20th method, and it is the `RaceFixture` described below. Nothing is gained there: a change selects 26.3%
on average before and after, over every 40th method, since each test goes through one runner. A recording is what helps with that.

**In JavaScript and TypeScript a test is left out when it does not load the changed file** (`src/loads/modules.rs`,
#162). The graph goes by names, and `describe` is a call in every test of vitest and was a function in a script of
Python: over 417 symbols of llm-fw, a change selected a median and a mean of 100% of its 5,113 tests. So
`tests_reaching` asks `Loaders` as well, which is everybody who loads one of the changed files, however far away. Rules
that are easy to lose:

- **Only a test of which it is known what it loads is left out.** One with an `import()` or a `require` of something
  that is put together, a glob, a package that no manifest declares or that loads files by itself
  (`LOADS_BY_ITSELF`), a program or a thread that is not named, or `cwd()`, is `open`, and so is whoever loads such a
  file. For those the names decide, as before. A new way to load a file belongs in `reach`, or a test is missed.
- **A file that no test is known to load goes by the names too**, or a script that a test starts by a name it puts
  together would have no test at all.
- **A test that starts what it is told, and says `node` or `sh` somewhere, is open.** So is one that asks a server on
  this machine and loads nothing that listens, and one that loads nothing of the project and talks to something.
- **An import of types is no import**, unless `ts-jest`, `ts-node` or `tsd` is declared, which check the types of what
  they load. `split('.')` is none either: read as a path it made every such file load the `index.ts` beside it.
- **What a runner's configuration says is not loaded by the tests**, only the files that it sets up are.
- **Strings that name a file count as loading it**, since reading one or starting it takes no import.

`tests/what_a_script_test_loads.rs` pins these. Without the second half, the `open` ones, 8 of its 17 tests fail.

Checked on 2026-12-29 against what really ran, not against the graph: each module of llm-fw noted the test file that
loaded it while its unit tests ran. The 288 files whose tests can be left out loaded 7,556 modules, and the graph has
every one. It also has all that the bundler esbuild puts together for each of the 416 test files, and for the 51 of six
smaller projects. A change to one of the 417 symbols now selects a median of 41.3% of the tests, a mean of 39.1%, where
the test files that load the changed file are a median of 21.9%.

Then 14 functions of llm-fw, drawn from the 1,631 that TypeScript's own parser finds, were each made to throw. 13 of
the changes broke something in the unit suite: 3,805 tests failed, 2,072 of them for one function, and 83 files did not
load. `axiom affected` had all of them and listed 46.6% of the tests on average. No miss in 13 changes leaves room for
one in up to 21% of them (95% confidence). The end-to-end tests were not run: for 13 of the 14 every one is selected.

Judged against what ran (2026-12-27): of the 94,996 pairs of a function of networkx and a test that runs it, 2 are
missing, and a change to one function selects 16.6% of the suite on average and 0.8% would do. It was 12.1% before what
runs on load counted.

On async-test-lib a change selects 43.4% of the tests on average over all symbols, tests among them, and the references
in its class files 32.7%, class by class. The mean hides two kinds of symbol. Of the main module 415 of 7,458 were asked
at `4d90f66b8` (2026-12-27, without what runs on load): the median and the 25th percentile are both 98.5%. For a test
the median is 0.17%. Part of the first was not real, see the names of types above. With
the names read by their imports the main module's median was 93.9% (2026-12-28), and 100% with what runs on load: a
listener that a service file starts for each test mentions `AsyncTest.class`, and that annotation led to the detectors.
It is 79.4% since what an annotation carries (#169), who can find a service (#173) and which strings load nothing (#168)
are read. The first two alone moved it by nothing, since each of the three ways led to the same code. If no string may name a
type it is 79.1%, so strings have no more to give, and a recording is what gets below that. Over every 25th symbol of the
whole tree, with what runs on load, the mean went from 45.3% to 24.4% and then to 17.4%: for a test from 20.7% to 2.7% to
0.7%, for a helper in a test file from 29.2% to 2.1% to 0.8%, for all others from 81.7% to 65.6% to 48.5%. The 195 tests
that always run come on top.

Of the 401,300 pairs of a method and a test class that ran it there, `axiom affected` misses 10, the same before and after,
and none of them is one: `SarifRealReportTest` starts `RaceFixture` with JUnit's test kit, the recording goes by JVM and
charges the fixture with what the test calls, and the test is selected. The graph alone misses 6,204 more, where it was
314 at most. Those are `ArchitectureTest` and other tests that read the class files or the sources. Chance had connected
them, and they always run, so count them in when the next change is judged.

### Three ways the pass has silently dropped an edge

All three were found through one missing call: `AstIndex::search` calls `looks_like_a_pattern` and
the graph did not know it, so the blast radius said no test reaches that function while a real
test of the search modes failed on a mutation of it (#32). The causes were the key collision
above, `symbol_lines` keeping only the last declaration, and the stripper moving lines.

None of the three is visible to `cache-audit`, because the forward closure and the reverse walk
read the same edges. That is the general shape: agreement between two readings of one graph is not
evidence about the code.

### `forget_file` only deletes a symbol it still exclusively owns

Two files can carry one key, a package-keyed Java class of the same name among them, so purging a
stale file must not delete a symbol another file still declares. It checks `symbol_to_file` for
the current owner before removing a node. This was an intermittent parallel failure of the full
end-to-end loop: a stale entry in a shared index, left by one test and re-declared by another,
deleted the live symbol when purged. `tests/forget_keeps_shared_symbols.rs` pins it.

## SCIP ingestion

`src/scip_ingest.rs` is the alternative to the line parsers: it reads a SCIP index a language's
own indexer produced (scip-java, rust-analyzer, and the rest) and builds the same `AstIndex` from
resolved definitions and references rather than heuristics. `axiom scan --scip <file>` routes to
`AstIndex::ingest_scip`; the CLI arm is the only caller, and it persists to `.axiom/index.json`
exactly as a scan does, so every tool downstream is unchanged.

A SCIP symbol is rendered to a readable key by `render_symbol`, dropping the package and version
so the key is portable the way relative file keys are. Edges come from charging each reference
occurrence to the definition whose `enclosing_range` contains it, keeping only references to
symbols defined somewhere in the index; a definition with no `enclosing_range` has its body
widened to the next definition, exactly the fallback the line parsers use. The tests pin that a
real single-line `enclosing_range` is not widened, which was a bug that filed a method's calls
under its enclosing class.

A SCIP key joins a member to its type with `#`, which is also what starts the hash in a CAS
reference. `is_suffix_match` treats it as a boundary, `CasSymbolRef::split` takes the last one, and
`member_as_parsed` turns it into the `::` the line parsers write, which is how `locate_source` finds
a SCIP method in its file. Reading the first `#` as a hash made every SCIP method unqueryable.

A test is marked by the SCIP `Test` role where the indexer sets it, as scip-java does.
rust-analyzer does not mark Rust test functions, so ingestion falls back to `is_test_path_or_file`
or a `test_` name prefix, or the blast radius would find no tests in a SCIP-ingested Rust project.
That is weaker than what the scan now does: the scan reads `#[test]` off the lines above a
declaration, and a SCIP index carries no source lines to read, so a descriptively named test in a
file whose path does not look like a test path is still invisible on this path. It is the reason
`is_test_path_or_file` stays in the fallback rather than being dropped for the attribute rule. The `relationships` field adds edges an occurrence scan
misses, an implementation reaching its interface.

`tests/scip_ingest.rs` builds a SCIP index in memory, so it needs no indexer installed.
`tests/scip_real_indexer.rs` runs a real rust-analyzer SCIP export (a rustup component CI
installs) and ingests its output, gated on `AXIOM_REQUIRE_TOOLCHAINS` so a missing indexer is red
rather than a silent skip; scip-java emits the same format and would slot in the same way.

## Text search

`search_tree` in `src/search.rs` is what an agent asks, and it reads all the text of the tree. The trigram index has what
a scan reads, and that is not `pom.xml`, `ci.yml`, a `Dockerfile` or a language without a parser: a search for
`maven-surefire-plugin` in a Maven project answered `matches_count: 0` (#148). Those are `Rest::others`, found by
the same walk and read from the disk by the search, so they cost a start nothing. What is still left out in any
tree is `NOT_SEARCHED`, and an answer without a match has it. Change the two together. An index that does not say what it was
made from has no such list, and then `Found::not_searched` says that as well.

**An answer with matches is taken for all there are**, so it names what this tree has and was not searched. On 2026-12-31
a search was compared with `git grep` for 60 words in each of five clones: 0.8 to 5.0% of the lines were missing, nearly
all in `.claude`, `.specify` and the like, and no answer said so. `Rest::passed_over` and `Rest::secrets` come from the
walk, and `Unread::Secret` from the reading. **Code that is not UTF-8 has no symbols and is searched**: `Rest::unread`
names it, and an old text of it in the trigram index does not count. It has what the walk came by, and not what the index
says has no text: as #203 was merged, an index that called `../../key` a file without text got it read.

**A file with a secret is not searched, by any name.** An agent that may not open `.env` may still search. What was left
open on the way there (2026-12-30), each with a case in `axiom-core/tests/search_reads_every_text_file.rs`:

- **The name of a link says nothing about the file.** `settings.json` that leads to `.env` was searched, and the lines of
  `settings.py` that does were symbols. A link that makes code of such a file is not listed at all (`is_a_secret`).
  What has no parser is `Rest::not_searched` behind a link: it is in the graph's file list, where a `tsconfig.json`
  counts, and a search passes it over.
- **A name for what nobody reads is such a link as well.** `token.py` to `.secrets/token`, or to a file that
  `.gitignore` names, shows no secret in the name or the text. A link that makes code of a file without a parser is read
  only when the walk comes by that file itself.
- **An index and a SCIP file name files too**, with no link at all, and no walk was there. `may_be_read` asks what the
  path really is, since `.env.` and `LOCAL.TXT` are other names on Windows, and whether the walk comes by that. One
  exception: code below `build`, `dist`, `target` or `vendor`, because an indexer reads what a tool wrote. It is asked
  when an index is loaded, when a SCIP file is read, and by `file_of_symbol` and `text_of`, which a query gets its text
  from. What SCIP says of a file that is not read stays in the graph, or an edge through it would be lost, and the text
  that it has of it does not. `tests/scip_ingest.rs` has the names. A new way from a name in an index to a file has to
  ask it as well.
- **The root of a tree is such a name.** An index that calls `.secrets` a tree of its own would have every file in it look
  like source, so `root_in` takes only a directory that a scan of the workspace
  goes into. One that is missing at the load is none either, since somebody can make it while the server runs.
- **While somebody replaces a file, Windows gives a path outside the tree for it.** `as_it_is` goes by its directory
  then, as `resolves_inside` does. The first version did not, and a symbol had no file for a moment.
- **A key does not always start its line.** YAML, TOML and a patch have something in front of the mark and the key on the
  next line, and a locked key has headers before it. `has_a_key_in_it` looks for a line of a key up to the next mark: 40
  characters with capitals, small letters and a digit. A SHA-256 has no capitals and a path hardly ever a digit.
- **Code with a key in it is searched**, on purpose. "No match" for a function in it would be wrong.

`src/trigram.rs` is rebuilt from the source on every server start, and brought up to date by every scan, so
its cost per file is time somebody waits. A file whose text did not change is left as it is: on 3,314
files that took the first answer after an edit from 5.3 to 9.1 s down to 2.9 to 6.5 s. Each file's trigrams are sorted and freed of duplicates on their own, all files at
once, and only then added. Hashing every byte into a set of ids on one thread was 2.6 of the 2.9 seconds a
scan of 709 files took, measured 2026-12-24.

A file that is gone has to leave the trigram index too, which is what `drop_file` is for, and
`forget_missing_files` goes by
`file_roots`, which lists every file read, and not by `file_to_symbols`, which lists those that declare
something. A deleted file stayed searchable until both held. Hits come back by path and line, so a limited
search gives the same ones every time. `tests/persistence.rs` pins both.

## Keys for a verdict cache

`closure_hash` returns `Option` on purpose: an incomplete closure must produce no key at all,
because a cache that keys on a partial view skips a test whose real dependency moved and reports a
pass for code that never ran.

Names from crates outside the tree are folded into `EnvironmentKey`, a digest over lock files,
manifests and compiler versions, rather than counting as gaps; a dependency update or a compiler
upgrade moves that digest and invalidates every key at once. The fingerprints have to be real for
that to hold: reusing the evaluator's probe arguments, which are chosen to be silent, gave empty
versions for node and python, so an upgrade would have invalidated nothing, and
`axiom-vmm/tests/toolchain_fingerprints.rs` now fails on an empty version.

Ambiguous short names are over-approximated rather than resolved: the closure depends on every
symbol that could answer to the name. The two mechanisms want opposite biases from one graph,
which is the thing to keep hold of. For selection a wrong extra edge costs one test run; for a key
a missing edge skips a test and reports a pass for code that never ran. Choosing the nearest
candidate by file or directory would have been wrong 49 times out of 51 here, and each wrong pick
produces a key that looks complete.

Full reasoning in `docs/verdict_cache_audit.md`. Re-run `axiom cache-audit` before quoting any
figure from it; they move with the graph.

## Persistence

**Failures must stay loud.** `save_to_disk` returns the path it wrote and verifies the file
exists, and callers propagate the error instead of discarding it. When these were discarded under
an unconditional success banner, `scan` printed that it had saved the index while writing nothing
and the server then served an empty index. `test_e2e_disk_persistence_cross_instance` writes in
one instance and reads in another, which is the only shape that catches it: an in-process
scan-then-query test passes with persistence completely broken.

**A file that is there and cannot be read is not an empty one.** `payload_to_update` starts from
nothing only when the file is missing. A damaged index used to load as an empty one, answer "0
symbols", and then be overwritten by the next one-symbol write. `persist_symbol` refuses now, and
`save_to_disk` replaces a file that does not parse, because a scan is how one is repaired.

**The index says what it was made from.** `Sources` in `src/drift.rs` keeps the BLAKE3 of every file
read, per scanned tree, with line endings left out because git writes one file with either. `drift()`
compares sizes and times first and reads only the files where those moved, so a `touch` is not a
change; `rescan()` brings one tree up to date in place. An index from before this was recorded has
`None`, which is "not known" and never "unchanged". Roots are saved relative to the workspace, and neither
a root outside it nor a key that climbs out of its root is opened after a load: the index is a file
somebody else may have written. The same goes for a document in a SCIP file.

**An index is also out of date when the parsers change.** What a parser could not see is missing from the
index it made, and the files being the same says nothing about that: after an upgrade a server went on
answering from what the older version had understood. `build.rs` hashes `src/` into `AXIOM_PARSERS`, each
scanned tree records it, and `drift()` reports a tree that another version read as `other_parsers` with no
file changed. It is a hash and not a number, because a number has to be remembered.

**A tree scanned again must give the index a first scan would.** What is derived from all files at once
(the type hierarchy, the injection tables) starts over on a full scan, and
`payload_to_update` does the same for what was saved, or a class goes on extending what it once did. `forget_file` clears a file's share of the graph, and `drop_file` its text as
well. `tests/drift.rs` compares the two files line by line.

**A symbol an agent recorded without writing it to a file is in no file.** `recorded` marks those, and
a scan keeps each one for as long as the file it belongs to is unchanged. Once the file changes, the
file is right.

**The Merkle root that `scan` prints comes from the CRDT tree, not the AST index.** Keep the two
apart when reading output. `test_e2e_dynamic_merkle_root_uniqueness` pins that the root varies
with scanned content.

**Retries are for errors that can clear, and the set differs by platform.** Windows fails a rename
or an exclusive create with a sharing violation while another process holds the file open,
surfacing as `PermissionDenied`, and it clears when that handle closes. Unix has no such rule: a
rename succeeds with readers attached, and `EACCES` means the directory is not writable, which
waiting will not change. `worth_retrying` encodes that difference, and everything outside it is
treated as final. Retrying a full disk or a cross-device rename only delays an accurate error, and
retrying `EACCES` on Unix turns an immediate report into a thirty-second pause followed by the
same report.

All measurement in this repository so far is from Windows. The concurrency numbers quoted in
commit messages, and the sharing-violation behaviour the retry loops exist for, were observed
there. The retries are written to be correct on Unix rather than merely harmless, but that has
been reasoned rather than run.
