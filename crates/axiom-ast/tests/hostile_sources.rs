//! A repository can hold any file, and scanning it must come to an end.
//!
//! A server scans what it is pointed at. A file of sixty thousand open brackets
//! is sixty kilobytes, and a parser that goes one call deeper for each of them
//! overflows its stack, which ends the process and cannot be caught.

mod common;

use axiom_ast::AstIndex;
use common::indexed;
use std::time::{Duration, Instant};

const DEEP: usize = 60_000;

/// What opens one level, what closes it, and what goes in the middle.
const NESTED: [(&str, &str, &str); 18] = [
    ("#if a\n", "#endif\n", "int b(int c);\n"),
    ("int b(\n#if a\n", ")\n#endif\n", "int c"),
    ("class A { fun b() = object : A() { ", " } }", ""),
    ("object a:\n def b(x: Int):\n", "", ""),
    ("(", ")", "1"),
    ("[", "]", "1"),
    ("{", "}", ""),
    ("a(", ")", "() => 1"),
    ("a<", ">", "b"),
    ("[[", "]]", "a"),
    ("function f() { ", " }", ""),
    ("const f = () => { ", " };", ""),
    ("const o = { a: ", " };", "1"),
    ("x = { a: { ", " } };", "b() {}"),
    ("describe('a', () => { ", " });", "it('b', () => {});"),
    ("class A { m() { ", " } }", ""),
    ("namespace a { ", " }", "int b();"),
    ("`${", "}`", "1"),
];

/// The text is given to the parsers directly. Through the disk, this measures how
/// long a virus scanner takes over such a file, which can be minutes.
#[test]
fn a_file_nested_without_end_is_read_to_its_end() {
    std::thread::scope(|scope| {
        for exts in AstIndex::extensions_by_parser() {
            scope.spawn(|| read_nested(exts[0]));
        }
        // One parser, and rules of their own.
        scope.spawn(|| read_nested("kt"));
        scope.spawn(|| read_nested("scala"));
    });
}

fn read_nested(ext: &str) {
    let small = match ext {
        "py" => "def a():\n    pass\n",
        "rs" => "fn a() {}\n",
        "go" => "package a\n\nfunc a() {}\n",
        "java" => "class a {}\n",
        "kt" => "fun a() {}\n",
        "scala" => "def a() = 1\n",
        "ts" => "function a() {}\n",
        _ => "void a() {}\n",
    };
    let index = indexed(&[(&format!("tests/deep.{ext}"), small)]);
    assert!(index.locate_source("a", small).is_ok(), "{ext}");
    for (open, close, middle) in NESTED {
        let closed = open.repeat(DEEP) + middle + &close.repeat(DEEP);
        let unclosed = open.repeat(DEEP) + middle;
        for text in [format!("const v = {closed};\n"), closed, unclosed] {
            let text = text + "\n" + small;
            // It takes about a second. Reading on from each bracket to the end of
            // the file again takes minutes, and does so every time, which a busy
            // machine does not.
            let is_quick = (0..3).any(|_| {
                let started = Instant::now();
                let _ = index.locate_source("a", &text);
                started.elapsed() < Duration::from_secs(30)
            });
            assert!(
                is_quick,
                "{DEEP} times {open:?} in a .{ext} file takes 30 s"
            );
        }
    }
}

/// The shortest thing that looks like a whole comment opens one.
#[test]
fn a_comment_is_not_closed_by_its_own_star() {
    let index = indexed(&[(
        "src/a.js",
        "/*/\n` opens nothing\n*/\nfunction after() {}\n/**/ function last() {}\n",
    )]);
    assert_eq!(index.symbol_paths(), ["src/a.js::after", "src/a.js::last"]);
}
