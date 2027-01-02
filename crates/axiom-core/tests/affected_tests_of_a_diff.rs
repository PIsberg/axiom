//! Which tests a diff can make fail, asked of real repositories.
//!
//! Leaving a test out is a claim that it cannot fail. So what a change can reach has to be in
//! the answer, and what cannot be told has to be a reason to run everything.

use axiom_ast::AstIndex;
use axiom_core::{Affected, Recording};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// With what was read out of its files, as a server keeps it from one question to the next.
struct Repository(PathBuf, AstIndex);

impl Repository {
    fn of(files: &[(&str, &str)]) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("axiom-diff-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the test directory");
        let repository = Self(root, AstIndex::new());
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
        Affected::since_beside(&self.0, "HEAD", &self.1).expect("an answer")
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
    assert_eq!(found.untested, ["gate.py::alone"]);
    assert!(
        found.reasons[0].starts_with("nothing leads from gate.py::alone to a test"),
        "{found:?}"
    );
    assert_eq!(found.commands, ["python -m pytest"]);
}

/// "No test" is an answer only where the code shows all that can run something. A view, a
/// service and what a program does were changes without a test, and the commands ran nothing.
#[test]
fn what_no_test_leads_to_is_not_taken_for_untested() {
    let shop = Repository::of(&[
        ("pyproject.toml", "[project]\nname = 'shop'\n"),
        (
            "app.py",
            "from flask import Flask\n\napp = Flask(__name__)\n\n@app.route('/')\ndef index():\n    return 1\n\ndef lone():\n    return 1\n\ndef lost():\n    return 1\n",
        ),
        (
            "tests/test_app.py",
            "from app import app\n\ndef test_index():\n    app.test_client().get('/')\n",
        ),
        ("tests/test_other.py", "def test_other():\n    pass\n"),
    ]);
    shop.edit(
        "app.py",
        "def index():\n    return 1",
        "def index():\n    return 2",
    );
    let found = shop.affected();
    assert!(found.reasons.is_empty(), "{found:?}");
    assert_eq!(found.commands, ["python -m pytest tests/test_app.py"]);
    shop.edit(
        "app.py",
        "def lone():\n    return 1",
        "def lone():\n    return 2",
    );
    shop.edit(
        "app.py",
        "def lost():\n    return 1",
        "def lost():\n    return 2",
    );
    let found = shop.affected();
    assert!(
        found.reasons[0].starts_with("nothing leads from app.py::lone and 1 more to a test"),
        "{found:?}"
    );
    assert_eq!(found.commands, ["python -m pytest"]);

    let door = Repository::of(&[
        ("pom.xml", "<project/>\n"),
        (
            "src/main/java/p/Door.java",
            "package p;\n\npublic interface Door {\n    int level();\n}\n",
        ),
        (
            "src/main/java/p/Iron.java",
            "package p;\n\npublic class Iron implements Door {\n    public int level() {\n        return 1;\n    }\n}\n",
        ),
        (
            "src/main/resources/META-INF/services/p.Door",
            "# the default\np.Iron # and no other\n",
        ),
        (
            "src/test/java/p/DoorTest.java",
            "package p;\n\nclass DoorTest {\n    @Test\n    void level() {\n        ServiceLoader.load(Door.class);\n    }\n}\n",
        ),
        (
            "src/test/java/p/OtherTest.java",
            "package p;\n\nclass OtherTest {\n    @Test\n    void other() {\n    }\n}\n",
        ),
    ]);
    door.edit("src/main/java/p/Iron.java", "return 1", "return 2");
    let found = door.affected();
    assert!(found.reasons.is_empty(), "{found:?}");
    assert_eq!(door.tests(), ["p.DoorTest::level"]);

    // The compiler knows who can call this, unless it is a program that does.
    let tool = Repository::of(&[
        (
            "Cargo.toml",
            "[package]\nname = \"tool\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn lone() -> u32 {\n    1\n}\n\npub fn used() -> u32 {\n    1\n}\n",
        ),
        ("src/main.rs", "fn main() {\n    tool::used();\n}\n"),
        ("tests/a.rs", "#[test]\nfn a() {\n}\n"),
    ]);
    tool.edit(
        "src/lib.rs",
        "lone() -> u32 {\n    1",
        "lone() -> u32 {\n    2",
    );
    let found = tool.affected();
    assert_eq!(found.untested, ["src/lib.rs::lone"]);
    assert!(
        found.reasons.is_empty() && found.commands.is_empty(),
        "{found:?}"
    );
    tool.edit(
        "src/lib.rs",
        "used() -> u32 {\n    1",
        "used() -> u32 {\n    2",
    );
    let found = tool.affected();
    assert!(
        found.reasons[0].starts_with("nothing leads from src/lib.rs::used to a test"),
        "{found:?}"
    );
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
    let found = gate.affected();
    assert_eq!(found.tests.iter().collect::<Vec<_>>(), [OPEN]);
    assert_eq!(found.untested, ["lock.py::turned"]);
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
    gate.reset();

    // What is loaded for all of them and does so does not make each a test like that.
    gate.write(
        "conftest.py",
        "import pathlib\n\ndef root():\n    return pathlib.Path(__file__).parent\n\nROOT = root()\n",
    );
    gate.commit();
    gate.edit("lock.py", "return 1", "return 2");
    assert_eq!(gate.tests(), [OPEN, "tests/test_tree.py::test_sources"]);

    // Neither does what JUnit is told to load for each of them.
    let test = |name: &str, code: &str| {
        format!(
            "package p;\n\nclass {name} {{\n    @Test\n    void runs() {{\n        {code}\n    }}\n}}\n"
        )
    };
    let door = Repository::of(&[
        ("pom.xml", "<project/>\n"),
        (
            "src/main/java/p/Door.java",
            "package p;\n\nclass Door {\n    int level() {\n        return 1;\n    }\n}\n",
        ),
        (
            "src/test/java/p/Where.java",
            "package p;\n\npublic class Where implements BeforeAllCallback {\n    public void beforeAll(ExtensionContext context) {\n        root(\"user.dir\");\n    }\n}\n",
        ),
        (
            "src/test/resources/META-INF/services/org.junit.jupiter.api.extension.Extension",
            "p.Where\n",
        ),
        (
            "src/test/java/p/DoorTest.java",
            &test("DoorTest", "new Door().level();"),
        ),
        ("src/test/java/p/OtherTest.java", &test("OtherTest", "")),
        (
            "src/test/java/p/TreeTest.java",
            &test("TreeTest", "read(System.getProperty(\"user.dir\"));"),
        ),
        // An empty path is the directory that the tests are started in.
        (
            "src/test/java/p/PathTest.java",
            &test("PathTest", "read(Path.of(\"\").toAbsolutePath());"),
        ),
        (
            "src/test/kotlin/p/FileTest.kt",
            "package p\n\nclass FileTest {\n    @Test\n    fun runs() {\n        read(File(\".\"))\n    }\n}\n",
        ),
        // These two only look like it: a path of a request, and a directory that a filter of
        // names is told.
        (
            "src/test/java/p/RequestTest.java",
            &test("RequestTest", "request.setContextPath(\"\");"),
        ),
        (
            "src/test/java/p/NameTest.java",
            &test(
                "NameTest",
                "filter.accept(new java.io.File(\".\"), \"a.txt\");",
            ),
        ),
        // ArchUnit and Spring Modulith read the class files of a package, and Konsist the sources.
        (
            "src/test/java/p/ModulesTest.java",
            &test("ModulesTest", "ApplicationModules.of(Shop.class).verify();"),
        ),
        (
            "src/test/kotlin/p/RulesTest.kt",
            "package p\n\nclass RulesTest {\n    @Test\n    fun runs() {\n        Konsist.scopeFromProject()\n    }\n}\n",
        ),
        (
            "src/test/java/p/LayersTest.java",
            &test(
                "LayersTest",
                "new ClassFileImporter().importPackages(\"p\");",
            ),
        ),
    ]);
    door.edit("src/main/java/p/Door.java", "return 1", "return 2");
    let reached = [
        "DoorTest",
        "FileTest",
        "LayersTest",
        "ModulesTest",
        "PathTest",
        "RulesTest",
        "TreeTest",
    ];
    assert_eq!(door.tests(), reached.map(|name| format!("p.{name}::runs")));
    door.reset();
    // A change to that itself is one for each of them.
    door.edit("src/test/java/p/Where.java", "root(", "top(");
    assert_eq!(door.tests().len(), 10);
}

