//! A recording leaves tests out that the graph cannot, so what is wrong with one is a test
//! that should have run. This records a real run: the recorder is compiled by the JDK that is
//! here and rides along in every JVM.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Starts a JVM for each test class, which is what a build tool does.
const RUNNER: &str = r#"package p;

public class Runner {
    public static void main(String[] args) throws Exception {
        if (args.length == 1) {
            Object test = Class.forName(args[0]).getDeclaredConstructor().newInstance();
            for (var method : test.getClass().getDeclaredMethods()) {
                if (method.isAnnotationPresent(Test.class) && !method.isAnnotationPresent(Slow.class)) method.invoke(test);
            }
            return;
        }
        String java = System.getProperty("java.home") + "/bin/java";
        for (String test : new String[] {"p.OpenTest", "p.ShutTest", "p.ChildTest", "p.KilledTest", "p.WaitingTest", "p.SourceTest", "p.BytesTest", "p.ModuleTest", "p.RedTest"}) {
            var one = new ProcessBuilder(java, "-cp", System.getProperty("java.class.path"), "p.Runner", test);
            int exit = one.inheritIO().start().waitFor();
            if (test.equals("p.RedTest")) report(exit);
            else if (exit != 0 && exit != 7) throw new AssertionError(test + " " + exit);
        }
        System.exit(1);
    }

    static void report(int exit) throws Exception {
        if (exit != 1) throw new AssertionError(exit);
        var to = java.nio.file.Path.of("target/surefire-reports/TEST-p.RedTest.xml");
        java.nio.file.Files.createDirectories(to.getParent());
        java.nio.file.Files.writeString(to, "<testsuite><testcase name='isLeftOut' classname='p.OpenTest'/>"
            + "<testcase name=\"works\" classname=\"p.RedTest\" time=\"0\"><failure>no</failure></testcase></testsuite>");
    }
}
"#;

/// Nothing uses it, which can also mean that nobody sees who does.
const LONE: &str = "package p;\n\nclass Lone {\n    int one() {\n        return 1;\n    }\n}\n";

const GATE: &str = "package p;

class Gate {
    static final int WIDTH = 3;

    int open() {
        return WIDTH;
    }

    int shut() {
        return 0;
    }

    int never() {
        return 1;
    }
}
";

fn test_class(name: &str, body: &str) -> String {
    format!(
        "package p;\n\nclass {name} {{\n    @Test\n    void works() throws Exception {{\n        {body}\n    }}\n\n    @Slow\n    @Test\n    void isLeftOut() {{\n    }}\n}}\n"
    )
}

