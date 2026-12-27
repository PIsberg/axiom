//! What one edit of a file is an edit of. Whatever is not found here is left out of a test
//! run, so a line that belongs to no symbol has to count for something as well.

mod common;

use axiom_ast::{AstIndex, FileChange};

fn change(file: &str, before: &str, after: &str) -> FileChange {
    AstIndex::file_change(file, Some(before), Some(after), &[]).expect("a language that is read")
}

fn now(change: &FileChange) -> Vec<&str> {
    change.now.iter().map(String::as_str).collect()
}

const PY: &str = "import os
from json import loads

LIMIT = 3


class Gate:
    depth = 1

    @cached
    def open(self):
        return os.name

    def close(self):
        return loads('1')


def free():
    return LIMIT
";

#[test]
fn a_line_belongs_to_the_innermost_symbol() {
    let edits: [(&str, &str, &[&str]); 7] = [
        ("return os.name", "return 1", &["gate.py::Gate::open"]),
        ("@cached", "@once", &["gate.py::Gate::open"]),
        ("depth = 1", "depth = 2", &["gate.py::Gate"]),
        ("LIMIT = 3", "LIMIT = 4", &["gate.py::LIMIT"]),
        ("return LIMIT", "return LIMIT + 1", &["gate.py::free"]),
        ("def free():", "def free(a=1):", &["gate.py::free"]),
        ("class Gate:", "class Gate(Base):", &["gate.py::Gate"]),
    ];
    for (from, to, changed) in edits {
        let found = change("gate.py", PY, &PY.replace(from, to));
        assert_eq!(now(&found), changed, "{from}");
        assert!(found.gone.is_empty() && found.loose.is_none(), "{found:?}");
    }
    let same = change(
        "gate.py",
        PY,
        &PY.replace('\n', "\r\n").replace("\r\n\r\n\r\n", "\r\n\r\n"),
    );
    assert_eq!(
        now(&same),
        [""; 0],
        "blank lines and line endings are nothing"
    );
}

#[test]
fn what_comes_and_goes_is_named_by_the_index_it_is_in() {
    let renamed = change("gate.py", PY, &PY.replace("def free", "def loose"));
    assert_eq!(now(&renamed), ["gate.py::loose"]);
    assert_eq!(renamed.gone.iter().collect::<Vec<_>>(), ["gate.py::free"]);

    let new = AstIndex::file_change("gate.py", None, Some(PY), &[]).unwrap();
    assert_eq!(new.now.len(), 5, "{new:?}");
    let old = AstIndex::file_change("gate.py", Some(PY), None, &[]).unwrap();
    assert_eq!((old.now.len(), old.gone.len()), (0, 5), "{old:?}");
    assert!(AstIndex::file_change("a.toml", None, Some("a = 1"), &[]).is_none());
}

/// An import concerns who uses what it names. One that nobody here uses is there for what it
/// does or for others, and then its names have to be looked for elsewhere.
#[test]
fn an_import_concerns_who_uses_it() {
    let other = change("gate.py", PY, &PY.replace("from json", "from ujson"));
    assert_eq!(now(&other), ["gate.py::Gate::close"]);
    assert!(other.loose.is_none() && other.names.is_empty(), "{other:?}");

    let unused = change(
        "gate.py",
        PY,
        &PY.replace("import os", "import os\nfrom door import Lock"),
    );
    assert_eq!(now(&unused), [""; 0]);
    assert!(
        unused.names.iter().any(|(words, _)| words.contains("Lock")),
        "{unused:?}"
    );

    let init = change(
        "gate/__init__.py",
        "from .a import run\n",
        "from .b import run\n",
    );
    assert!(init.names[0].0.contains("run"), "{init:?}");

    let script = "import { a } from './a';\nimport { b } from './b';\nexport function f() { return a(); }\nexport function g() { return b(); }\n";
    let moved = change("x.ts", script, &script.replace("'./b'", "'./c'"));
    assert_eq!(now(&moved), ["x.ts::g"]);
    let sorted = "import { b } from './b';\nimport { a } from './a';\nexport function f() { return a(); }\nexport function g() { return b(); }\n";
    assert_eq!(now(&change("x.ts", script, sorted)), [""; 0]);
}

