//! Which tests a diff can make fail, asked of real repositories.
//!
//! Leaving a test out is a claim that it cannot fail. So what a change can reach has to be in
//! the answer, and what cannot be told has to be a reason to run everything.

use axiom_core::Affected;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Repository(PathBuf);

impl Repository {
    fn of(files: &[(&str, &str)]) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("axiom-diff-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the test directory");
        let repository = Self(root);
        repository.git(&["init", "-q", "-b", "main"]);
        for (name, text) in files {
            repository.write(name, text);
        }
        repository.commit();
        repository
    }

    fn git(&self, args: &[&str]) {
        let mut git = Command::new("git");
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            git.env_remove(name);
        }
        let config = [
            "user.name=a",
            "user.email=a@example.com",
            "commit.gpgsign=false",
            "core.autocrlf=false",
        ];
        for one in config {
            git.args(["-c", one]);
        }
        let out = git
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("git starts");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", "a"]);
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.0.join(name);
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("create its directory");
        std::fs::write(file, text).expect("write the file");
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let text = std::fs::read_to_string(self.0.join(name)).expect("read the file");
        assert_eq!(text.matches(from).count(), 1, "{from} in {name}");
        self.write(name, &text.replace(from, to));
    }

    fn affected(&self) -> Affected {
        Affected::since(&self.0, "HEAD").expect("an answer")
    }

    /// The tests to run, when those are enough.
    fn tests(&self) -> Vec<String> {
        let found = self.affected();
        assert_eq!(found.reasons, [""; 0]);
        found.tests.into_iter().collect()
    }

    /// Forget what was changed since the last commit.
    fn reset(&self) {
        self.git(&["reset", "-q", "--hard"]);
        self.git(&["clean", "-fdq"]);
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const GATE: &str = "from lock import turn

LIMIT = 3


class Gate:
    def open(self):
        return turn()

    def close(self):
        return LIMIT


def alone():
    return 1
";

fn python() -> Repository {
    Repository::of(&[
        (
            "lock.py",
            "def turn():\n    return deep()\n\n\ndef deep():\n    return 1\n",
        ),
        ("gate.py", GATE),
        (
            "tests/test_gate.py",
            "from gate import Gate\n\n\ndef test_open():\n    assert Gate().open()\n\n\ndef test_close():\n    assert Gate().close()\n",
        ),
        ("tests/test_other.py", "def test_other():\n    assert 1\n"),
        ("README.md", "A gate.\n"),
        ("pyproject.toml", "[project]\nname = 'gate'\n"),
        ("tests/data/a.json", "{}\n"),
    ])
}

const OPEN: &str = "tests/test_gate.py::test_open";
const CLOSE: &str = "tests/test_gate.py::test_close";

#[test]
fn a_change_selects_the_tests_that_it_reaches() {
    let gate = python();
    let nothing = gate.affected();
    assert!(
        nothing.tests.is_empty() && nothing.commands.is_empty(),
        "{nothing:?}"
    );

    gate.edit("lock.py", "return 1", "return 2");
    let found = gate.affected();
    assert_eq!(found.tests.iter().collect::<Vec<_>>(), [OPEN]);
    assert_eq!(found.commands, [format!("python -m pytest {OPEN}")]);
    assert_eq!(found.total, 3);
    gate.reset();

    gate.edit("gate.py", "LIMIT = 3", "LIMIT = 4");
    assert_eq!(gate.tests(), [CLOSE]);
    gate.reset();

    gate.edit("tests/test_other.py", "assert 1", "assert 2");
    assert_eq!(gate.tests(), ["tests/test_other.py::test_other"]);
    gate.reset();

    gate.edit("gate.py", "return 1", "return 2");
    let found = gate.affected();
    assert!(
        found.tests.is_empty() && found.reasons.is_empty(),
        "{found:?}"
    );
    assert_eq!(found.untested, ["gate.py::alone"]);
}

/// What was committed on a branch is a part of the change, and what others committed to main
/// meanwhile is not.
#[test]
fn a_branch_is_compared_with_where_it_left() {
    let gate = python();
    gate.git(&["checkout", "-q", "-b", "topic"]);
    gate.edit("lock.py", "return 1", "return 2");
    gate.commit();
    gate.git(&["checkout", "-q", "main"]);
    gate.edit("gate.py", "LIMIT = 3", "LIMIT = 4");
    gate.commit();
    gate.git(&["checkout", "-q", "topic"]);

    assert!(gate.affected().tests.is_empty());
    let found = Affected::since(&gate.0, "main").expect("an answer");
    assert_eq!(found.tests.iter().collect::<Vec<_>>(), [OPEN]);
    // From a directory in it as well.
    let found = Affected::since(&gate.0.join("tests"), "main").expect("an answer");
    assert_eq!(found.tests.iter().collect::<Vec<_>>(), [OPEN]);

    let unknown = Affected::since(&gate.0, "--output=x").expect_err("no commit");
    assert!(
        unknown.contains("--output=x") && !gate.0.join("x").exists(),
        "{unknown}"
    );
}

#[test]
fn what_is_gone_is_followed_from_where_it_was() {
    let gate = python();
    gate.edit("lock.py", "def deep():\n    return 1\n", "");
    gate.edit("lock.py", "return deep()", "return deep ()");
    assert_eq!(gate.tests(), [OPEN]);
    gate.reset();

    // Nothing here says that `turn` is another one now.
    gate.write("lock.py", "def turned():\n    return 1\n");
    assert_eq!(gate.tests(), [OPEN]);
    gate.reset();

    std::fs::remove_file(gate.0.join("lock.py")).expect("remove it");
    assert_eq!(gate.tests(), [OPEN]);
}

#[test]
fn what_cannot_be_told_is_a_reason_to_run_everything() {
    let gate = python();
    let everything = |why: &str| {
        let found = gate.affected();
        let reasons = found.reasons.join("; ");
        assert!(reasons.contains(why), "{why}: {reasons}");
        assert_eq!(found.commands, ["python -m pytest"], "{why}");
        gate.reset();
    };
    gate.edit("pyproject.toml", "'gate'", "'door'");
    everything("pyproject.toml can be read by the build");
    gate.write("tests/data/a.json", "[]\n");
    everything("tests/data/a.json is data of a test, and nothing names it");
    gate.write("tests/beans.py", "class Bean:\n    pass\n");
    everything("tests/beans.py::Bean is there for tests");
    gate.write("setup.py", "def f(): pass\n");
    everything("setup.py is a part of the build");
    gate.write("run.py", "print(1)\n");
    everything("run.py has code in no symbol");
    gate.write("conftest.py", "def pytest_configure(config):\n    pass\n");
    everything("is run by pytest for every test");
    gate.write("vendor/a.py", "def f(): pass\n");
    everything("vendor/a.py is source that is not read here");
    std::fs::write(gate.0.join("lock.py"), b"def turn(): return '\xff'\n").expect("write it");
    everything("lock.py");

    // The README is for people, unless a test names it, and a workflow's script is for a service.
    gate.write(".github/scripts/release.py", "print(1)\n");
    assert_eq!(gate.affected().unread, [".github/scripts/release.py"]);
    gate.reset();
    gate.write("README.md", "Another gate.\n");
    let found = gate.affected();
    assert_eq!(
        (found.reasons.len(), found.tests.len()),
        (0, 0),
        "{found:?}"
    );
    assert_eq!(found.unread, ["README.md"]);
    gate.write(
        "tests/test_docs.py",
        "def test_docs():\n    open('README.md')\n",
    );
    gate.commit();
    gate.write("README.md", "A third gate.\n");
    assert_eq!(gate.tests(), ["tests/test_docs.py::test_docs"]);
}

/// A test that asks where the project is reads files that nothing here can know of.
#[test]
fn a_test_that_reads_the_tree_is_always_run() {
    let gate = python();
    let text = "import pathlib\nROOT = pathlib.Path(__file__).parent\n\n\ndef test_sources():\n    assert list(ROOT.glob('*.py'))\n";
    gate.write("tests/test_tree.py", text);
    gate.commit();
    gate.edit("lock.py", "return 1", "return 2");
    assert_eq!(gate.tests(), [OPEN, "tests/test_tree.py::test_sources"]);
}

/// In Rust an import can change what a call means in a file that nobody touched.
#[test]
fn a_name_that_means_something_else_now_is_a_change() {
    let gate = Repository::of(&[
        (
            "Cargo.toml",
            "[package]\nname = \"gate\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod a;\npub mod b;\npub mod user;\npub use a::run;\n",
        ),
        ("src/a.rs", "pub fn run() -> u8 {\n    1\n}\n"),
        ("src/b.rs", "pub fn run() -> u8 {\n    2\n}\n"),
        ("src/user.rs", "pub fn go() -> u8 {\n    crate::run()\n}\n"),
        (
            "tests/go.rs",
            "#[test]\nfn goes() {\n    gate::user::go();\n}\n\n#[test]\nfn other() {}\n",
        ),
    ]);
    gate.edit("src/lib.rs", "a::run", "b::run");
    let found = gate.affected();
    assert_eq!(
        found.tests.iter().collect::<Vec<_>>(),
        ["tests/go.rs::goes"],
        "{found:?}"
    );
    assert_eq!(found.commands, ["cargo test -p gate --test go -- goes"]);
    gate.reset();

    gate.write(
        "src/c.rs",
        "/// ```\n/// gate::c::new();\n/// ```\npub fn new() {}\n",
    );
    gate.edit("src/lib.rs", "pub mod b;", "pub mod b;\npub mod c;");
    let found = gate.affected();
    assert!(
        found.tests.is_empty() && found.reasons.is_empty(),
        "{found:?}"
    );
    assert_eq!(found.untested, ["src/c.rs::new"]);
}

#[test]
fn each_runner_is_told_in_its_own_way() {
    let of = |files: &[(&str, &str)], edits: &[(&str, &str, &str)]| {
        let repository = Repository::of(files);
        for (name, from, to) in edits {
            repository.edit(name, from, to);
        }
        let found = repository.affected();
        assert_eq!(found.reasons, [""; 0]);
        (found.commands, found.by_hand)
    };
    let java = |build: &'static str| {
        let files = [
            (build, "x"),
            (
                "src/main/java/a/Gate.java",
                "package a;\nclass Gate {\n    int open() { return 1; }\n}\n",
            ),
            (
                "src/test/java/a/GateTest.java",
                "package a;\nclass GateTest {\n    @Test void opens() { new Gate().open(); }\n}\n",
            ),
            (
                "src/test/java/a/OtherTest.java",
                "package a;\nclass OtherTest {\n    @Test void other() { }\n}\n",
            ),
        ];
        of(
            &files,
            &[("src/main/java/a/Gate.java", "return 1", "return 2")],
        )
        .0
    };
    assert_eq!(
        java("pom.xml"),
        ["mvn test -Dsurefire.failIfNoSpecifiedTests=false -Dtest=GateTest"]
    );
    assert_eq!(
        java("build.gradle.kts"),
        ["./gradlew test --tests GateTest"]
    );

    let go = [
        ("api/go.mod", "module example.com/api\n"),
        (
            "api/gate/gate.go",
            "package gate\n\nfunc Open() int { return 1 }\n",
        ),
        (
            "api/gate/gate_test.go",
            "package gate\n\nimport \"testing\"\n\nfunc TestOpen(t *testing.T) { Open() }\n\nfunc TestB(t *testing.T) { Open() }\n\nfunc TestC(t *testing.T) {}\n",
        ),
    ];
    let (commands, _) = of(&go, &[("api/gate/gate.go", "return 1", "return 2")]);
    assert_eq!(
        commands,
        ["go -C api test ./gate -run \"^(TestB|TestOpen)$\""]
    );

    let script = [
        (
            "web/package.json",
            "{ \"devDependencies\": { \"vitest\": \"1\" } }",
        ),
        ("web/gate.ts", "export function open() { return 1; }\n"),
        (
            "web/my gate.test.ts",
            "import { open } from './gate';\nit('opens', () => { open(); });\n",
        ),
        ("web/other.test.ts", "it('other', () => {});\n"),
    ];
    let (commands, _) = of(&script, &[("web/gate.ts", "return 1", "return 2")]);
    assert_eq!(commands, ["cd web && npx vitest run \"my gate.test.ts\""]);

    let c = [
        ("gate.c", "int open_gate(void) { return 1; }\n"),
        ("gate_test.cc", "TEST(Gate, Opens) { open_gate(); }\n"),
    ];
    let (commands, by_hand) = of(&c, &[("gate.c", "return 1", "return 2")]);
    assert_eq!(
        (commands.len(), by_hand),
        (0, vec!["gate_test.cc::Gate.Opens".to_string()])
    );
}