/// A test of Java with one line of code in it.
fn java_test(name: &str, code: &str) -> String {
    format!(
        "package p;\n\nclass {name} {{\n    @Test\n    void runs() {{\n        {code}\n    }}\n}}\n"
    )
}

/// A project of Java with the files that most commits to one change as well.
fn door() -> Repository {
    Repository::of(&[
        ("pom.xml", "<project/>\n"),
        ("README.md", "A door.\n"),
        ("CHANGELOG.md", "# 1\n"),
        ("llms.txt", "A door.\n"),
        ("docs/CLI-SPEC.md", "door\n"),
        ("docs/agent/TESTS.md", "door\n"),
        ("docs/diagrams/viewer.html", "<p>\n"),
        ("door-docs/src/docbkx/door.xml", "<book/>\n"),
        ("config/spotbugs-exclude.xml", "<FindBugsFilter/>\n"),
        (".pre-commit-config.yaml", "repos: []\n"),
        ("config/levels.xml", "<levels/>\n"),
        ("tests/docs/door.json", "1\n"),
        ("docs/fixtures/door.json", "1\n"),
        ("src/main/resources/p/levels.tsv", "1\n"),
        ("src/main/resources/p/unnamed.tsv", "1\n"),
        ("src/main/resources/application.yml", "a: 1\n"),
        ("src/test/resources/stub/a.txt", "1\n"),
        ("src/test/resources/lone/a.txt", "1\n"),
        (
            "src/main/java/q/Lamp.java",
            "package q;\n\nclass Lamp {\n}\n",
        ),
        ("src/test/resources/q/deep/b.txt", "1\n"),
        ("src/test/resources/corpus/deep/c.txt", "1\n"),
        ("src/test/resources/test/part.txt", "1\n"),
        (
            "src/main/java/p/Door.java",
            "package p;\n\n/** See CHANGELOG.md, levels.xml and docs/agent/TESTS.md. */\nclass Door {\n    /** Opens. */\n    Object open() {\n        return Door.class.getResource(\"levels.tsv\");\n    }\n}\n",
        ),
        (
            "src/main/java/p/Sign.java",
            "package p;\n\nclass Sign {\n    String name() {\n        return \"README.md\" + \"application.yml\";\n    }\n}\n",
        ),
        (
            "src/test/java/p/DoorTest.java",
            &java_test("DoorTest", "new Door().open();"),
        ),
        (
            "src/test/java/p/NameTest.java",
            &java_test("NameTest", "new Sign().name();"),
        ),
        (
            "src/test/java/p/StubTest.java",
            &java_test("StubTest", "load(\"/stub/\" + name + \".txt\");"),
        ),
        (
            "src/test/java/p/DocsTest.java",
            &java_test("DocsTest", "walk(Path.of(\"../door/docs/agent\"));"),
        ),
        (
            "src/test/java/p/OtherTest.java",
            &java_test("OtherTest", ""),
        ),
        (
            "src/test/java/p/DeepTest.java",
            &java_test("DeepTest", "load(\"deep/b.txt\", \"deep/c.txt\");"),
        ),
        (
            "src/test/java/p/WalkTest.java",
            &java_test("WalkTest", "walk(\"/q/\", \"corpus\");"),
        ),
        (
            "src/test/java/p/WordTest.java",
            &java_test("WordTest", "log(\"q\", \"https://example.com/q/\");"),
        ),
        (
            "src/test/java/p/PartTest.java",
            &java_test("PartTest", "load(\"/test/pa\" + name);"),
        ),
    ])
}

/// Of 682 commits to ten projects of Java, 251 changed a file without symbols, and for most of
/// those the whole suite was run. A specification of the command line was data of a test for its
/// name, and a changelog that a comment names was a change of the type below that comment.
#[test]
fn what_is_written_for_people_is_no_reason_to_run_everything() {
    let door = door();
    for name in [
        "README.md",
        "CHANGELOG.md",
        "llms.txt",
        "docs/CLI-SPEC.md",
        "docs/diagrams/viewer.html",
        "door-docs/src/docbkx/door.xml",
        "config/spotbugs-exclude.xml",
        ".pre-commit-config.yaml",
    ] {
        door.write(name, "something else\n");
        let found = door.affected();
        assert_eq!(
            (&found.reasons[..], found.tests.len()),
            (&[][..], 0),
            "{name}: {found:?}"
        );
        // It is said, since a test that puts the name together is not seen.
        assert_eq!(found.unread, [name]);
        door.reset();
    }
    // Who names a directory reads what is in it.
    door.write("docs/agent/TESTS.md", "something else\n");
    assert_eq!(door.tests(), ["p.DocsTest::runs"]);
    door.reset();
    // A comment in a source is for people too.
    door.edit("src/main/java/p/Door.java", "Opens.", "Opens it.");
    let found = door.affected();
    assert_eq!(
        (&found.unread[..], found.tests.len()),
        (&["src/main/java/p/Door.java".to_string()][..], 0),
        "{found:?}"
    );
    door.reset();
    for (name, why) in [
        ("config/levels.xml", "can be read by the build"),
        // Documents that are data of a test are for the test.
        ("tests/docs/door.json", "nothing names it"),
        ("docs/fixtures/door.json", "nothing names it"),
    ] {
        door.write(name, "something else\n");
        let found = door.affected();
        let reason = found.reasons.first().map_or("", |reason| reason);
        assert!(reason.contains(why), "{name}: {found:?}");
        door.reset();
    }
}

/// A resource is for the code that names it, and where nobody does it can be for anybody.
#[test]
fn a_resource_is_for_who_names_it() {
    let door = door();
    let tests = |name: &str| {
        door.write(name, "something else\n");
        let tests = door.tests();
        door.reset();
        tests
    };
    assert_eq!(
        tests("src/main/resources/p/levels.tsv"),
        ["p.DoorTest::runs"]
    );
    assert_eq!(tests("src/test/resources/stub/a.txt"), ["p.StubTest::runs"]);
    // The directory has a name that is in the path before it as well.
    assert_eq!(
        tests("src/test/resources/test/part.txt"),
        ["p.PartTest::runs"]
    );
    // The files of a package stand in directories called like it, and its name alone is mostly
    // that of the program: `"opennlp"` is a command, a logger and a word in a text.
    for name in ["q/deep/b.txt", "corpus/deep/c.txt"] {
        let name = format!("src/test/resources/{name}");
        assert_eq!(
            tests(&name),
            ["p.DeepTest::runs", "p.WalkTest::runs"],
            "{name}"
        );
    }
    for (name, why) in [
        (
            "src/main/resources/p/unnamed.tsv",
            "can be read by the build",
        ),
        // Spring reads it, whoever names it besides.
        (
            "src/main/resources/application.yml",
            "can be read by the build",
        ),
        ("src/test/resources/lone/a.txt", "nothing names it"),
    ] {
        door.write(name, "something else\n");
        let found = door.affected();
        assert!(found.reasons[0].contains(why), "{name}: {found:?}");
        door.reset();
    }
}

