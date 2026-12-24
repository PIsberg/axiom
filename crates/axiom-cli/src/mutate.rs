//! Finding out what really breaks when a symbol changes.
//!
//! Everything the cache audit reports compares two readings of one dependency
//! graph. When they agree, that is not evidence about the code: a call the
//! parsers never recorded is invisible to the forward walk and the reverse walk
//! alike, so both are confidently wrong together and the audit reports a zero.
//!
//! The only way past that is to stop asking the graph. Change a symbol, run the
//! project's own tests, and see which ones fail. A test that fails while its key
//! did not move is a proven hole, not a suspected one, and a test that fails
//! while the blast radius did not select it is a hole in the feature that
//! already ships.
//!
//! This edits files in place and restores them. `Restore` does it from `Drop`,
//! so a panic between writing and restoring still puts the tree back.

use axiom_ast::AstIndex;
use std::path::{Path, PathBuf};

/// A source file to put back the way it was found.
pub struct Restore {
    path: PathBuf,
    original: String,
    done: bool,
}

impl Restore {
    pub fn write(path: &Path, mutated: &str) -> std::io::Result<Self> {
        let original = std::fs::read_to_string(path)?;
        std::fs::write(path, mutated)?;
        Ok(Self {
            path: path.to_path_buf(),
            original,
            done: false,
        })
    }

    /// Put the file back and say whether it worked.
    ///
    /// Restoring is the one step that must not fail quietly: leaving a mutation
    /// behind corrupts the working tree of whoever ran this.
    pub fn restore(mut self) -> std::io::Result<()> {
        self.done = true;
        std::fs::write(&self.path, &self.original)
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if !self.done
            && let Err(e) = std::fs::write(&self.path, &self.original)
        {
            eprintln!(
                "FAILED TO RESTORE {}: {e}\nThe file still holds a mutation. \
                     Restore it from version control before doing anything else.",
                self.path.display()
            );
        }
    }
}

/// A source edit that changes behaviour without changing whether it compiles.
///
/// The distinction matters. A mutation that does not compile fails every test at
/// once, which says nothing about any dependency; the caller has to be able to
/// tell that case apart and throw it away. These are chosen to keep the shape of
/// the code and flip its meaning.
const SWAPS: &[(&str, &str)] = &[
    (" >= ", " <= "),
    (" <= ", " >= "),
    (" > ", " < "),
    (" < ", " > "),
    (" == ", " != "),
    (" != ", " == "),
    (" && ", " || "),
    (" || ", " && "),
    ("true", "false"),
    ("false", "true"),
    ("True", "False"),
    ("False", "True"),
];

/// A symbol, broken: what its file would read.
pub struct Mutation {
    pub file: PathBuf,
    pub mutated: String,
}

/// The first swap that can be made in the symbol's own lines, or `None` when
/// there is none, or when it cannot be told which lines are its own.
///
/// Only there, because the tests that fail are then put down to this symbol,
/// and being right about that is the entire value of the tool. The lines come from
/// the parser that indexed the symbol, reading the file as it is now. They were
/// once taken from `source_range`, and then from the first declaration in the
/// file with the same short name, and both broke one symbol and blamed another.
pub fn plan(index: &AstIndex, symbol: &str) -> Option<Mutation> {
    let file = PathBuf::from(index.file_of_symbol(symbol)?);
    let content = std::fs::read_to_string(&file).ok()?;
    let (start, end) = index.locate_source(symbol, &content).ok()?;
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();

    // Comment lines change nothing when edited, so a mutation there is an
    // equivalent mutant by construction and wastes a whole test run.
    let code: Vec<usize> = (start..end)
        .filter(|i| {
            let line = lines[*i].trim_start();
            !["//", "#", "*"].iter().any(|mark| line.starts_with(mark))
        })
        .collect();
    let (at, broken) = SWAPS.iter().find_map(|(from, to)| {
        let at = *code.iter().find(|i| lines[**i].contains(from))?;
        Some((at, lines[at].replacen(from, to, 1)))
    })?;
    lines[at] = broken;
    Some(Mutation {
        file,
        mutated: lines.join("\n") + "\n",
    })
}