/// An agent runs the commands it gets, and a repository can call a file what it wants.
#[test]
fn a_file_name_does_not_become_a_part_of_a_command() {
    let names = [
        "test_$(id).py",
        "test_`id`.py",
        "test_%PATH%.py",
        "-test_a.py",
        "test_a b.py",
    ];
    let gate = python();
    for name in names {
        gate.write(
            name,
            "from lock import turn\n\n\ndef test_a():\n    turn()\n",
        );
    }
    gate.commit();
    gate.edit("lock.py", "return 1", "return 2");
    let found = gate.affected();
    assert_eq!(
        found.commands,
        [format!("python -m pytest \"test_a b.py\" {OPEN}")]
    );
    assert_eq!(found.by_hand.len(), 4, "{found:?}");
}

/// The same where a runner takes something else than a path.
#[test]
fn a_class_name_or_an_option_is_no_part_of_a_command_either() {
    let java = "package a;\nclass T {\n    @Test void opens() { new Gate().open(); }\n}\n";
    let script = "import { open } from './gate';\nit('opens', () => { open(); });\n";
    let gate = Repository::of(&[
        ("pom.xml", "x"),
        (
            "src/a/Gate.java",
            "package a;\nclass Gate {\n    int open() { return 1; }\n}\n",
        ),
        ("src/a/A;id;Test.java", java),
        ("src/a/A&id&Test.java", java),
        ("src/a/A idTest.java", java),
        ("src/a/GoodTest.java", java),
        (
            "src/a/OtherTest.java",
            "package a;\nclass O {\n    @Test void other() { }\n}\n",
        ),
        (
            "web/package.json",
            "{ \"devDependencies\": { \"jest\": \"1\" } }",
        ),
        ("web/gate.js", "export function open() { return 1; }\n"),
        ("web/--config=x.test.js", script),
        ("web/good.test.js", script),
    ]);
    gate.edit("src/a/Gate.java", "return 1", "return 2");
    gate.edit("web/gate.js", "return 1", "return 2");
    let found = gate.affected();
    let said = found.commands.join("\n");
    assert!(!said.contains("id") && !said.contains("config"), "{said}");
    assert!(said.contains("good.test.js"), "{said}");
    assert!(!found.by_hand.is_empty(), "{found:?}");
}

/// Tests in a module of a test directory go by no target, so there it takes the package.
#[test]
fn a_target_without_a_name_is_not_lost_beside_one_that_has_one() {
    let tests = |called: &str, n: usize| -> String {
        (0..n)
            .map(|n| format!("#[test]\nfn t{n}() {{\n    {called}();\n}}\n"))
            .collect()
    };
    let gate = Repository::of(&[
        ("Cargo.toml", "[package]\nname = \"gate\"\n"),
        ("src/lib.rs", "pub fn open() -> u8 {\n    1\n}\n"),
        ("tests/all.rs", &tests("gate::open", 1)),
        ("tests/many/main.rs", "mod cases;\n"),
        ("tests/many/cases.rs", &tests("gate::open", 60)),
        ("tests/other.rs", &tests("std::process::id", 100)),
    ]);
    gate.edit("src/lib.rs", "    1", "    2");
    let found = gate.affected();
    assert_eq!((found.tests.len(), found.total), (61, 161), "{found:?}");
    assert_eq!(found.commands, ["cargo test -p gate"]);
}