/// A service file is a list of types, and what it gained or lost is a change of those.
#[test]
fn a_line_in_a_service_file_is_a_change_of_its_type() {
    let lock = |name: &str| format!("package p;\n\nclass {name} implements Lock {{\n}}\n");
    let services = "src/main/resources/META-INF/services/p.Lock";
    let door = Repository::of(&[
        ("pom.xml", "<project/>\n"),
        (
            "src/main/java/p/Lock.java",
            "package p;\n\ninterface Lock {\n}\n",
        ),
        ("src/main/java/p/Iron.java", &lock("Iron")),
        ("src/main/java/p/Wood.java", &lock("Wood")),
        (services, "p.Iron\n"),
        (
            "src/test/java/p/LockTest.java",
            &java_test("LockTest", "ServiceLoader.load(Lock.class);"),
        ),
        (
            "src/test/java/p/OtherTest.java",
            &java_test("OtherTest", ""),
        ),
    ]);
    for text in ["p.Iron\np.Wood\n", "", "# none\np.Wood\n"] {
        door.write(services, text);
        assert_eq!(door.tests(), ["p.LockTest::runs"], "{text}");
        door.reset();
    }
    // Who asks for this one is not in the tree.
    let outside = "src/main/resources/META-INF/services/javax.annotation.processing.Processor";
    door.write(outside, "p.Iron\n");
    let found = door.affected();
    assert!(
        found.reasons[0].contains("can be read by the build"),
        "{found:?}"
    );
}

/// What PowerShell writes to a file is UTF-16. One fixture like that was a file that could not
/// be read, and that was a reason to run all 2,108 tests of a project for any change in it.
#[test]
fn a_fixture_in_another_encoding_is_no_reason_to_run_everything() {
    let gate = python();
    let units = "\u{feff}{ \"level\": 1 }\n".encode_utf16();
    let bytes: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
    let fixture = gate.0.join("tests/level.json");
    std::fs::create_dir_all(gate.0.join("tests")).expect("create the directory");
    std::fs::write(&fixture, bytes).expect("write the fixture");
    gate.commit();
    gate.edit("lock.py", "return 1", "return 2");
    assert_eq!(gate.tests(), [OPEN]);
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
        ["mvn test \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest=GateTest\""]
    );
    assert_eq!(
        java("build.gradle.kts"),
        ["./gradlew test --tests GateTest"]
    );
    // Something else builds it, and Maven would find nothing and be content.
    assert_eq!(java("BUILD.bazel"), [""; 0]);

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

/// A project with two runners has files for each, and one that is given a file of the other
/// fails or finds nothing in it.
#[test]
fn a_test_in_a_script_is_run_by_the_runner_it_is_written_for() {
    let runners = |names: &[&str]| {
        let names = names.iter().map(|name| format!("\"{name}\": \"1\""));
        let names: Vec<String> = names.collect();
        format!("{{ \"devDependencies\": {{ {} }} }}", names.join(", "))
    };
    let test = |from: &str| {
        format!(
            "{from}import {{ open }} from '../src/gate';\ntest('opens', () => {{ open(); }});\n"
        )
    };
    let commands = |manifest: String, files: &[(&str, String)]| {
        let mut all = vec![
            ("package.json", manifest),
            (
                "src/gate.ts",
                "export function open() { return 1; }\n".to_string(),
            ),
        ];
        all.extend(files.iter().cloned());
        let all: Vec<(&str, &str)> = all.iter().map(|(name, text)| (*name, &text[..])).collect();
        let repository = Repository::of(&all);
        repository.edit("src/gate.ts", "return 1", "return 2");
        let found = repository.affected();
        assert_eq!(found.reasons, [""; 0]);
        found.commands
    };
    let of_browser = "import { test } from '@playwright/test';\n";
    let both = runners(&["@playwright/test", "vitest"]);
    let found = commands(
        both.clone(),
        &[
            ("e2e/gate.spec.ts", test(of_browser)),
            (
                "unit/gate.test.ts",
                test("import { test } from \"vitest\";\n"),
            ),
            ("unit/plain.test.ts", test("")),
        ],
    );
    let expected = [
        "npx vitest run unit/gate.test.ts unit/plain.test.ts",
        "npx playwright test e2e/gate.spec.ts",
    ];
    assert_eq!(found, expected);

    // One that has its `test` from a file of fixtures is where the configuration says.
    let of_fixtures = test("import { test } from './fixtures';\n");
    let fixtures = "export { test } from '@playwright/test';\n".to_string();
    let config = "export default defineConfig({\n  testDir: './e2e',\n});\n".to_string();
    let found = commands(
        both,
        &[
            ("playwright.config.ts", config),
            ("e2e/fixtures.ts", fixtures),
            ("e2e/gate.spec.ts", of_fixtures),
            ("e2e-unit/plain.test.ts", test("")),
        ],
    );
    let expected = [
        "npx vitest run e2e-unit/plain.test.ts",
        "npx playwright test e2e/gate.spec.ts",
    ];
    assert_eq!(found, expected);

    // In a workspace the package itself may not name what runs its tests.
    let found = commands(
        runners(&["react"]),
        &[
            ("unit/a.test.ts", test("import { test } from 'vitest';\n")),
            (
                "unit/b.test.ts",
                test("import { test } from 'node:test';\n"),
            ),
            (
                "unit/c.test.ts",
                test("const { test } = require('@jest/globals');\n"),
            ),
        ],
    );
    let expected = [
        "npx vitest run unit/a.test.ts",
        "npx jest unit/c.test.ts",
        "node --test unit/b.test.ts",
    ];
    assert_eq!(found, expected);
}