impl Project {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        // With a space, as in the home directory of many.
        let root = std::env::temp_dir().join(format!("axiom record {} {n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = Self(root);
        let write = |name: &str, text: &str| project.write(name, text);
        write("src/main/java/p/Gate.java", GATE);
        let annotation =
            "@java.lang.annotation.Retention(java.lang.annotation.RetentionPolicy.RUNTIME)";
        write(
            "src/test/java/p/Test.java",
            &format!(
                "package p;\n\n{annotation}\n@interface Test {{\n}}\n\n{annotation}\n@interface Slow {{\n}}\n"
            ),
        );
        write("src/main/java/p/Lone.java", LONE);
        write("src/test/java/p/Runner.java", RUNNER);
        write(
            "src/test/java/p/OpenTest.java",
            &test_class("OpenTest", "new Gate().open();"),
        );
        write(
            "src/test/java/p/ShutTest.java",
            &test_class("ShutTest", "new Gate().shut();"),
        );
        let child = "new ProcessBuilder(System.getProperty(\"java.home\") + \"/bin/java\", \"-cp\", System.getProperty(\"java.class.path\"), \"p.Runner\", \"p.OpenTest\").inheritIO().start().waitFor(); Gate gate;";
        write(
            "src/test/java/p/ChildTest.java",
            &test_class("ChildTest", child),
        );
        let killed = "Gate gate; Runtime.getRuntime().halt(7);";
        write(
            "src/test/java/p/KilledTest.java",
            &test_class("KilledTest", killed),
        );
        let waits = child.replace("p.OpenTest", "p.KilledTest");
        write(
            "src/test/java/p/WaitingTest.java",
            &test_class("WaitingTest", &waits),
        );
        // Nothing in the code shows which file it opens, so this one is for the recording to find.
        let source = "java.nio.file.Files.readString(java.nio.file.Path.of(String.join(\"/\", \"src\", \"main\", \"java\", \"p\", \"Gate.java\")));";
        write(
            "src/test/java/p/SourceTest.java",
            &test_class("SourceTest", source),
        );
        let bytes = "Gate.class.getResourceAsStream(\"Gate.class\").readAllBytes();";
        write(
            "src/test/java/p/BytesTest.java",
            &test_class("BytesTest", bytes),
        );
        // It stops early, so nobody knows what it would run when it is right.
        let red = "if (System.nanoTime() != 0) throw new AssertionError(); new Gate().open();";
        write("src/test/java/p/RedTest.java", &test_class("RedTest", red));
        // What a program can ask about the JVM is the same with the recorder in it.
        let module = "if (Object.class.getModule().canRead(ModuleTest.class.getModule())) throw new AssertionError();";
        write(
            "src/test/java/p/ModuleTest.java",
            &test_class("ModuleTest", module),
        );
        write(".gitignore", "target/\n.axiom/\n");
        project.git(&["init", "-q", "-b", "main"]);
        project.commit();
        project
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut git = Command::new("git");
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            git.env_remove(name);
        }
        for one in [
            "user.name=a",
            "user.email=a@example.com",
            "commit.gpgsign=false",
            "core.autocrlf=false",
        ] {
            git.args(["-c", one]);
        }
        let out = git
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("git starts");
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    /// Commits a file under a name that the disk may not have for it.
    fn add_as(&self, file: &str, name: &str) {
        let out = Command::new("git")
            .args(["hash-object", "-w", file])
            .current_dir(&self.0)
            .output()
            .expect("git starts");
        let blob = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let entry = format!("100644,{blob},{name}");
        self.git(&["update-index", "--add", "--cacheinfo", &entry]);
        self.git(&["commit", "-q", "--no-verify", "-m", "a"]);
    }

    fn head(&self) -> String {
        let head = std::fs::read_to_string(self.0.join(".git/refs/heads/main")).unwrap();
        head.trim().to_string()
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", "a"]);
    }

    fn axiom(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("axiom starts");
        let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        (out.status.success(), said.into_owned())
    }

    /// Compiles and runs the tests under `axiom record`.
    fn record(&self) {
        let java = java();
        let sources: Vec<String> = ["main/java/p/Gate", "test/java/p/Test", "test/java/p/Runner"]
            .iter()
            .chain(&["test/java/p/OpenTest", "test/java/p/ShutTest"])
            .chain(&["test/java/p/ChildTest", "test/java/p/KilledTest"])
            .chain(&["test/java/p/WaitingTest", "test/java/p/SourceTest"])
            .chain(&["test/java/p/BytesTest", "test/java/p/ModuleTest"])
            .chain(&["test/java/p/RedTest"])
            .map(|name| format!("src/{name}.java"))
            .collect();
        for (to, from) in [
            ("target/classes", &sources[..1]),
            ("target/test-classes", &sources[1..]),
        ] {
            let out = Command::new(&java)
                .args([
                    "-m",
                    "jdk.compiler/com.sun.tools.javac.Main",
                    "-g",
                    "-d",
                    to,
                ])
                .args(["-cp", "target/classes"])
                .args(from)
                .current_dir(&self.0)
                .output()
                .expect("a JDK is installed");
            assert!(out.status.success(), "{out:?}");
        }
        let path = if cfg!(windows) { ';' } else { ':' };
        let command = format!(
            "\"{}\" -cp target/classes{path}target/test-classes p.Runner",
            java.display()
        );
        let (ok, said) = self.axiom(&["record", "--test-command", &command]);
        assert!(ok, "{said}");
        assert!(said.contains("Saw 7 of "), "{said}");
        assert!(said.contains("failed in p.RedTest"), "{said}");
    }

    /// The tests that `axiom affected` names, and what it says about the recording.
    fn affected(&self) -> (Vec<String>, serde_json::Value) {
        let (ok, said) = self.axiom(&["affected", "--format", "json"]);
        assert!(ok, "{said}");
        let answer: serde_json::Value = serde_json::from_str(&said).expect("json");
        assert_eq!(answer["run_everything"], false, "{answer}");
        let tests = answer["affected_tests"].as_array().unwrap();
        let tests = tests.iter().map(|test| test.as_str().unwrap().to_string());
        (tests.collect(), answer["recording"].clone())
    }
}

fn java() -> PathBuf {
    match std::env::var_os("JAVA_HOME") {
        Some(home) => Path::new(&home).join("bin").join("java"),
        None => "java".into(),
    }
}

/// Without a JDK there is nothing to record. CI has one, and says so.
fn has_java() -> bool {
    let found = Command::new(java()).arg("--list-modules").output();
    let found =
        found.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("jdk.compiler"));
    assert!(
        found || std::env::var_os("AXIOM_REQUIRE_TOOLCHAINS").is_none(),
        "AXIOM_REQUIRE_TOOLCHAINS is set and there is no JDK"
    );
    if !found {
        eprintln!("NOT RUN: no JDK here");
    }
    found
}

