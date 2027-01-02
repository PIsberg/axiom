# axiom-quick

`axiom quick` and `axiom_quick_tests`: the tests of a change to Java without the build of the project. Which tests, by
which build, and what the answer says is in `axiom-core/src/quick.rs`; here is how they are compiled and run.

Agents here spent 163 hours in Maven over 965 transcripts, 14.4% of the time of all their commands, in 10,043 runs with a
median of 49.5 s (2027-01-02). 5,796 of the runs named a test. Only 4.2% repeated a command with nothing changed since, so
a cache of results would save next to nothing. What takes the time is that Maven compiles a whole module for one line.

## The three rules

1. **The build is asked where this cannot know.** Every `Err` of `at_once.rs` is a reason to run it, in words, and the
   answer shows that in `why_the_build`. A case that comes up later gets one more of them, never a guess.
2. **A file is compiled here only after its last version was, and gave the classes of the build, byte for byte** (`prove`).
   That leaves out Lombok, weavers and options that nobody thought of, without a list of them. What was proven is kept with
   the source, so the second edit of a file costs half of the first.
3. **A test that did not run is named, and is no part of green.** The signals are `RED`, `GREEN_SO_FAR` and
   `NOT_ESTABLISHED`. `PASSED` is for `axiom_run_tests`, and nothing from here goes into the ledger.

## The build is watched, not configured

`java/Watch.java` is an agent in `JAVA_TOOL_OPTIONS`, so no `pom.xml` changes. It writes down how each JVM was started that
runs tests. `watched.rs` reads the classes, finds the source of each by what the class says, and tries which options make
the same classes again. All of it is a copy in `.axiom/quick`: nothing is written into `target`, since Maven goes by what is
in there, and nothing is read from it later, since anybody writes into it. Of a directory that came with the repository
nothing is used.

What a real Surefire does that no property shows, each found with a project of its own:

- **Since 3.6 it runs JUnit 4 by the JUnit Platform**, with an engine that is only in the manifest of its
  `surefirebooter` jar. So the class path is read from there, at the start: Surefire sets `java.class.path` to another later.
  What the JVM has and the tests do not declare is in `Module.behind`. Nobody is compiled with it.
- **Tags, engines and parameters are in a file named on its command line**, and a module can have two executions that differ
  in nothing else. Each is one of `Runs.all`. One that is for a tag that no test had starts no JVM and is never seen, so
  Maven's own lines are counted (`runs_of`). While one is missing, JUnit is asked which tests no run has, and for those
  the build is run, once.
- **It passes over classes**, for their names or a tag, and nothing says which. Of a test that was asked for and that a green
  build did not run, `Kept.not_run` keeps the digest of its text and of the command. It is named then, as not run by the
  build either. Before, each answer about async-test-agent took a build of 134 s, and a class that Surefire never runs was
  green here. A build teaches this only when every JVM came to its end, which a shutdown hook of `Watch.java` writes
  down: a test that halts its JVM hides those after it, and Maven can be green all the same.
- **A build with a red test ends there.** What comes after was not seen, which is `is_cut`: what was known before stays,
  and from such a build alone nothing is called green.
- **`forkTestSet` is there when each class has a JVM of its own**, and `forkNumber` says how many run side by side.

## What it does not do

- **javac plugins and `-Werror` are not run.** They need the compiler's own options, and the build has them only in the
  `pom.xml`. Error Prone refused an unused parameter in async-test-lib that was green here. So `Tree::refusals` looks for
  them, and the answer names them in `not_checked`.
- **A test that can read `target` goes to the build** (`target.rs`), since what is in there is of before the change.
- **Main source is not compiled with what only the tests have.** The class path of the tests is the only one that is seen.
  So a package that nothing in the directory has named before is a question for the build (`is_in_sight`).
- Gradle, TestNG, modules with a `module-info`, JUnit 4 by categories, and Kotlin, Scala and Groovy go to the build, or are
  named as not run.

## What is kept can be read by others, and decides what runs

- **A build whose tests are given a secret is not kept**: in a property, an argument, the environment or the parameters of
  JUnit (`may_be_a_secret`), by the name, or by `password=` or a user in front of an `@` in the value. A fifth way in needs the same
  look. A wrong guess such as `max.tokens` costs a build each time, and the answer names it.
- **A name from the repository goes into a command only through `commands::is_name`**, by the very string that is written
  there (`name_for_maven`). It was asked of the name of the file once, and in Kotlin the class can be called `$(...)` in a
  file with any name.
- **`WRITTEN_BY` in `kept.rs` has the sources that decide what is kept and what it means**, so what another version wrote is
  not read. A new file that has a say in it belongs in there.

## How to check a change

`crates/axiom-cli/tests/quick_says_what_the_build_says.rs` has a build in one file of Java in place of Maven, so it runs in
seconds and can be made to do strange things. What Surefire does is only in `.github/scripts/quick_check.py`: a project with
two modules, JUnit 4 and 6, tags and parameters, eight changes, each answered here and by Maven. CI runs both.

`axiom quick --check` runs the build as well and compares. Before a release of a change in here, do that in real projects
with faults drawn at random: on async-test-lib that found Error Prone and the two executions, which no test had.
So far that is 51 rounds with faults drawn at random in async-test-lib, codekoll and common-license-lib, over several
versions of this crate on 2027-01-01 and 02. 80 answers were compared with Maven's, and 2 were not the same. Both were one
parameter that nothing reads, added to `LoopbackLink.pause`: Error Prone refuses it, the answer was green, and it
names `-Xplugin:ErrorProne` in `not_checked`.

What it saves was measured on async-test-lib on 2027-01-02, on a busy machine. One line was changed in each of five classes, and the
64 tests of `LockOrder*` ran after it:

| | Median | Range |
| --- | --- | --- |
| The first edit of a file | 9.2 s | 6.9 to 22.9 s |
| The second edit of that file | 8.7 s | 5.2 to 19.9 s |
| `mvn test` for the same tests | 113.7 s | 78.4 to 232.4 s |

The first call of all, which runs the build, took 131.9 s. With less load on the machine the same was 5.8, 4.7 and 64.8 s.