/// An agent runs the commands it gets, and a repository can call a file what it wants.
#[test]
fn a_file_name_does_not_become_a_part_of_a_command() {
    let names = [
        "test_$(id).py",
        "test_`id`.py",
        "test_%PATH%.py",
        "-test_a.py",
        // PowerShell takes these for the quote that ends the path.
        "test_\u{201d}; id; \u{201c}.py",
        "test_\u{201e}id.py",
        // Letters, and a code page of Windows makes `"` and `!` of them.
        "test_\u{2ba}id.py",
        "test_\u{1c3}id.py",
        "test_a b.py",
        "test_\u{e9}.py",
    ];
    let gate = python();
    for name in names {
        gate.write(
            name,
            "from lock import turn\n\n\ndef test_a():\n    turn()\n",
        );
    }
    // The name of a test stands in it as well, when the others in its file are not run.
    let named =
        "from lock import turn\n\n\ndef test_\u{2ba}():\n    turn()\n\n\ndef test_b():\n    pass\n";
    gate.write("test_named.py", named);
    gate.commit();
    gate.edit("lock.py", "return 1", "return 2");
    let found = gate.affected();
    assert_eq!(
        found.commands,
        [format!(
            "python -m pytest \"test_a b.py\" test_\u{e9}.py {OPEN}"
        )]
    );
    assert_eq!(found.by_hand.len(), 9, "{found:?}");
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

/// Maven that is started above a build of its own finds no such test there, and is content.
#[test]
fn a_test_is_run_by_the_build_that_it_is_a_part_of() {
    let gate = "package a;\npublic class Gate {\n    public int open() { return 1; }\n}\n";
    let test = |name: &str| {
        format!(
            "package a;\nclass {name} {{\n    @Test void opens() {{ new Gate().open(); }}\n}}\n"
        )
    };
    let other = "package a;\nclass OtherTest {\n    @Test void other() { }\n}\n";
    let modules = "<modules>\n<!-- <module>old</module> -->\n<module>core</module>\n<module>apps/web</module>\n</modules>\n<profiles><profile><modules><module>plugin</module></modules></profile></profiles>\n";
    let deep = "[workspace]\nmembers = [\"in\"]\nexclude = [\"out\"]\n";
    let called = "#[test]\nfn opens() {\n    gate::open();\n}\n#[test]\nfn other() {}\n";
    let repository = Repository::of(&[
        ("pom.xml", modules),
        ("core/pom.xml", "x"),
        ("core/src/main/java/a/Gate.java", gate),
        ("core/src/test/java/a/CoreTest.java", &test("CoreTest")),
        ("apps/pom.xml", "x"),
        ("apps/web/pom.xml", "x"),
        ("apps/web/src/test/java/a/WebTest.java", &test("WebTest")),
        ("old/pom.xml", "x"),
        ("old/src/test/java/a/OldTest.java", &test("OldTest")),
        ("plugin/pom.xml", "x"),
        (
            "plugin/src/test/java/a/PluginTest.java",
            &test("PluginTest"),
        ),
        ("mobile/settings.gradle.kts", "include(\":app\")"),
        ("mobile/build.gradle.kts", "x"),
        ("mobile/app/build.gradle.kts", "x"),
        ("mobile/app/src/test/java/a/AppTest.java", &test("AppTest")),
        ("core/src/test/java/a/OtherTest.java", other),
        ("old/src/test/java/a/OtherTest.java", other),
        ("plugin/src/test/java/a/OtherTest.java", other),
        ("mobile/app/src/test/java/a/OtherTest.java", other),
        ("rust/Cargo.toml", deep),
        (
            "rust/in/Cargo.toml",
            "[package]\nname = \"in\"\n[dependencies]\ngate = { path = \"../gate\" }\n",
        ),
        ("rust/in/tests/a.rs", called),
        ("rust/gate/Cargo.toml", "[package]\nname = \"gate\"\n"),
        ("rust/gate/src/lib.rs", "pub fn open() -> u8 {\n    1\n}\n"),
        (
            "rust/out/Cargo.toml",
            "[package]\nname = \"out\"\n[dependencies]\ngate = { path = \"../gate\" }\n",
        ),
        ("rust/out/tests/a.rs", called),
    ]);
    repository.edit("core/src/main/java/a/Gate.java", "return 1", "return 2");
    repository.edit("rust/gate/src/lib.rs", "    1", "    2");
    let found = repository.affected();
    assert_eq!(found.reasons, [""; 0]);
    let tests = "test \"-Dsurefire.failIfNoSpecifiedTests=false\"";
    assert_eq!(
        found.commands,
        [
            format!("mvn {tests} \"-Dtest=CoreTest,WebTest\""),
            "cargo test --manifest-path rust/Cargo.toml -p in --test a -- opens".to_string(),
            "./gradlew -p mobile :app:test --tests AppTest".to_string(),
            format!("mvn -f old {tests} \"-Dtest=OldTest\""),
            format!("mvn -f plugin {tests} \"-Dtest=PluginTest\""),
            "cargo test --manifest-path rust/out/Cargo.toml -p out --test a -- opens".to_string(),
        ]
    );
    assert_eq!(found.by_hand, [""; 0]);

    repository.write("core/pom.xml", "y");
    let found = repository.affected();
    assert!(!found.reasons.is_empty(), "{found:?}");
    assert_eq!(
        found.commands,
        [
            "mvn test",
            "cargo test --manifest-path rust/Cargo.toml --workspace --all-targets",
            "cargo test --manifest-path rust/Cargo.toml --workspace --doc",
            "./gradlew -p mobile test",
            "mvn -f old test",
            "mvn -f plugin test",
            "cargo test --manifest-path rust/out/Cargo.toml --workspace --all-targets",
            "cargo test --manifest-path rust/out/Cargo.toml --workspace --doc",
        ]
    );
}

const GATE_JAVA: &str = "package a;\npublic class Gate {\n    public int open() { return 1; }\n}\n";

/// A test class in package `a` whose one test opens the gate.
fn opens(name: &str) -> String {
    format!("class {name} {{\n    @Test void opens() {{ new Gate().open(); }}\n}}\n")
}

/// What there is to run once the gate opens in another way.
fn to_run(gate: &str, files: &[(&str, &str)]) -> Affected {
    let mut all = vec![(gate, GATE_JAVA)];
    all.extend(files);
    let repository = Repository::of(&all);
    repository.edit(gate, "return 1", "return 2");
    let found = repository.affected();
    assert_eq!(found.reasons, [""; 0]);
    found
}

/// Maven finds no class that is called as its file and is content: a green run of nothing.
#[test]
fn a_class_is_named_and_not_the_file_that_it_is_in() {
    let two = format!("package a;\n{}{}", opens("PairTest"), opens("SecondTest"));
    let quiet = "class QuietTest {\n    @Test void quiet() { }\n}\n";
    let second = format!("package a;\n{quiet}{}", opens("ApartTest"));
    let nested = "package a;\nclass NestTest {\n    @Test void other() { }\n    @Nested class Inner {\n        @Nested class Deep { @Test void opens() { new Gate().open(); } }\n    }\n}\n";
    let kotlin = "package a\n\nclass OpenTest {\n    @Test fun opens() { Gate().open() }\n}\n\nclass OtherTest {\n    @Test fun other() { }\n}\n\nclass `a;id` {\n    @Test fun opens() { Gate().open() }\n}\n";
    let files = |build: &'static str| {
        to_run(
            "src/main/java/a/Gate.java",
            &[
                (build, "x"),
                ("src/test/java/a/PairTest.java", &two),
                ("src/test/java/a/QuietTest.java", &second),
                ("src/test/java/a/NestTest.java", nested),
                ("src/test/kotlin/a/gate cases.kt", kotlin),
                (
                    "src/test/java/a/HeirTest.java",
                    "package a;\nclass HeirTest extends PairTest { }\n",
                ),
            ],
        )
    };
    let classes = [
        "ApartTest",
        "HeirTest",
        "NestTest",
        "OpenTest",
        "PairTest",
        "SecondTest",
    ];
    let found = files("pom.xml");
    assert_eq!(
        found.commands,
        [format!(
            "mvn test \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest={}\"",
            classes.join(",")
        )]
    );
    // What is no name to a shell is said to be left.
    assert_eq!(found.by_hand.len(), 1, "{found:?}");
    assert!(found.by_hand[0].contains("a;id"), "{found:?}");
    assert_eq!(
        files("build.gradle").commands,
        [format!(
            "./gradlew test --tests {}",
            classes.join(" --tests ")
        )]
    );
}