#[test]
fn a_test_that_did_not_run_a_method_is_not_run_for_its_body() {
    if !has_java() {
        return;
    }
    let project = Project::new();
    let edit = |from: &str, to: &str| {
        project.write("src/main/java/p/Gate.java", &GATE.replacen(from, to, 1));
        project.affected()
    };
    project.write("src/main/java/p/Lone.java", &LONE.replace('1', "2"));
    let (_, said) = project.axiom(&["affected"]);
    assert!(
        said.contains("nothing leads from p.Lone::one to a test"),
        "{said}"
    );
    project.write("src/main/java/p/Lone.java", LONE);
    // These use the class, and what is beside them does not.
    let (mut every, recording) = edit("class Gate", "final class Gate");
    assert!(recording.is_null());
    let users = ["Bytes", "Child", "Killed", "Open", "Red", "Shut", "Waiting"];
    assert_eq!(every, users.map(|name| format!("p.{name}Test::works")));
    // For a method the graph has who says its name, who starts a test class that does, and who
    // reads the class file.
    let (open, _) = edit("return WIDTH;", "return WIDTH + 1;");
    let callers = ["Bytes", "Child", "Open", "Red", "Waiting"];
    assert_eq!(open, callers.map(|name| format!("p.{name}Test::works")));
    project.write("src/main/java/p/Gate.java", GATE);
    project.record();

    // One that never ran is in question whatever changed, and so is one that was killed.
    // A child that was killed belongs to the test that started it.
    let always = [
        "p.ChildTest::isLeftOut",
        "p.KilledTest::isLeftOut",
        "p.KilledTest::works",
        "p.RedTest::isLeftOut",
        "p.RedTest::works",
        "p.WaitingTest::isLeftOut",
        "p.WaitingTest::works",
    ];
    let works = |names: &[&str]| -> Vec<String> {
        let names = names.iter();
        names.map(|name| format!("p.{name}Test::works")).collect()
    };
    let (open, recording) = edit("return WIDTH;", "return WIDTH + 1;");
    // Two of them read the source or the class file and run nothing of it. The graph has one.
    let of_open = ["Bytes", "Child", "Open", "Red", "Source", "Waiting"];
    assert_eq!(open, works(&of_open));
    assert_eq!(
        (&recording["tests_left_out"], &recording["tests_added"]),
        (&0.into(), &1.into())
    );
    // The child of one could run any method, and it is known that it did not run these.
    let of_shut = ["Bytes", "Shut", "Source", "Waiting"];
    let (shut, recording) = edit("return 0;", "return 2;");
    assert_eq!(shut, works(&of_shut));
    assert_eq!(
        (&recording["tests_left_out"], &recording["tests_added"]),
        (&1.into(), &1.into())
    );
    let (never, _) = edit("return 1;", "return 2;");
    assert_eq!(never, works(&["Bytes", "Source", "Waiting"]));

    // What is not a body is for the graph, and who read the file is one more. Of a method that is
    // new nobody says the name.
    every.push("p.SourceTest::works".to_string());
    every.sort();
    assert_eq!(edit("WIDTH = 3", "WIDTH = 4").0, every);
    let of_a_head = ["Bytes", "Child", "Shut", "Source", "Waiting"];
    assert_eq!(edit("int shut()", "long shut()").0, works(&of_a_head));
    assert_eq!(
        edit(
            "    int never()",
            "    int more() {\n        return 1;\n    }\n\n    int never()"
        )
        .0,
        works(&["Bytes", "Child", "Source", "Waiting"])
    );

    // That nobody runs it is known as well.
    project.write("src/main/java/p/Gate.java", GATE);
    project.write("src/main/java/p/Lone.java", &LONE.replace('1', "2"));
    let (lone, _) = project.affected();
    assert!(
        always.iter().all(|test| lone.iter().any(|one| one == test)),
        "{lone:?}"
    );
    assert!(
        !lone.iter().any(|one| one == "p.OpenTest::works"),
        "{lone:?}"
    );
    project.write("src/main/java/p/Lone.java", LONE);

    // It goes on being of use when other things were committed since.
    project.write(
        "src/main/java/p/Gate.java",
        &GATE.replace("return 1;", "return 2;"),
    );
    project.commit();
    project.write(
        "src/main/java/p/Gate.java",
        &GATE
            .replace("return 1;", "return 2;")
            .replace("return 0;", "return 5;"),
    );
    assert_eq!(project.affected().0, works(&of_shut));
}

