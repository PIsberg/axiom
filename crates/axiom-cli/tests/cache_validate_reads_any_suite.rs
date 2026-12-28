//! `cache-validate` takes any test command, and could read the output of cargo alone. On a
//! pytest project it broke a function, a test failed, and it said "no test failed" (#151).
//!
//! The suite here is a program that writes the report pytest writes, or none. It is built by
//! cargo, which is there whenever these tests run, and pytest may not be.

use std::path::PathBuf;
use std::process::{Command, Output};

const SHOP: &str = "def is_open(depth):\n    return depth > 0\n";
const TESTS: &str = "from shop import is_open\n\n\ndef test_open_when_deep():\n    assert is_open(3)\n\n\ndef test_other():\n    assert True\n";

/// Its first argument says what the suite does, the second is the name of the report.
const SUITE: &str = r#"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_broken = !std::fs::read_to_string("shop.py").unwrap().contains("depth > 0");
    let case = |name: &str, red: bool| {
        let why = if red { "<failure message=\"assert False\">no</failure>" } else { "" };
        format!("<testcase classname=\"test_shop\" name=\"{name}\" time=\"0.001\">{why}</testcase>")
    };
    let red_before = args[0] == "red-before";
    let red = is_broken || red_before || args[0] == "always-fails";
    if matches!(&*args[0], "report" | "red-before") {
        let cases = case("test_open_when_deep", is_broken) + &case("test_other", red_before);
        let text = format!("<?xml version=\"1.0\"?><testsuites><testsuite name=\"pytest\">{cases}</testsuite></testsuites>");
        std::fs::write(&args[1], text).unwrap();
    }
    std::process::exit(i32::from(red && args[0] != "says-nothing"));
}
"#;

struct Project(PathBuf);

impl Project {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("axiom-cvr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("suite/src")).expect("create the project");
        for (file, text) in [
            ("shop.py", SHOP),
            ("test_shop.py", TESTS),
            ("suite/src/main.rs", SUITE),
            (
                "suite/Cargo.toml",
                "[package]\nname = \"suite\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
            ),
        ] {
            std::fs::write(dir.join(file), text).expect("write the project");
        }
        Self(dir)
    }

    /// Breaks `is_open` with the suite asked to behave in this way.
    fn validate(&self, suite: &str) -> (Output, String) {
        self.validate_with(&format!(
            "cargo run -q --manifest-path suite/Cargo.toml -- {suite}"
        ))
    }

    fn validate_with(&self, command: &str) -> (Output, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["cache-validate", "--path", ".", "--symbol", "is_open"])
            .args(["--test-command", command])
            .current_dir(&self.0)
            .env("CARGO_TARGET_DIR", self.0.join("target"))
            .output()
            .expect("run axiom");
        let said = [&out.stdout, &out.stderr].map(|s| String::from_utf8_lossy(s).into_owned());
        let source = std::fs::read_to_string(self.0.join("shop.py")).expect("the source");
        assert_eq!(source, SHOP, "it has to be put back");
        (out, said.concat())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_failing_test_is_read_from_the_report() {
    let (out, said) = Project::new("report").validate("report out.xml");
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("1 failed, 0 missed by closure, 0 by blast radius, 0 by axiom affected"),
        "{said}"
    );
}

/// "no test failed" was said of a run in which one did. That it failed is all that is known.
#[test]
fn a_command_that_fails_and_names_no_test_is_counted_apart() {
    let (_, said) = Project::new("mute").validate("no-report");
    assert!(!said.contains("no test failed"), "{said}");
    assert!(
        said.contains("the command failed and names no test"),
        "{said}"
    );
    for line in [
        "Mutations nothing noticed:              0",
        "Mutations that failed without a name:   1",
        "--junitxml",
    ] {
        assert!(said.contains(line), "{line} is not in: {said}");
    }
    assert!(
        !said.contains("Raise --samples"),
        "more of them would not help: {said}"
    );
}

/// With a command that fails whatever is done, each symbol would seem to break something.
#[test]
fn a_command_that_fails_from_the_start_and_names_no_test_is_refused() {
    let (out, said) = Project::new("dead").validate("always-fails");
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("before anything is changed"), "{said}");
}

#[test]
fn a_test_that_a_report_has_as_red_before_is_left_out() {
    let (out, said) = Project::new("red").validate("red-before out.xml");
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 test(s) fail without a change"), "{said}");
    assert!(said.contains("test_shop::test_other"), "{said}");
    assert!(said.contains("1 failed, 0 missed by closure"), "{said}");
}

/// Surefire leaves the reports of the last build where they are.
#[test]
fn a_report_of_an_earlier_run_is_not_read() {
    let project = Project::new("old");
    let old = "<testsuite><testcase classname=\"test_shop\" name=\"test_open_when_deep\"><failure/></testcase></testsuite>";
    std::fs::write(project.0.join("TEST-old.xml"), old).expect("write the old report");
    let (out, said) = project.validate("says-nothing");
    assert!(out.status.success(), "{said}");
    assert!(!said.contains("fail without a change"), "{said}");
    assert!(said.contains("no test failed"), "{said}");
}

/// It was split at each space and started without a shell, so a quoted argument came as two,
/// and `mvn`, which is a script on Windows, did not start.
#[test]
fn the_command_is_one_that_a_shell_understands() {
    let (out, said) = Project::new("shell").validate("report \"the report.xml\"");
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 failed, 0 missed by closure"), "{said}");
}

/// Python takes the bytecode it kept for the source when the size and the second of the last
/// change are the same, and `>` is as long as `<`. A quick suite then ran what the change
/// before had left, and so did the project after everything was put back.
#[test]
fn no_bytecode_of_the_broken_source_is_left() {
    let works = |python: &&str| {
        let out = Command::new(python).arg("--version").output();
        out.is_ok_and(|out| out.status.success())
    };
    let Some(python) = ["python3", "python"].into_iter().find(works) else {
        assert!(
            std::env::var_os("AXIOM_REQUIRE_TOOLCHAINS").is_none(),
            "AXIOM_REQUIRE_TOOLCHAINS is set and there is no Python"
        );
        eprintln!("not run: there is no Python here");
        return;
    };
    let project = Project::new("bytecode");
    let suite = "import shop\nprint('test opens ...', 'ok' if shop.is_open(3) else 'FAILED')\n";
    std::fs::write(project.0.join("suite.py"), suite).expect("write the suite");
    let (out, said) = project.validate_with(&format!("{python} suite.py"));
    assert!(out.status.success(), "{said}");
    assert!(
        !project.0.join("__pycache__").exists(),
        "what is in there may be of the broken source: {said}"
    );
}