/// `gradle test --tests GateTest` goes through all projects of the build and ends it at the
/// first one that has no `GateTest`.
#[test]
fn each_project_of_a_gradle_build_is_told_its_own_tests() {
    let test = |name: &str| format!("package a;\n{}", opens(name));
    let other = "package a;\nclass OtherTest {\n    @Test void other() { }\n}\n";
    let (at_root, core, deep) = (test("RootTest"), test("CoreTest"), test("DeepTest"));
    let (slow, smoke) = (test("SlowTest"), test("SmokeTest"));
    let files = |settings: &'static str| {
        to_run(
            "core/src/main/java/a/Gate.java",
            &[
                ("settings.gradle.kts", settings),
                ("build.gradle.kts", "x"),
                ("src/test/java/a/RootTest.java", &at_root),
                (
                    "core/build.gradle.kts",
                    "val integrationTest by testing.suites.registering(JvmTestSuite::class)",
                ),
                ("core/src/test/java/a/CoreTest.java", &core),
                ("core/src/test/java/a/OtherTest.java", other),
                ("core/src/integrationTest/java/a/SlowTest.java", &slow),
                // A build file that says nothing of these.
                ("core/src/smoke/java/a/SmokeTest.java", &smoke),
                ("libs/deep/build.gradle.kts", "x"),
                ("libs/deep/src/test/java/a/DeepTest.java", &deep),
                ("quiet/build.gradle.kts", "x"),
                ("quiet/src/test/java/a/OtherTest.java", other),
            ],
        )
    };
    let named = files("include(\"core\", \"quiet\")\ninclude(\":libs:deep\") // include(\"x\")\n");
    assert_eq!(
        named.commands,
        [
            "./gradlew :test --tests RootTest :core:integrationTest --tests SlowTest :core:test --tests CoreTest :libs:deep:test --tests DeepTest"
        ]
    );
    assert_eq!(named.by_hand, ["a.SmokeTest::opens"]);

    // A project can be somewhere else than its name says, and can be named by a program.
    let apart = [
        "./gradlew :test --tests RootTest",
        "./gradlew -p core integrationTest --tests SlowTest test --tests CoreTest",
        "./gradlew -p libs/deep test --tests DeepTest",
    ];
    let moved = "include(\"core\")\nproject(\":core\").projectDir = file(\"x\")\n";
    assert_eq!(files(moved).commands, apart);
    assert_eq!(files("includeAll(rootDir)\n").commands, apart);
}

/// Surefire runs what it is told to, a class that waits for the finished jar as well.
#[test]
fn an_integration_test_is_run_by_failsafe_or_not_at_all() {
    let test = |name: &str| format!("package a;\n{}", opens(name));
    let names = ["GateIT", "ITGate", "GateITCase", "GateTest", "GateSpecs"];
    let sources = names.map(|name| (format!("src/test/java/a/{name}.java"), test(name)));
    let other = "package a;\nclass OtherTest {\n    @Test void other() { }\n}\n";
    let files = |poms: &[(&str, &str)]| {
        let mut files: Vec<(&str, &str)> = poms.to_vec();
        let of_tests = sources.iter().map(|(file, text)| (&**file, &**text));
        files.extend(of_tests);
        files.push(("src/test/java/a/OtherTest.java", other));
        to_run("src/main/java/a/Gate.java", &files)
    };
    let goals = "<executions><execution><goals><goal>integration-test</goal><goal>verify</goal></goals></execution></executions>";
    let failsafe = |with: &str| {
        format!("<plugin><artifactId>maven-failsafe-plugin</artifactId>{with}</plugin>")
    };
    let plugins = |all: &str| format!("<project><build><plugins>{all}</plugins></build></project>");
    let units =
        "mvn test \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest=GateSpecs,GateTest\"";
    let later = "mvn verify \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest=NoUnitTest\" \"-Dfailsafe.failIfNoSpecifiedTests=false\" \"-Dit.failIfNoSpecifiedTests=false\" \"-Dit.test=GateIT,GateITCase,ITGate\"";

    let has_it = files(&[("pom.xml", &plugins(&failsafe(goals)))]);
    assert_eq!(has_it.commands, [units, later]);
    assert_eq!(has_it.by_hand, [""; 0]);

    // What only looks as if it ran them would be a green run without them.
    let has_none = [
        "x".to_string(),
        plugins(&failsafe("")),
        format!("<!-- {} -->", plugins(&failsafe(goals))),
        format!("<profiles>{}</profiles>", plugins(&failsafe(goals))),
        format!(
            "<pluginManagement>{}</pluginManagement>",
            plugins(&failsafe(goals))
        ),
        format!(
            "<properties><skipITs>true</skipITs></properties>{}",
            plugins(&failsafe(goals))
        ),
    ];
    for pom in &has_none {
        let found = files(&[("pom.xml", pom)]);
        assert_eq!(found.commands, [units], "{pom}");
        assert_eq!(
            found.by_hand,
            ["a.GateIT::opens", "a.GateITCase::opens", "a.ITGate::opens"],
            "{pom}"
        );
        let answer = found.answer();
        let why = answer["without_a_command_because"].to_string();
        assert!(why.contains("Failsafe"), "{answer}");
    }

    // What a parent brings counts, also one that is not in the tree.
    let parent = "<parent><artifactId>top</artifactId></parent>";
    let managed = format!(
        "<project><artifactId>top</artifactId><modules><module>gate</module></modules><pluginManagement>{}</pluginManagement></project>",
        plugins(&failsafe(goals))
    );
    let outside = format!(
        "<parent><artifactId>boot</artifactId><relativePath/></parent>{}",
        plugins(&failsafe(""))
    );
    assert_eq!(files(&[("pom.xml", &outside)]).commands, [units, later]);
    let it = test("GateIT");
    let of_two = |parent_pom: &str, pom: &str| {
        to_run(
            "gate/src/main/java/a/Gate.java",
            &[
                ("pom.xml", parent_pom),
                ("gate/pom.xml", pom),
                ("gate/src/test/java/a/GateIT.java", &it),
                ("gate/src/test/java/a/OtherTest.java", other),
            ],
        )
    };
    let only = later.replace("GateIT,GateITCase,ITGate", "GateIT");
    let pom = format!("{parent}{}", plugins(&failsafe("")));
    assert_eq!(of_two(&managed, &pom).commands, [&*only]);
    let bound = managed.replace("pluginManagement", "of");
    assert_eq!(of_two(&bound, parent).commands, [&*only]);
    // The one above is not the parent, whatever it has.
    let of_another = "<parent><artifactId>boot</artifactId></parent>";
    assert_eq!(of_two(&bound, of_another).commands, [""; 0]);

    // A build that gives them to Surefire itself.
    let own = plugins(
        "<plugin><artifactId>maven-surefire-plugin</artifactId><configuration><includes><include>**/*</include></includes></configuration></plugin>",
    );
    let all = "\"-Dtest=GateIT,GateITCase,GateSpecs,GateTest,ITGate\"";
    let run = format!("mvn test \"-Dsurefire.failIfNoSpecifiedTests=false\" {all}");
    assert_eq!(files(&[("pom.xml", &own)]).commands, [run]);
}

/// The plain command of a build is `mvn test`, and that starts no integration test.
#[test]
fn a_whole_build_has_its_integration_tests_too() {
    let it = format!("package a;\n{}", opens("GateIT"));
    let goals = "<executions><execution><goals><goal>integration-test</goal></goals></execution></executions>";
    let pom = format!("<plugin><artifactId>maven-failsafe-plugin</artifactId>{goals}</plugin>");
    let files = [("pom.xml", &*pom), ("src/test/java/a/GateIT.java", &*it)];
    let found = to_run("src/main/java/a/Gate.java", &files);
    assert_eq!(found.commands, ["mvn verify"]);
    let slow = [
        ("build.gradle", "sourceSets { slow { } }"),
        ("src/slow/java/a/GateIT.java", &it),
    ];
    let found = to_run("src/main/java/a/Gate.java", &slow);
    assert_eq!(found.commands, ["./gradlew test slow"]);
}