/// Whoever sends a change could send a recording along that says no test runs it.
#[test]
fn a_recording_that_came_with_the_code_is_not_gone_by() {
    let project = Project::new();
    let edit = |from: &str, to: &str| {
        project.write("src/main/java/p/Gate.java", &GATE.replace(from, to));
        project.affected()
    };
    // The code says that this one opens it. Of a body a recording knows that better.
    let opens = "new java.io.File(\"src/main/java/p/Gate.java\").length();";
    project.write(
        "src/test/java/p/PathTest.java",
        &test_class("PathTest", opens),
    );
    project.commit();
    let (by_the_graph, _) = edit("return 1;", "return 2;");
    assert!(
        by_the_graph.iter().any(|test| test == "p.PathTest::works"),
        "{by_the_graph:?}"
    );
    let every = [
        "Bytes", "Child", "Killed", "Module", "Open", "Path", "Red", "Shut", "Source", "Waiting",
    ];
    let every = every
        .iter()
        .flat_map(|name| ["works", "isLeftOut"].map(|method| format!("p.{name}Test::{method}")));
    let tests: serde_json::Map<String, serde_json::Value> =
        every.map(|test| (test, 0.into())).collect();
    let recording = serde_json::json!({
        "at": project.head(), "command": "", "processes": 1, "unknown": [],
        "tests": tests, "files": {}, "read": {}, "sets": [[0]],
    });
    project.write(".axiom/ran.json", &recording.to_string());
    assert_eq!(project.affected().0, Vec::<String>::new());

    // To add it is a change that nobody can follow, and the next change is the one it is for.
    project.write("src/main/java/p/Gate.java", GATE);
    project.git(&["add", "-f", ".axiom/ran.json"]);
    project.commit();
    let (tests, recording) = edit("return 1;", "return 2;");
    assert_eq!(tests, by_the_graph);
    let why = recording["not_used"].as_str().unwrap_or_default();
    assert!(why.contains("ran.json is in git"), "{recording}");
    project.write("src/main/java/p/Gate.java", GATE);
    let (ok, said) = project.axiom(&["record", "--test-command", "git --version"]);
    assert!(!ok && said.contains("ran.json is in git"), "{said}");
    project.git(&["rm", "-q", "--cached", ".axiom/ran.json"]);
    project.git(&["commit", "-q", "--no-verify", "-m", "a"]);
    // The disk has none of these under that name, which is a change that cannot be followed.
    let is_refused = |name: &str| {
        let (_, said) = project.axiom(&["affected", "--format", "json"]);
        let answer: serde_json::Value = serde_json::from_str(&said).expect("json");
        let why = answer["recording"]["not_used"].as_str().unwrap_or_default();
        assert!(why.contains("ran.json is in git as"), "{name}: {answer}");
        project.git(&["rm", "-q", "--cached", name]);
        project.git(&["commit", "-q", "--no-verify", "-m", "a"]);
    };

    // A disk that does not tell letters apart, or passes over some, opens these as well.
    for name in [
        ".ax\u{131}om/ran.json",
        ".axiom/ran.j\u{17f}on",
        ".axiom/ran\u{200c}.json",
    ] {
        let other = project.0.join("target/other");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "{}").unwrap();
        project.add_as("target/other", name);
        is_refused(name);
    }

    // And one directory can have a second name, as AXIOM~1 is one on Windows.
    let (here, other) = (project.0.join(".axiom"), project.0.join("other"));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&here, &other).unwrap();
    #[cfg(windows)]
    {
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&other, &here])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    project.add_as("target/other", "other/ran.json");
    is_refused("other/ran.json");
    #[cfg(unix)]
    std::fs::remove_file(&other).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(&other).unwrap();

    #[cfg(unix)]
    {
        let (here, there) = (project.0.join(".axiom"), project.0.join("target/axiom"));
        std::fs::rename(&here, &there).unwrap();
        std::os::unix::fs::symlink(&there, &here).unwrap();
        let edited = GATE.replace("return 1;", "return 2;");
        project.write("src/main/java/p/Gate.java", &edited);
        // git leaves out the directory and not a link of that name, which is then a change
        // that cannot be followed.
        let (_, said) = project.axiom(&["affected", "--format", "json"]);
        let answer: serde_json::Value = serde_json::from_str(&said).expect("json");
        assert_eq!(answer["affected_tests"], serde_json::json!(by_the_graph));
        assert_eq!(answer["run_everything"], true, "{answer}");
        let why = answer["recording"]["not_used"].as_str().unwrap_or_default();
        assert!(why.contains(".axiom is a link"), "{answer}");
    }
}

#[test]
fn a_recording_is_of_a_commit_that_passed() {
    if !has_java() {
        return;
    }
    let project = Project::new();
    let kept = project.0.join(".axiom").join("ran.json");
    let (ok, said) = project.axiom(&["record", "--test-command", "exit 3"]);
    assert!(!ok && said.contains("nothing was kept"), "{said}");
    let (ok, said) = project.axiom(&["record", "--test-command", "git --version"]);
    assert!(!ok && said.contains("no test of this project"), "{said}");
    project.write("src/new.txt", "a");
    let (ok, said) = project.axiom(&["record", "--test-command", "git --version"]);
    assert!(
        !ok && said.contains("src/new.txt is not committed"),
        "{said}"
    );
    assert!(!kept.exists());

    // One that somebody wrote by hand is not trusted to be whole.
    project.write(".axiom/ran.json", "{\"at\": \"--output=x\"}");
    let (ok, said) = project.axiom(&["affected"]);
    assert!(!ok && said.contains("ran.json is damaged"), "{said}");
}