/// Code outside of every symbol runs for whoever loads the file.
#[test]
fn a_line_that_is_in_no_symbol_counts_for_all_of_them() {
    let found = change("gate.py", PY, &format!("{PY}\nregister(Gate)\n"));
    assert_eq!(found.now.len(), 5, "{found:?}");
    assert!(
        found.loose.as_deref().unwrap().contains("register"),
        "{found:?}"
    );

    let go = "//go:build linux\n\npackage gate\n\nfunc Open() {}\n";
    let found = change("gate.go", go, &go.replace("linux", "windows"));
    assert_eq!(now(&found), ["gate.go::Open"]);

    let docblock = "/** @jest-environment node */\n\nfunction a() {}\nfunction b() {}\n";
    let found = change("a.test.js", docblock, &docblock.replace("node", "jsdom"));
    assert_eq!(now(&found), ["a.test.js::a", "a.test.js::b"]);
}

/// Rust and Go resolve a name through what the files say, so the graphs before and after say
/// whom an import concerns.
#[test]
fn the_graph_says_whom_an_import_in_rust_concerns() {
    let text = "use a::run;

pub struct Gate;

impl Gate {
    pub fn open(&self) { run() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens() { Gate.open() }
}
";
    let found = change(
        "src/lib.rs",
        text,
        &text.replace("use a::run", "use b::run"),
    );
    assert!(found.resolved && found.loose.is_none(), "{found:?}");
    assert_eq!(now(&found), [""; 0]);

    let without = text.split("#[cfg(test)]").next().unwrap();
    let found = change("src/lib.rs", without, text);
    assert_eq!(now(&found), ["src/lib.rs::tests::opens"]);
    assert!(found.loose.is_none(), "{found:?}");

    let shown = format!("{text}\nimpl Marker for Gate {{}}\n");
    let found = change("src/lib.rs", text, &shown);
    assert!(
        found.names[0].0.contains("Gate") && found.loose.is_none(),
        "{found:?}"
    );

    let found = change("src/lib.rs", text, &format!("#![no_std]\n{text}"));
    assert_eq!(found.now.len(), 3, "{found:?}");
}

/// A key can stand for several declarations, and a line can hold several symbols.
#[test]
fn nothing_is_lost_where_symbols_share_a_key_or_a_line() {
    let twins =
        "#[cfg(windows)]\nfn name() -> u8 {\n    1\n}\n#[cfg(unix)]\nfn name() -> u8 {\n    2\n}\n";
    let found = change("a.rs", twins, &twins.replace("    2", "    3"));
    assert_eq!(now(&found), ["a.rs::name"]);

    let pair = "first, second = make(\n    1,\n    2,\n)\nthird = 3\n";
    let found = change("a.py", pair, &pair.replace("    2", "    4"));
    assert_eq!(now(&found), ["a.py::first", "a.py::second"]);

    let line = "const a = 1, b = function () {\n  return 1;\n};\n";
    let found = change("a.js", line, &line.replace("a = 1", "a = 2"));
    assert_eq!(now(&found), ["a.js::a", "a.js::b"]);
    let found = change("a.js", line, &line.replace("return 1", "return 2"));
    assert_eq!(now(&found), ["a.js::b"]);
}

#[test]
fn a_file_that_does_not_close_loses_no_line() {
    let text = "class Gate {\n    void open() {\n        run(1);\n\n    void close() {\n        run(2);\n    }\n}\n";
    for (from, to) in [
        ("run(1)", "run(3)"),
        ("run(2)", "run(4)"),
        ("void close", "int close"),
    ] {
        let found = change("Gate.java", text, &text.replace(from, to));
        assert!(!found.now.is_empty(), "{from}: {found:?}");
    }
}