/// An answer that was cut says so, or an agent runs the commands it sees and is done.
#[test]
fn what_is_not_shown_is_counted() {
    let mut files = vec![(
        "gate/Gate.java".to_string(),
        "package a;\nclass Gate {\n    int open() { return 1; }\n}\n".to_string(),
    )];
    for n in 0..45 {
        files.push((format!("p{n}/pom.xml"), "x".into()));
        let test = format!(
            "package a;\nclass T{n} {{\n    @Test void opens() {{ new Gate().open(); }}\n}}\n"
        );
        files.push((format!("p{n}/T{n}.java"), test));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let gate = Repository::of(&files);
    assert!(gate.affected().answer().get("shown_in_part").is_none());
    gate.edit("gate/Gate.java", "return 1", "return 2");
    let found = gate.affected();
    assert_eq!(found.commands.len(), 45);
    let answer = found.answer();
    assert_eq!(answer["commands"].as_array().map(Vec::len), Some(40));
    assert_eq!(
        answer["shown_in_part"],
        serde_json::json!({ "commands": 45 })
    );
}

/// A repository can have a link to anywhere, and nothing that is not in the tree is read.
#[cfg(unix)]
#[test]
fn a_manifest_that_is_a_link_out_of_the_tree_is_not_read() {
    let outside = Repository::of(&[("pom.xml", "<modules><module>core</module></modules>")]);
    let gate = Repository::of(&[
        ("core/pom.xml", "x"),
        (
            "core/Gate.java",
            "package a;\nclass Gate {\n    int open() { return 1; }\n}\n",
        ),
        (
            "core/GateTest.java",
            "package a;\nclass GateTest {\n    @Test void opens() { new Gate().open(); }\n}\n",
        ),
        (
            "core/OtherTest.java",
            "package a;\nclass OtherTest {\n    @Test void other() { }\n}\n",
        ),
    ]);
    std::os::unix::fs::symlink(outside.0.join("pom.xml"), gate.0.join("pom.xml")).expect("link");
    gate.commit();
    gate.edit("core/Gate.java", "return 1", "return 2");
    let tests = "test \"-Dsurefire.failIfNoSpecifiedTests=false\"";
    assert_eq!(
        gate.affected().commands,
        [format!("mvn -f core {tests} \"-Dtest=GateTest\"")]
    );
}

/// `axiom record` puts its probes into the classes of these packages. The key of a type in a
/// type starts with the outer one, and that is no package.
#[test]
fn the_packages_of_a_project_have_no_type_in_them() {
    let gate = "package a.b;\n\nclass Gate {\n    static class Key {\n        static class Part { void turn() {} }\n    }\n}\n";
    let repository = Repository::of(&[
        ("src/main/java/a/b/Gate.java", gate),
        ("src/main/java/Lone.java", "class Lone { class Key {} }\n"),
        ("src/main/kotlin/top.kt", "package c\n\nfun open() {}\n"),
        ("tool.py", "class A:\n    pass\n"),
    ]);
    let index = AstIndex::new();
    index.scan_directory(&repository.0).expect("scan");
    let packages = Recording::packages(&index);
    assert_eq!(Vec::from_iter(packages), ["", "a/b", "c"]);
}

/// Three files of a module: its manifest, a test that has nothing to do with anything, and the
/// directory that it is in as its package.
fn module(files: &mut Vec<(String, String)>, dir: &str, manifest: &str, text: String) {
    let name = dir.rsplit('/').next().unwrap_or(dir).replace('-', "");
    files.push((format!("{dir}/{manifest}"), text));
    files.push((
        format!("{dir}/src/test/java/{name}/OwnTest.java"),
        format!("package {name};\n\nclass OwnTest {{\n    @Test\n    void own() {{\n    }}\n}}\n"),
    ));
}

/// A module called `test-kit` whose tests are listened to, by a class that uses another one.
fn kit(files: &mut Vec<(String, String)>, manifest: &str, text: String) {
    module(files, "test-kit", manifest, text);
    let mut add = |name: &str, text: &str| files.push((format!("test-kit/{name}"), text.into()));
    add(
        "src/test/resources/META-INF/services/org.junit.platform.launcher.TestExecutionListener",
        "kit.Recorder\n",
    );
    add(
        "src/test/java/kit/Recorder.java",
        "package kit;\n\npublic class Recorder implements TestExecutionListener {\n    public void executionFinished() { new Helper().write(); }\n}\n",
    );
    add(
        "src/test/java/kit/Helper.java",
        "package kit;\n\nclass Helper {\n    int write() { return 1; }\n}\n",
    );
}

/// The packages of the tests that a change to what the listener uses can break.
fn who_is_listened_to(files: &[(String, String)]) -> Vec<String> {
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let tree = Repository::of(&files);
    tree.edit("test-kit/src/test/java/kit/Helper.java", "1", "2");
    let tests = tree.tests().into_iter();
    tests
        .map(|test| test.replace(".OwnTest::own", ""))
        .collect()
}

/// What is in the test resources of a module runs for its tests, and for those of the modules
/// that take them in. It ran for every test of the tree (#173). Which modules those are their
/// manifests say: 52 of async-test-lib name the directory of another one, and the directory
/// that a file is in shows nothing of that. 502 of them depend on its main module, and with
/// that they get its jar, in which no test resource is.
#[test]
fn a_service_for_tests_runs_where_a_pom_takes_it_in() {
    let pom = |name: &str, more: &str| {
        format!("<project>\n  <artifactId>{name}</artifactId>\n{more}\n</project>\n")
    };
    let resources = |at: &str| {
        format!(
            "<build><plugins><plugin><artifactId>build-helper-maven-plugin</artifactId><configuration><resources><resource>\n  <directory>{at}</directory>\n</resource></resources></configuration></plugin></plugins></build>"
        )
    };
    let needs = |name: &str| {
        format!(
            "<dependencies><dependency><groupId>acme</groupId><artifactId>{name}</artifactId><type>test-jar</type></dependency></dependencies>"
        )
    };
    let uses = |name: &str| needs(name).replace("<type>test-jar</type>", "");
    let parent = |name: &str| {
        format!(
            "<parent><artifactId>{name}</artifactId><relativePath>../{name}/pom.xml</relativePath></parent>"
        )
    };
    let named = resources("${project.basedir}/../test-kit/src/test/resources");
    let modules = [
        ("near", pom("near", &named)),
        (
            "by-profile",
            pom(
                "by-profile",
                &format!("<profiles><profile><id>a</id>{named}</profile></profiles>"),
            ),
        ),
        ("above", pom("above", &named)),
        ("child", pom("child", &parent("above"))),
        ("jar", pom("acme-jar", &needs("acme-support"))),
        ("further", pom("further", &uses("acme-jar"))),
        ("in-part", pom("in-part", &needs("acme-${kind}"))),
        (
            "not-known",
            pom("not-known", &resources("${where}/src/test/resources")),
        ),
        // And who has nothing to do with it.
        (
            "user",
            pom(
                "user",
                &format!("<name>acme-support</name>{}", uses("acme-support")),
            ),
        ),
        ("further-user", pom("further-user", &uses("user"))),
        // The one called `jar` has them, and this only has a directory of that name.
        ("written-in", pom("written-in", &resources("src/main/jar"))),
        (
            "far",
            pom(
                "far",
                &format!(
                    "<!-- not {named} --><exclude>**/*$*</exclude>{}",
                    needs("acme-other")
                ),
            ),
        ),
        (
            "own",
            pom("own", &resources("${project.basedir}/src/it/resources")),
        ),
        (
            "plain",
            pom(
                "plain",
                "<parent><artifactId>acme-all</artifactId></parent>",
            ),
        ),
        ("test-kit/inner", pom("inner", "")),
    ];
    let mut files: Vec<(String, String)> = Vec::new();
    kit(&mut files, "pom.xml", pom("acme-support", ""));
    let all: String = modules
        .iter()
        .map(|(dir, _)| format!("<module>{dir}</module>"))
        .collect();
    let managed = needs("acme-support").replace("ies>", "yManagement>");
    let root = pom(
        "acme-all",
        &format!("<modules><module>test-kit</module>{all}</modules>{managed}"),
    );
    files.push(("pom.xml".into(), root));
    for (dir, text) in modules {
        module(&mut files, dir, "pom.xml", text);
    }
    let some = [
        "above",
        "byprofile",
        "child",
        "further",
        "inpart",
        "jar",
        "near",
        "notknown",
        "testkit",
    ];
    assert_eq!(who_is_listened_to(&files), some);

    // A test that no manifest is above can be run in any way.
    let mut more = files.clone();
    more.push((
        "loose/OwnTest.java".into(),
        "package loose;\n\nclass OwnTest {\n    @Test\n    void own() {\n    }\n}\n".into(),
    ));
    let root = more.iter().position(|(name, _)| name == "pom.xml");
    more.remove(root.expect("the one of all"));
    assert_eq!(who_is_listened_to(&more).len(), some.len() + 1);

    // What is not in the test resources is for whoever depends on the module.
    let everybody = 16;
    let mut more = files.clone();
    for (name, _) in &mut more {
        *name = name.replace("test/resources/META-INF", "main/resources/META-INF");
    }
    assert_eq!(who_is_listened_to(&more).len(), everybody);
    // Nor what a module puts in its jar that takes its own ones for more than its tests.
    let mut more = files.clone();
    for (_, text) in &mut more {
        let own = resources("src/test/resources");
        *text = text.replace(
            "<artifactId>acme-support</artifactId>\n\n",
            &format!("<artifactId>acme-support</artifactId>{own}"),
        );
    }
    let with_users = who_is_listened_to(&more);
    assert_eq!(with_users.len(), some.len() + 2, "{with_users:?}");
    // And how another tool puts its class path together is not known.
    files.push((
        "build.xml".into(),
        "<project><path location=\"test-kit/src/test/resources\"/></project>\n".into(),
    ));
    assert_eq!(who_is_listened_to(&files).len(), everybody);
}

#[test]
fn a_service_for_tests_runs_where_a_build_of_gradle_takes_it_in() {
    let modules = [
        (
            "near",
            "tasks.test { include(\"**/*Test.class\") }\nrepositories { maven(\"https://a.example/m\") }; dependencies { testImplementation(project(\":test-kit\").sourceSets.test.get().output) }\n",
        ),
        (
            "accessor",
            "dependencies { testRuntimeOnly(files(projects.testKit.dependencyProject.file(\"build/resources/test\"))) }\n",
        ),
        (
            "further",
            "dependencies { implementation(project(\":near\")) }\n",
        ),
        (
            "around",
            "subprojects { dependencies { \"testImplementation\"(project(\":test-kit\", configuration = \"tests\")) } }\n",
        ),
        ("around/below", "plugins { java }\n"),
        (
            "user",
            "plugins { near }\ndependencies { testImplementation(project(\":test-kit\")) }\n",
        ),
        (
            "far",
            "// not project(\":test-kit\")\ndependencies { implementation(\"acme:other:1\") }\n",
        ),
    ];
    let mut files: Vec<(String, String)> = Vec::new();
    kit(&mut files, "build.gradle.kts", "plugins { java }\n".into());
    files.push((
        "build.gradle.kts".into(),
        "allprojects { apply(plugin = \"java\") }\n".into(),
    ));
    let settings = "include(\":test-kit\", \":near\", \":accessor\", \":further\", \":around\", \":around:below\", \":user\", \":far\")\n";
    files.push(("settings.gradle.kts".into(), settings.into()));
    for (dir, text) in modules {
        module(&mut files, dir, "build.gradle.kts", text.into());
    }
    let some = ["accessor", "around", "below", "further", "near", "testkit"];
    assert_eq!(who_is_listened_to(&files), some);

    // What a module puts in its jar is for all who depend on it.
    let mut more = files.clone();
    for (name, text) in &mut more {
        if name == "test-kit/build.gradle.kts" {
            text.push_str("tasks.jar { from(sourceSets.test.get().output) }\n");
        }
    }
    let with_user = who_is_listened_to(&more);
    assert_eq!(with_user.len(), some.len() + 1, "{with_user:?}");

    // A plugin of the build says it for whoever applies it, and that is not looked at.
    let by_plugin =
        "class Kit { fun on(p: Project) = p.project(\":test-kit\").sourceSets.test.output }\n";
    let by_script =
        "dependencies { testImplementation project(path: ':test-kit', configuration: 'tests') }\n";
    let through_all = "val all = rootProject.subprojects.map { it.sourceSets.test.output }\n";
    let logic = "includeBuild(\"logic\")";
    let cases = [
        ("", "buildSrc/src/main/kotlin/Kit.kt", by_plugin, true),
        ("", "buildSrc/src/main/kotlin/Kit.kt", through_all, true),
        ("", "buildSrc/src/main/kotlin/Kit.kt", "class Kit\n", false),
        // That is for the build which has it.
        (
            "",
            "far/buildSrc/src/main/kotlin/Kit.kt",
            "class Kit\n",
            false,
        ),
        ("", "docs/buildSrc/src/main/kotlin/Kit.kt", by_plugin, false),
        ("", "gradle/kit.gradle", by_script, true),
        ("", "gradle/kit.gradle", "ext { junit = '6' }\n", false),
        (
            "",
            "gradle/kit.gradle",
            "dependencies { testImplementation project(':test-kit') }\n",
            false,
        ),
        (logic, "logic/src/main/kotlin/Kit.kt", by_plugin, true),
        (logic, "logic/src/main/kotlin/Kit.kt", "class Kit\n", false),
        // A build that is not in the tree can do anything, and so can one named by a value.
        ("includeBuild(\"../logic\")", "a.txt", "", true),
        ("includeBuild(logic)", "a.txt", "", true),
        // A project whose directory has another name than it has.
        (
            "project(\":kit\").projectDir = file(\"test-kit\")",
            "a.txt",
            "",
            true,
        ),
    ];
    for (setting, name, text, is_for_all) in cases {
        let mut more = files.clone();
        more.push((name.into(), text.into()));
        for (_, text) in &mut more {
            *text = text.replace("\":far\")", &format!("\":far\")\n{setting}"));
        }
        let expected = some.len() + 2 * usize::from(is_for_all);
        assert_eq!(
            who_is_listened_to(&more).len(),
            expected,
            "{setting} {name} {text}"
        );
    }
}

/// A server keeps what it read out of the files for the next question, and by then a test can call
/// something else.
#[test]
fn an_answer_goes_by_the_code_as_it_is_now() {
    let door = Repository::of(&[
        ("pom.xml", "<project/>\n"),
        (
            "src/main/java/p/Door.java",
            "package p;\npublic class Door {\n  int open() { return 1; }\n  int shut() { return 1; }\n}\n",
        ),
        (
            "src/test/java/p/DoorTest.java",
            "package p;\nclass DoorTest {\n  @Test void one() { new Door().open(); }\n  @Test void other() { new Door().shut(); }\n}\n",
        ),
    ]);
    let of_open = || {
        door.edit(
            "src/main/java/p/Door.java",
            "open() { return 1",
            "open() { return 2",
        );
        let tests = door.tests();
        door.reset();
        tests
    };
    assert_eq!(of_open(), ["p.DoorTest::one"]);
    door.edit("src/test/java/p/DoorTest.java", "shut()", "open()");
    door.commit();
    assert_eq!(of_open(), ["p.DoorTest::one", "p.DoorTest::other"]);
    door.edit(
        "src/test/java/p/DoorTest.java",
        "one() { new Door().open()",
        "one() { new Door().shut()",
    );
    door.commit();
    assert_eq!(of_open(), ["p.DoorTest::other"]);
}

/// A test that checks the code of its project opens it by a path, and the runner starts it in the
/// directory of its module. What a made-up project has in its own directory is none of that.
#[test]
fn a_test_that_opens_the_sources() {
    let gate = "package p;\n/** A gate. */\npublic class Gate {\n  int open() { return 1; }\n}\n";
    let lamp = "package q;\n/** A lamp. */\npublic class Lamp {\n}\n";
    let page = "package w;\n/** A page. */\npublic class Page {\n}\n";
    let tests = [
        ("core", "Calls", "", "new Gate().open();"),
        (
            "core",
            "One",
            "",
            "Files.readString(Path.of(\"src/main/java/p/Gate.java\"));",
        ),
        (
            "core",
            "All",
            "static final Path ALL = Path.of(\"src\", \"main\", \"java\");",
            "Files.walk(ALL);",
        ),
        (
            "core",
            "Lists",
            "static final List<String> ALL = List.of(\"src/test/java\", \"src/main/java\");",
            "walk(ALL);",
        ),
        (
            "core",
            "OfQ",
            "",
            "Files.walk(Paths.get(\"./src/main/java/q/\"));",
        ),
        (
            "web",
            "Beside",
            "",
            "new File(\"../core/src/main\").listFiles();",
        ),
        ("web", "Above", "", "Files.walk(Path.of(\"..\"));"),
        (
            "web",
            "FromTheRoot",
            "",
            "read(\"core/src/main/java/p/Gate.java\");",
        ),
        // These open none of it.
        (
            "core",
            "MadeUp",
            "@TempDir Path dir;",
            "write(dir, \"src/main/java\"); dir.resolve(\"src/main/java\");",
        ),
        (
            "core",
            "Says",
            "// Path.of(\"src/main/java\")",
            "assertThat(name).startsWith(\"src/main/java\");",
        ),
        ("core", "Source", "", "writeSourceFile(\"src\");"),
        (
            "web",
            "Other",
            "",
            "Files.walk(Path.of(\"src/main/java\"));",
        ),
        (
            "core",
            "OfP",
            "",
            "Files.walk(Path.of(\"src\", \"main\", \"java\", \"p\"));",
        ),
        // What is compiled is made of the sources.
        (
            "core",
            "Compiled",
            "",
            "Files.walk(Path.of(\"target/classes\"));",
        ),
        (
            "web",
            "Gradle",
            "",
            "new File(\"../core/build/classes/java/main/p\").list();",
        ),
        (
            "core",
            "Bytes",
            "",
            "Files.readAllBytes(Path.of(\"target\", \"classes\", \"q\", \"Lamp$Key.class\"));",
        ),
        (
            "core",
            "OfTests",
            "",
            "Files.walk(Path.of(\"target/test-classes\"));",
        ),
        // A module in another one is started in its own directory.
        (
            "core/it",
            "Within",
            "",
            "Files.walk(Path.of(\"src/main/java\"));",
        ),
    ];
    let tests = tests.map(|(module, name, field, code)| {
        let text = format!(
            "package p;\nclass {name}Test {{\n  {field}\n  @Test void one() {{ {code} }}\n}}\n"
        );
        (format!("{module}/src/test/java/p/{name}Test.java"), text)
    });
    let mut files = vec![
        (
            "pom.xml",
            "<project><modules><module>core</module><module>web</module></modules></project>\n",
        ),
        ("core/pom.xml", "<project/>\n"),
        ("web/pom.xml", "<project/>\n"),
        ("core/src/main/java/p/Gate.java", gate),
        ("core/src/main/java/q/Lamp.java", lamp),
        ("web/src/main/java/w/Page.java", page),
        (
            "deep/src/main/java/ab/a/Tap.java",
            "package ab.a;\nclass Tap {\n  int drops() { return 1; }\n}\n",
        ),
        // Kotlin can leave directories of a package out.
        (
            "deep/src/main/kotlin/Bolt.kt",
            "package ab.a\n/** A bolt. */\nclass Bolt {\n}\n",
        ),
        (
            "deep/src/test/java/p/DeepTest.java",
            "package p;\nclass DeepTest {\n  @Test void one() { Files.list(Path.of(\"target/classes/ab/a\")); }\n}\n",
        ),
        (
            "deep/src/test/java/p/KlassTest.java",
            "package p;\nclass KlassTest {\n  @Test void one() { Files.size(Path.of(\"target/classes/ab/a/Tap.class\")); }\n}\n",
        ),
        (
            "deep/src/test/java/p/TapsTest.java",
            "package p;\nclass TapsTest {\n  @Test void one() { new ab.a.Tap().drops(); }\n}\n",
        ),
        (
            "deep/src/test/java/p/OfATest.java",
            "package p;\nclass OfATest {\n  @Test void one() { Files.list(Path.of(\"target/classes/a\")); }\n}\n",
        ),
        (
            "deep/src/test/java/p/PartTest.java",
            "package p;\nclass PartTest {\n  @Test void one() { Files.list(Path.of(\"target/classes/ab/a/Ta\")); }\n}\n",
        ),
        // Not every project has a `src`.
        ("flat/code/Bell.java", "/** A bell. */\nclass Bell {\n}\n"),
        (
            "flat/test/p/FlatTest.java",
            "package p;\nclass FlatTest {\n  @Test void one() { Files.list(Path.of(\"code\")); }\n}\n",
        ),
    ];
    files.extend(
        tests
            .iter()
            .map(|(file, text)| (file.as_str(), text.as_str())),
    );
    let project = Repository::of(&files);
    for (file, from, to, expected) in [
        (
            "core/src/main/java/p/Gate.java",
            "return 1",
            "return 2",
            "Above All Beside Calls Compiled FromTheRoot Gradle Lists OfP One",
        ),
        // What is there for people is read as well.
        (
            "core/src/main/java/p/Gate.java",
            "A gate",
            "A door",
            "Above All Beside Compiled FromTheRoot Gradle Lists OfP One",
        ),
        (
            "core/src/main/java/q/Lamp.java",
            "A lamp",
            "A light",
            "Above All Beside Bytes Compiled Lists OfQ",
        ),
        (
            "web/src/main/java/w/Page.java",
            "A page",
            "A site",
            "Above Other",
        ),
        ("flat/code/Bell.java", "A bell", "A gong", "Above Flat"),
        (
            "deep/src/main/java/ab/a/Tap.java",
            "return 1",
            "return 2",
            "Above Deep Klass Taps",
        ),
        (
            "deep/src/main/kotlin/Bolt.kt",
            "A bolt",
            "A bar",
            "Above Deep Klass OfA Part",
        ),
    ] {
        project.edit(file, from, to);
        let found = project.tests();
        let names = found
            .iter()
            .filter_map(|test| test.strip_prefix("p.")?.strip_suffix("Test::one"));
        assert_eq!(
            names.collect::<Vec<_>>().join(" "),
            expected,
            "{file}: {to}"
        );
        project.reset();
    }
}
