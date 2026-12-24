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
        let dir = std::env::temp_dir().join(format!("axiom-cv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("create the package");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"door\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .expect("write the manifest");
        let source = format!(
            "pub fn is_open(n: i32) -> bool {{\n    n > 0\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{tests}}}\n"
        );
        std::fs::write(dir.join("src/lib.rs"), source).expect("write the source");
        Self(dir)
    }

    fn validate(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["cache-validate", "--path", ".", "--samples", "1"])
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