#[cfg(test)]
mod tests {
    use super::plan;
    use axiom_ast::AstIndex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// What breaking `symbol` makes of a file with this text.
    fn mutate(name: &str, text: &str, symbol: &str) -> Option<String> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "axiom-mutate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("directory");
        std::fs::write(dir.join(name), text).expect("source");
        let index = AstIndex::new();
        index.scan_directory(&dir).expect("scan");
        assert!(
            index.get_symbol(symbol).is_some(),
            "{symbol} is not indexed"
        );
        let planned = plan(&index, symbol).map(|m| m.mutated);
        let _ = std::fs::remove_dir_all(&dir);
        planned
    }

    const SOURCE: &str = "pub fn is_open(depth: i32) -> bool {\n    depth > 0\n}\n\npub fn unrelated() -> i32 {\n    7\n}\n";

    /// `unrelated` has nothing to swap in its own body, so the honest answer is
    /// that it cannot be mutated. Located by `source_range`, back when that held
    /// `(0, signature length)`, it had `is_open` broken in its name.
    #[test]
    fn a_mutation_never_escapes_the_symbol_it_is_attributed_to() {
        assert_eq!(mutate("lib.rs", SOURCE, "unrelated"), None);
    }

    #[test]
    fn a_symbol_with_a_swappable_line_is_mutated_in_place() {
        let mutated = mutate("lib.rs", SOURCE, "is_open").expect("is_open has one");
        assert_eq!(mutated, SOURCE.replace("depth > 0", "depth < 0"));
    }

    /// Going by the short name, breaking either of these broke the first.
    #[test]
    fn two_methods_of_one_name_are_told_apart() {
        let source = "impl Door {\n    fn is_open(&self) -> bool {\n        self.angle > 0\n    }\n}\n\nimpl Shop {\n    fn is_open(&self) -> bool {\n        self.hour > 9\n    }\n}\n";
        let door = mutate("lib.rs", source, "Door::is_open").expect("a mutation");
        assert_eq!(door, source.replace("angle > 0", "angle < 0"));
        let shop = mutate("lib.rs", source, "Shop::is_open").expect("a mutation");
        assert_eq!(shop, source.replace("hour > 9", "hour < 9"));
    }

    /// One key for two declarations does not say which of them a test covers.
    #[test]
    fn a_symbol_declared_twice_is_not_mutated() {
        let source = "#[cfg(unix)]\nfn is_open(n: i32) -> bool {\n    n > 0\n}\n#[cfg(windows)]\nfn is_open(n: i32) -> bool {\n    n > 1\n}\n";
        assert_eq!(mutate("lib.rs", source, "is_open"), None);
    }

    /// Python and expression-bodied Kotlin and Scala open no brace, so the body
    /// has to be found by indentation instead.
    #[test]
    fn a_body_with_no_brace_is_bounded_by_indentation() {
        let source =
            "def compute(items):\n    return len(items) > 0\n\ndef other():\n    return True\n";
        let mutated = mutate("app.py", source, "compute").expect("compute has one");
        assert_eq!(mutated, source.replace("> 0", "< 0"));
    }

    #[test]
    fn a_generic_symbol_is_found_and_call_site_is_ignored() {
        let source = "fn caller() {\n    let x = is_open(10);\n}\n\npub fn is_open<T: Ord>(val: T) -> bool {\n    val > 0\n}\n";
        let mutated = mutate("lib.rs", source, "is_open").expect("is_open has one");
        assert_eq!(mutated, source.replace("val > 0", "val < 0"));
    }

    #[test]
    fn reverse_comparisons_and_python_booleans_are_swapped() {
        let source = "pub fn check(x: i32) -> bool {\n    x <= 10 && false\n}\n";
        let mutated = mutate("lib.rs", source, "check").expect("check has one");
        assert_eq!(mutated, source.replace("<=", ">="));

        let source = "def is_ready():\n    # True\n    return True\n";
        let mutated = mutate("app.py", source, "is_ready").expect("is_ready has one");
        assert_eq!(mutated, source.replace("return True", "return False"));
    }
}

#[cfg(test)]
mod output_tests {
    /// Cargo's summary line begins with "test " and contains FAILED, exactly as
    /// a failing test does. Counting it invented a failing test called
    /// "result:", which accused nobody, since no symbol answers to that name,
    /// and inflated the number a reader uses to judge how much ground truth a
    /// run produced.
    #[test]
    fn the_summary_line_is_not_a_failing_test() {
        let output = "\
test test_totally_unrelated ... ok
test test_gate_opens ... FAILED
test result: FAILED. 1 passed; 1 failed; 0 ignored
";
        let names = crate::failing_test_names(output);
        assert_eq!(names, vec!["test_gate_opens".to_string()], "{names:?}");
    }

    #[test]
    fn a_passing_run_reports_nothing() {
        let output = "test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed\n";
        assert!(crate::failing_test_names(output).is_empty());
    }
}
