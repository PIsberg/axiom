//! `cache-validate` says the graph missed a test when breaking a symbol made that
//! test fail. That holds only for a test which passed before. One that was red
//! already failed under every mutation and was reported each time as a hole in
//! the graph: 20 of the 176 found in this repository on 2026-12-24 were two such
//! tests, counted ten times.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Project(PathBuf);

impl Project {
    /// A package with one function that has a line to mutate, and the given tests.
    fn new(tag: &str, tests: &str) -> Self {
        Self::with(tag, "", tests)
    }

    /// The same, with something in between that has none.
    fn with(tag: &str, between: &str, tests: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("axiom-cv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("create the package");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"door\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .expect("write the manifest");
        let source = format!(
            "pub fn is_open(n: i32) -> bool {{\n    n > 0\n}}\n{between}\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{tests}}}\n"
        );
        std::fs::write(dir.join("src/lib.rs"), source).expect("write the source");
        Self(dir)
    }

    fn validate(&self) -> Output {
        self.validate_with(&["--samples", "1"])
    }

    fn validate_with(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["cache-validate", "--path", "."])
            .args(args)
            .args(["--depth", "1", "--test-command", "cargo test --lib"])
            .current_dir(&self.0)
            .env("CARGO_TARGET_DIR", self.0.join("target"))
            .output()
            .expect("run axiom")
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_test_that_was_red_before_is_not_a_hole_in_the_graph() {
    let project = Project::new(
        "red",
        "    #[test]\n    fn opens() {\n        assert!(is_open(1));\n    }\n\n    #[test]\n    fn already_red() {\n        assert_eq!(1, 2);\n    }\n",
    );
    let out = project.validate();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("1 failed, 0 missed by closure, 0 by blast radius"),
        "{said}"
    );
    assert!(said.contains("every failing test was selected"), "{said}");
    assert!(
        said.contains("already_red"),
        "it has to say what it left out: {said}"
    );
}

/// How far to look is a choice between tests that are missed and tests that are run in
/// vain, and one run over the suite can show both for every depth.
#[test]
fn what_each_depth_would_have_selected_is_shown() {
    let project = Project::with(
        "depths",
        "fn near(n: i32) -> bool { is_open(n) }\nfn far(n: i32) -> bool { near(n) }\n",
        "
    #[test]
    fn at_one() { assert!(is_open(1)); }
    #[test]
    fn at_two() { assert!(near(1)); }
    #[test]
    fn at_three() { assert!(far(1)); }
    #[test]
    fn at_three_as_well() { assert!(far(2)); }
    #[test]
    fn in_vain() { let _ = is_open(1); }
",
    );
    let out = project.validate();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("4 failed, 0 missed by closure, 3 by blast radius"),
        "{said}"
    );
    for line in [
        "depth 1:    1 of 4 (25%), and   2.0 of 5 tests to run for a change",
        "depth 2:    2 of 4 (50%), and   3.0 of 5",
        "depth 3:    4 of 4 (100%), and   5.0 of 5",
        "axiom affected:    4 of 4 (100%), and   5.0 of 5",
        "axiom affected: every failing test would have run.",
    ] {
        assert!(said.contains(line), "{line} is not in: {said}");
    }
    assert!(!said.contains("depth 4:"), "it adds nothing: {said}");
}

/// A test that says why it failed may quote a compiler, as those of this repository do.
/// The mutation was then thrown away as one that does not compile, and the more tests it
/// broke the likelier that was.
#[test]
fn a_test_that_quotes_a_compiler_error_has_run() {
    let project = Project::new(
        "quotes",
        "    #[test]\n    fn opens() {\n        assert!(is_open(1), \"error[E0308]: could not compile\");\n    }\n",
    );
    let out = project.validate();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("1 failed, 0 missed by closure"), "{said}");
}

/// Nothing can be learned from breaking what does not work to begin with, and
/// every mutation would come back as "did not compile, skipped".
#[test]
fn a_suite_that_does_not_compile_is_refused() {
    let project = Project::new(
        "broken",
        "    #[test]\n    fn opens() {\n        nothing_like_it();\n    }\n",
    );
    let out = project.validate();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(said.contains("does not compile"), "{said}");
}

/// Samples answer how good the graph is. What a change to one function breaks is asked by
/// its name, and one that is not there is no reason to break something else.
#[test]
fn the_symbols_to_break_can_be_named() {
    let project = Project::with(
        "named",
        "pub fn is_shut(n: i32) -> bool {\n    n < 1\n}\n",
        "    #[test]\n    fn opens() {\n        assert!(is_open(1));\n    }\n
    #[test]\n    fn shuts() {\n        assert!(is_shut(0));\n    }\n",
    );
    let out = project.validate_with(&["--symbol", "is_shut"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("[1/1] src/lib.rs::is_shut ... 1 failed"),
        "{said}"
    );

    let out = project.validate_with(&["--symbol", "is_shut", "--symbol", "nosuch"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(said.contains("nosuch"), "{said}");
}
