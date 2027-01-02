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

/// How long each of two lists is that could multiply.
const MANY: usize = 3_000;

/// What this gives, when it takes less than a minute in one of three times. A machine that
/// is busy with something else is not so each time; reading a list again for each thing in
/// it is.
fn in_a_minute<T>(work: impl Fn() -> T) -> Result<T, Duration> {
    let mut least = Duration::MAX;
    for _ in 0..3 {
        let started = Instant::now();
        let done = work();
        least = least.min(started.elapsed());
        if least < Duration::from_secs(60) {
            return Ok(done);
        }
    }
    Err(least)
}

/// What opens one level, what closes it, and what goes in the middle.
const NESTED: [(&str, &str, &str); 21] = [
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
    ("func a() { x := func(b T) c { ", " } }", ""),
    ("func(b T) ", "", "{}"),
    ("var (\n", ")\n", "b = 1"),
];

/// What only nests in Rust, where a comment does as well.
const NESTED_IN_RUST: [(&str, &str, &str); 12] = [
    ("/*", "*/", ""),
    ("fn() -> ", "", "u8"),
    ("dyn A + ", "", "B"),
    ("&'a mut ", "", "u8"),
    ("use a::{a::{", "}}", "b"),
    ("match a { a => { ", " } }", ""),
    ("impl A for B { fn a() { ", " } }", ""),
    ("macro_rules! a { () => { ", " } }", ""),
    ("a!(|a| ", ")", "1"),
    ("#[a(", ")]", ""),
    ("if let Some(a) = a.a(|a| ", ")", "a"),
    ("<a as ", ">::a", "b"),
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
    let of_rust = NESTED_IN_RUST.iter().filter(|_| ext == "rs");
    for (open, close, middle) in NESTED.iter().chain(of_rust) {
        let closed = open.repeat(DEEP) + middle + &close.repeat(DEEP);
        let unclosed = open.repeat(DEEP) + middle;
        for text in [format!("const v = {closed};\n"), closed, unclosed] {
            let text = text + "\n" + small;
            // It takes about a second. Reading on from each bracket to the end of
            // the file again takes minutes.
            let quick = in_a_minute(|| {
                let _ = index.locate_source("a", &text);
                if text.starts_with("const v") {
                    let other = text.replacen("const v", "const w", 1);
                    let file = format!("a.{ext}");
                    let _ = AstIndex::file_change(&file, Some(&text), Some(&other), &[]);
                }
            });
            if let Err(took) = quick {
                panic!("{DEEP} times {open:?} in a .{ext} file takes {took:?}");
            }
        }
    }
}

/// What runs on load is read from the text once more, when somebody asks.
#[test]
fn what_runs_on_load_is_read_to_its_end_as_well() {
    for ext in ["py", "ts"] {
        let mut files = Vec::new();
        for (i, (open, close, middle)) in NESTED.iter().enumerate() {
            let unclosed = open.repeat(DEEP / 4) + middle;
            files.push((format!("a{i}/open.{ext}"), unclosed.clone()));
            files.push((format!("a{i}/b.{ext}"), unclosed + &close.repeat(DEEP / 4)));
        }
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(name, text)| (&**name, &**text))
            .collect();
        let index = indexed(&files);
        let started = Instant::now();
        index.tests_reaching(["a"]);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(20), "{took:?} for .{ext}");
    }
}

/// Each of these files names all the others, in imports, in strings and in a manifest.
#[test]
fn what_scripts_load_does_not_multiply() {
    let few = MANY / 10;
    let list = |many: usize, one: &str| -> String {
        (0..many)
            .map(|i| one.replace('#', &i.to_string()))
            .collect()
    };
    let names = list(MANY * 10, "'x#/index.ts',\n");
    let packages = list(MANY, "import 'p#';\nimport { a# } from './b#';\n");
    let config = list(MANY, "\"p#\": \"1\", ")
        .trim_end_matches(", ")
        .to_string();
    let manifest = format!("{{ \"dependencies\": {{ {config} }} }}");
    let aliases = "alias: { ".repeat(MANY);
    let mut files = vec![
        ("package.json".to_string(), manifest),
        ("vite.config.ts".to_string(), aliases),
        (
            "src/names.ts".to_string(),
            format!("export const all = [{names}];\n"),
        ),
        ("src/packages.ts".to_string(), packages),
    ];
    for i in 0..few {
        let next = i + 1;
        files.push((
            format!("src/d{i}/index.ts"),
            format!("import '../d{next}/index';\nexport function f{i}() {{ return g(); }}\n"),
        ));
        files.push((
            format!("test/t{i}.test.ts"),
            format!("import '../src/names';\nimport '../src/packages';\nimport '../src/d0/index';\ntest('t{i}', () => {{ f0(); }});\n"),
        ));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let tree = common::Tree::of(&files);
    let index = tree.scan();
    let all: Vec<String> = index.symbol_paths();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let quick = in_a_minute(|| {
        index.untested(&all);
        index.tests_to_run(all.iter().copied(), &[]).len()
    });
    let found = quick.unwrap_or_else(|took| panic!("{took:?}"));
    assert_eq!(found, few);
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

/// A key has the names of what is around it. One long name, or a name at every level,
/// is not copied into the keys of all that is below.
#[test]
fn a_long_name_is_not_in_every_key_below_it() {
    let long = "a".repeat(20_000);
    let list = |one: &str| {
        let all: Vec<String> = (0..MANY)
            .map(|i| one.replace('#', &i.to_string()))
            .collect();
        all.join("\n")
    };
    let nested = |open: &str| list(open) + "\n" + &"}\n".repeat(MANY);
    let shapes = [
        ("java", format!("package {long};\n{}", list("class C# {}"))),
        (
            "java",
            format!("class {long} {{\n{}\n}}", list("void f#() {}")),
        ),
        ("java", nested("class C# { void f#() {}")),
        ("scala", list("package a#\nclass C#")),
        (
            "kt",
            format!(
                "class A {{\nfun `{long}`() {{}}\n}}\n{}",
                list("fun f#() = A()")
            ),
        ),
        (
            "test.ts",
            format!(
                "describe('{long}', () => {{\n{}\n}});",
                list("it('t#', () => {});")
            ),
        ),
        ("ts", format!("class {long} {{\n{}\n}}", list("m#() {}"))),
        (
            "test.ts",
            nested("describe('d#', () => { it('t#', () => {});").replace('}', "});"),
        ),
        (
            "cpp",
            format!("namespace {long} {{\n{}\n}}", list("void f#() {}")),
        ),
        ("cpp", nested("namespace n# { void f#() {}")),
        (
            "rs",
            format!("mod {long} {{\n{}\n}}", list("    fn f#() {}")),
        ),
        ("rs", nested("mod m# {\nfn f#() {}")),
        (
            "py",
            format!("class {long}:\n{}", list("    def f#(self):\n        pass")),
        ),
        (
            "go",
            format!(
                "package a\n\ntype {long} struct {{}}\n{}",
                list("func F#() {}")
            ),
        ),
    ];
    for (i, (ext, text)) in shapes.iter().enumerate() {
        let index = indexed(&[(&format!("a/deep.{ext}"), text)]);
        let keys: usize = index.symbol_paths().iter().map(String::len).sum();
        assert!(
            keys < 40 * text.len(),
            "{i} in .{ext}: {keys} from {}",
            text.len()
        );
    }
}

/// What a list says once is kept once, and not for each of what it is said about.
///
/// Each of these is two long lists, and took the product of the two in memory. The last
/// is one, that was looked through for each thing in it.
#[test]
fn two_long_lists_do_not_multiply() {
    let count = |many: usize, one: &str, between: &str| {
        let all: Vec<String> = (0..many)
            .map(|i| one.replace('#', &i.to_string()))
            .collect();
        all.join(between)
    };
    let list = |one: &str, between: &str| count(MANY, one, between);
    let long = "a".repeat(20_000);
    let shapes = [
        (
            "java",
            format!(
                "class A {{ Map<{}> {}; }}",
                list("T#", ", "),
                list("f#", ", ")
            ),
        ),
        (
            "java",
            format!("class A {{ {} }}", list("Gate f#() { return null; }", "\n")),
        ),
        (
            "java",
            format!(
                "{}\n{}",
                list("import static a.A#.*;", "\n"),
                list("class B# { void b() {} }", "\n")
            ),
        ),
        ("java", format!("class A extends {} {{}}", list("B#", ", "))),
        (
            "kt",
            format!(
                "fun a() {{ {} }}\n{}",
                list("T#()", "; "),
                list("fun f#() = a()", "\n")
            ),
        ),
        (
            "scala",
            format!("import {}.{{{}}}", list("a#", "."), list("B#", ", ")),
        ),
        (
            "scala",
            format!("import {}\n{}", list("A#", "."), list("class C#", "\n")),
        ),
        (
            "java",
            format!(
                "{}\n{}",
                list("import a#.B;", "\n"),
                list("class C# { B b; }", "\n")
            ),
        ),
        (
            "java",
            format!(
                "class A {{ Map<{}> all() {{}} }}\nclass B {{ {} }}\n{}",
                list("T#", ", "),
                list("void m#(A a) { a.all(); }", "\n"),
                list("class T# {}", "\n"),
            ),
        ),
        (
            "java",
            format!(
                "class B {{ {} }}\n{}",
                list("void m#(T0 a) { a.next(); }", "\n"),
                (0..MANY)
                    .map(|i| format!("class T{i} {{ T{} next() {{}} }}\n", i + 1))
                    .collect::<String>(),
            ),
        ),
        (
            "java",
            format!("class A {{\n{}\n}}", count(DEEP, "void f#() {}", "\n")),
        ),
        (
            "java",
            format!(
                "class A {{ Map<{}> {}; void a() {{ this.f0.x(); }} }}",
                count(DEEP, "T#", ", "),
                count(DEEP, "f#", ", "),
            ),
        ),
        // What a name of a type means: one name that every type has, one that comes from far
        // above, one behind many others, and names in strings.
        (
            "java",
            format!(
                "class A {{\n{}\n}}",
                list(
                    "class T# extends B { class Key {} Key k; void m#() { new Key(); } }",
                    "\n"
                )
            ),
        ),
        (
            "java",
            format!(
                "class T0 {{ class Key {{}} }}\n{}\nclass B {{\n{}\n}}",
                (1..MANY)
                    .map(|i| format!("class T{i} extends T{} {{}}\n", i - 1))
                    .collect::<String>(),
                list("void m#() { new T#.Key(); }", "\n")
            ),
        ),
        (
            "java",
            format!(
                "interface X extends {} {{}}\n{}\nclass B implements X {{\n{}\n}}",
                list("T#", ", "),
                list("interface T# { class Key {} }", "\n"),
                list("void m#() { new Key(); }", "\n")
            ),
        ),
        (
            "java",
            format!("class A {{ void a() {{ {} }} }}", count(DEEP, "A", ".")),
        ),
        (
            "java",
            format!(
                "class A {{ void a() {{ {} }} }}",
                count(DEEP, "x.new B()", "; ")
            ),
        ),
        (
            "java",
            format!(
                "class A {{ void a() {{ {} }} }}",
                count(DEEP, "new A#() {};", " ")
            ),
        ),
        // Lists in a method, each with the next one in it.
        (
            "java",
            format!(
                "class A {{ void a() {{ {} }} }}",
                count(DEEP, "extends<", ", ")
            ),
        ),
        (
            "scala",
            format!(
                "class A {{ def a() = {{ {} }} }}",
                count(DEEP, "with(,)", ", ")
            ),
        ),
        // Many names that each mean a hundred types.
        (
            "java",
            format!(
                "{}\nclass B implements {} {{\n{}\n}}",
                (0..100)
                    .map(|i| format!("interface S{i} {{ {} }}\n", count(300, "class N# {}", " ")))
                    .collect::<String>(),
                count(100, "S#", ", "),
                (0..400)
                    .map(|i| format!("interface X{i} extends {} {{}}\n", count(300, "N#", ", ")))
                    .collect::<String>(),
            ),
        ),
        (
            "java",
            format!(
                "{}\n{}",
                list("import a#.*;", "\n"),
                list("class C# extends B {}", "\n")
            ),
        ),
        ("java", format!("class A {{ {} }}", "a.@B ".repeat(DEEP))),
        (
            "java",
            format!(
                "class A {{ String a = \"{}\", b = \"{}\"; }}",
                count(DEEP, "a.B#", " "),
                count(DEEP, "a.B", "/")
            ),
        ),
        (
            "java",
            format!(
                "{}\nclass B {{\n{}\n}}",
                list("class C# { class Key {} }", "\n"),
                list("void m#() { a(b + \"Key\"); }", "\n")
            ),
        ),
        (
            "scala",
            format!(
                "{}\n{}",
                list("object T# { class Key }", "\n"),
                list("class C# { def m = new Key }", "\n")
            ),
        ),
        (
            "scala",
            format!(
                "{}\nclass Key",
                list("object C# { import a#._; def m = new Key }", "\n")
            ),
        ),
        (
            "kt",
            format!(
                "class A {{ {} }}",
                list("fun f#() = object : B#() { val k = Key() }", "\n")
            ),
        ),
        // One import and what uses it, and one statement that declares many things.
        (
            "py",
            format!(
                "from a import {}\n{}",
                list("f#", ", "),
                list("def g#(): f#()", "\n")
            ),
        ),
        (
            "ts",
            format!(
                "import {{ {} }} from 'a';\n{}",
                list("f#", ", "),
                list("function g#() {{ f#(); }}", "\n")
            ),
        ),
        ("py", format!("{} = 1", count(DEEP, "a#", " = "))),
        (
            "ts",
            format!("const {{ {} }} = a();", count(DEEP, "a#", ", ")),
        ),
        (
            "ts",
            format!(
                "{} {}",
                list("import { a# } from 'a#';", " "),
                list("function f#() { }", " ")
            ),
        ),
        (
            "ts",
            format!(
                "{}\n{}",
                count(DEEP, "import { a# } from 'a#';", "\n"),
                count(DEEP, "function f#() { a#(); }", "\n")
            ),
        ),
        (
            "ts",
            format!(
                "{}\n{}",
                list("import { a } from 'a#';", "\n"),
                list("function f#() { a(); }", "\n")
            ),
        ),
        ("ts", format!("const {} = 1;", count(DEEP, "a# = 1", ", "))),
        ("ts", format!("{} = 1;", count(DEEP, "exports.a#", " = "))),
        ("c", format!("int {};", count(DEEP, "a#", ", "))),
        // Everything on one line.
        (
            "ts",
            format!(
                "{} {}",
                count(DEEP, "function f#() { }", " "),
                count(DEEP, "const a# = f#();", " ")
            ),
        ),
        (
            "py",
            format!("from b import *\n{}", count(DEEP, "a# = f#()", "; ")),
        ),
        (
            "py",
            format!("{}{}", "usefixtures(".repeat(DEEP), ")".repeat(DEEP)),
        ),
        // Set-up code and the tests it runs for.
        (
            "test.js",
            format!(
                "{}\n{}\n{}",
                list("function f#() {}", "\n"),
                list("f#();", "\n"),
                list("it('t#', () => {});", "\n")
            ),
        ),
        (
            "test.js",
            format!(
                "{}\n{}",
                list("import './a#';", "\n"),
                list("it('t#', () => {});", "\n")
            ),
        ),
        (
            "py",
            format!(
                "{}\n{}\n{}",
                list("def f#(): pass", "\n"),
                list("f#()", "\n"),
                list("def test_t#(): pass", "\n")
            ),
        ),
        (
            "py",
            format!(
                "{}\n{}",
                list("from a# import b", "\n"),
                list("def f#(): b", "\n")
            ),
        ),
        // Fixtures, by each way that a test can have one.
        (
            "py",
            format!(
                "{}\n{}",
                list("@fixture(autouse=True)\ndef f#(): pass", "\n"),
                list("def test_t#(): pass", "\n")
            ),
        ),
        (
            "py",
            format!(
                "@usefixtures({})\nclass TestA(B):\n{}\n{}",
                list("'f#'", ", "),
                list("  def test_t#(self): pass", "\n"),
                list("@fixture\ndef f#(): pass", "\n")
            ),
        ),
        (
            "py",
            format!(
                "{}\n{}",
                list("class C#:\n  @fixture\n  def f(self): pass", "\n"),
                list("def test_t#(f): pass", "\n")
            ),
        ),
        // In Go what runs for a test is in the package, in a suite or in what that has in it.
        (
            "_test.go",
            format!(
                "package a\n{}\n{}\n{}",
                list("func f#() {}", "\n"),
                list("var _ = Describe(f#)", "\n"),
                list("func TestT#(t *testing.T) {}", "\n")
            ),
        ),
        (
            "_test.go",
            format!(
                "package a\n{}\ntype S struct {{ {} }}\n{}",
                list("type B# struct{}\nfunc (b B#) TestA() {}", "\n"),
                list("B#", "; "),
                list("func TestT#(t *testing.T) { Run(t, new(S)) }", "\n")
            ),
        ),
        (
            "_test.go",
            format!(
                "package a\nfunc (b B0) TestA() {{}}\ntype B0 struct {{}}\n{}\n{}",
                (1..MANY)
                    .map(|i| format!(
                        "type B{i} struct {{ B{} }}\nfunc (b B{i}) TestA() {{}}\n",
                        i - 1
                    ))
                    .collect::<String>(),
                list("func TestT#(t *testing.T) { Run(t, new(B#)) }", "\n")
            ),
        ),
        (
            "go",
            format!(
                "package a\nimport (\n{}\n)\n{}",
                list("\t. \"a/b#\"", "\n"),
                list("func f#() { g#() }", "\n")
            ),
        ),
        // A long name that others refer to without writing it.
        (
            "go",
            format!(
                "package a\nconst (\n\t{long} = iota\n{}\n)",
                list("\ta#", "\n")
            ),
        ),
        (
            "go",
            format!("package a\nvar {long}, {} = f()", list("a#", ", ")),
        ),
        (
            "go",
            format!(
                "package a\nfunc f({} {long}) {{\n{}\n}}",
                list("a#", ", "),
                list("\ta#.b()", "\n")
            ),
        ),
        // One name that is another value in every block, and what they are made by.
        (
            "go",
            format!(
                "package a\n{}\nfunc b() {{\n{}\n}}",
                list("func f() T# { return nil }", "\n"),
                count(DEEP, "\tif true {\n\t\tx := f()\n\t\tx.m#()\n\t}", "\n")
            ),
        ),
        (
            "go",
            format!(
                "package a\nfunc f() ({}) {{ return }}\nfunc b() {{\n\t{} := f()\n{}\n}}",
                count(DEEP, "T#", ", "),
                count(DEEP, "a#", ", "),
                count(DEEP, "\ta#.b()", "\n")
            ),
        ),
        // Names in Rust: by `use`, by a glob of a glob, by an alias of an alias.
        (
            "rs",
            format!(
                "use {}::{{{}}};\n{}",
                list("a#", "::"),
                list("b#", ", "),
                list("fn f#() { b#(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\n{}",
                list("use a#::*;", "\n"),
                list("fn f#() { b#(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\n{}",
                (0..MANY)
                    .map(|i| format!("mod m{i} {{ pub use super::m{}::*; }}\n", i + 1))
                    .collect::<String>(),
                list("fn f#() { m0::b#(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\n{}",
                (0..MANY)
                    .map(|i| format!("type A{i} = A{};\n", i + 1))
                    .collect::<String>(),
                list("fn f#(a: A0) { a.b(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\nfn f() {{ {} }}",
                list("use a::b#;", "\n"),
                count(DEEP, "a", "::")
            ),
        ),
        (
            "rs",
            format!(
                "use a::{long} as b;\nuse a::{} as c;\n{}",
                format!("{}::", "a".repeat(500)).repeat(15) + "d",
                list("fn f#() { b(); c(); }", "\n")
            ),
        ),
        // One method of many types, by a trait or by itself, and one of many callers.
        (
            "rs",
            format!(
                "{}\n{}",
                list("struct S#; impl S# { fn a(&self) {} }", "\n"),
                list("fn f#(x: X) { x.a(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "struct S;\n{}\n{}",
                list("trait T# { fn a(&self) {} } impl T# for S {}", "\n"),
                list("fn f#(s: S) { s.a(); s.b(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "struct S;\n{}\n{}",
                list("trait T# { fn a(&self) {} } impl<T> T# for T {}", "\n"),
                list("fn f#(s: S) { s.a(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "trait T {{ fn a(&self); }}\n{}\n{}",
                list("struct S#; impl T for S# { fn a(&self) {} }", "\n"),
                list("fn f#(t: &dyn T) { t.a(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "struct S;\n{}\n{}",
                list("impl A# for S { fn a#(&self) {} }", "\n"),
                list("fn f#(s: S) {}", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\n{}",
                list("#[cfg(a#)] fn a() {}", "\n"),
                list("fn f#() { a(); }", "\n")
            ),
        ),
        // What a value is, by many steps, in every block another one.
        (
            "rs",
            format!(
                "{}\nfn f() {{\n{}\n}}",
                list("fn a() -> T# {}", "\n"),
                count(DEEP, "if b { let x = a(); x.m#(); }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "{}\nfn f(s: S0) {{ s{}.a(); }}",
                (0..MANY)
                    .map(|i| format!("struct S{i} {{ n: S{} }}\n", i + 1))
                    .collect::<String>(),
                ".n".repeat(DEEP)
            ),
        ),
        ("rs", format!("fn f() {{ a{}; }}", ".b(|x| x)".repeat(DEEP))),
        (
            "rs",
            format!(
                "fn f({}) {{ let ({}) = g(); {} }}",
                count(DEEP, "a#: T#", ", "),
                count(DEEP, "b#", ", "),
                count(DEEP, "a#.c(); b#.c();", " ")
            ),
        ),
        (
            "rs",
            format!(
                "fn f() {{ match a {{ {} }} }}",
                count(DEEP, "A#(x) | B#(x) => x.a(),", " ")
            ),
        ),
        // All that is written above one thing or in it.
        (
            "rs",
            format!("{} fn f() {{}}", count(DEEP, "#[a#(b = \"c#\")]", " ")),
        ),
        (
            "rs",
            format!(
                "struct S<{}>;\n{}",
                list("T#: A#", ", "),
                list("impl S { fn f#(&self) -> Self { S } }", "\n")
            ),
        ),
        (
            "rs",
            format!(
                "macro_rules! m {{ () => {{ {} }} }}\n{}",
                list("a#();", " "),
                list("fn a#() { m!(); }", "\n")
            ),
        ),
        ("rs", format!("const A: &str = r{}\";", "#".repeat(DEEP))),
        (
            "rs",
            format!(
                "struct S {{ {}: T }}\nfn f(s: S) {{ let x = s.{0}; {} }}",
                "a".repeat(500),
                list("x.b#();", " ")
            ),
        ),
        // What a class inherits.
        (
            "py",
            format!(
                "class A(TestCase):\n{}\n{}",
                list("  def test_t#(self): pass", "\n"),
                list("class B#(A): pass", "\n")
            ),
        ),
        (
            "py",
            format!(
                "class B0(TestCase): pass\n{}",
                (1..MANY)
                    .map(|i| format!(
                        "class B{i}(B{}):\n  def setUp(self): pass\n  def test_a(self): pass\n",
                        i - 1
                    ))
                    .collect::<String>()
            ),
        ),
        (
            "py",
            format!(
                "{}\nclass TestA({}):\n{}",
                list("class B#:\n  def setUp(self): pass", "\n"),
                list("B#", ", "),
                list("  def test_t#(self): pass", "\n")
            ),
        ),
        // What a name in Python stands for.
        (
            "py",
            format!("from {} import {}\n", list("a", "."), list("b#", ", ")),
        ),
        (
            "py",
            format!(
                "def {long}():\n def {long}():\n  def x(): pass\n{}",
                count(MANY * 10, "  x()", "\n"),
                long = "a".repeat(490)
            ),
        ),
        ("py", count(MANY * 10, "def f#(x): x()", "\n")),
        (
            "py",
            format!(
                "{}\n{}\n{}",
                list("from a.deep import a# as b", "\n"),
                list("from a.deep import c# as d#", "\n"),
                list("d#(b, 'a.deep.d#')", "\n")
            ),
        ),
        (
            "ts",
            format!(
                "{}\n{}\n{}",
                list("import { a# as b, default as c# } from './deep'", "\n"),
                list("export { a# as b }", "\n"),
                list("c#(b, './deep')", "\n")
            ),
        ),
    ];
    let look = |(i, (ext, text)): (usize, &(&str, String))| {
        let dot = if ext.starts_with('_') { "" } else { "." };
        let index = in_a_minute(|| {
            let index = indexed(&[(&format!("a/deep{dot}{ext}"), text)]);
            index.tests_reaching(["a"]);
            let other = format!("{text}\n");
            let _ = AstIndex::file_change(&format!("a.{ext}"), Some(&other), Some(text), &[]);
            index
        });
        let index = match index {
            Ok(index) => index,
            Err(took) => return Some(format!("{i} in .{ext} takes {took:?}")),
        };
        let nodes = index.symbol_paths().into_iter();
        let kept: usize = nodes
            .filter_map(|key| index.get_symbol(&key))
            .map(|node| node.dependencies.iter().map(String::len).sum::<usize>())
            .sum();
        let size = text.len();
        (kept > 20_000_000).then(|| format!("{i} in .{ext} keeps {kept} bytes of {size}"))
    };
    let failed: Vec<String> = shapes.iter().enumerate().filter_map(look).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

/// So many packages with so many dependencies are not followed one by one, and then a
/// method of any of them can be meant.
#[test]
fn packages_that_all_need_each_other_come_to_an_end() {
    const PACKAGES: usize = 700;
    let needs: String = (0..PACKAGES).map(|i| format!("p{i} = \"1\"\n")).collect();
    let mut files = Vec::new();
    for i in 0..PACKAGES {
        let toml = format!("[package]\nname = \"p{i}\"\n[dependencies]\n{needs}");
        files.push((format!("p{i}/Cargo.toml"), toml));
        let text = format!(
            "pub struct S; impl S {{ pub fn a{i}(&self) {{}} }}\nfn f(x: X) {{ x.a0(); }}\n"
        );
        files.push((format!("p{i}/src/lib.rs"), text));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let index = in_a_minute(|| indexed(&files)).expect("it takes less than a minute");
    let node = index.get_symbol("p699/src/lib.rs::f").expect("it is there");
    assert!(
        node.dependencies
            .contains(&"p0/src/lib.rs::S::a0".to_string())
    );
}

/// Which of a thousand modules of one name an import means is not known, so each of a thousand
/// files that import it would have an edge to each of them.
#[test]
fn modules_of_one_name_do_not_multiply() {
    const FILES: usize = 1_000;
    let mut files = Vec::new();
    for i in 0..FILES {
        files.push((format!("p{i}/tools.py"), "def run(): pass\n".to_string()));
        let text = "import tools\nfrom tools import run as go\nfrom tools import *\ndef f():\n  go()\n  tools.run()\n  run()\n";
        files.push((format!("q{i}/main{i}.py"), text.to_string()));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let index = in_a_minute(|| indexed(&files)).expect("it takes less than a minute");
    let node = index.get_symbol("q7/main7.py::f").expect("it is there");
    assert!(node.dependencies.contains(&"run".to_string()));
    assert!(node.dependencies.len() < 20, "{}", node.dependencies.len());
}

/// Every name that a file does not say anything about can be in each of the modules that it has
/// everything of.
#[test]
fn imports_of_everything_do_not_multiply() {
    let list = |one: &str| -> String {
        (0..MANY)
            .map(|i| one.replace('#', &i.to_string()))
            .collect()
    };
    let stars = list("from m# import *\n");
    let calls = list("  f#()\n");
    let mut files = vec![("all.py".to_string(), format!("{stars}def f():\n{calls}"))];
    for i in 0..MANY {
        files.push((format!("m{i}.py"), "def f0(): pass\n".to_string()));
    }
    files.push(("other.py".to_string(), "def f7(): pass\n".to_string()));
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let index = in_a_minute(|| indexed(&files)).expect("it takes less than a minute");
    let node = index.get_symbol("all.py::f").expect("it is there");
    // Neither has a key for each of the modules, and what was not looked at can be the one.
    for name in ["f0", "other.py::f7"] {
        assert!(node.dependencies.contains(&name.to_string()), "{name}");
    }
    assert!(node.dependencies.len() < 20, "{}", node.dependencies.len());
}

/// Each of these test files has a helper of its own by one name, and each of them led through all
/// of the program again.
#[test]
fn helpers_of_one_name_do_not_multiply() {
    let steps: String = (0..MANY)
        .map(|i| format!("def step{}(job): return step{i}(job)\n", i + 1))
        .collect();
    let program = format!("def low(): pass\ndef step0(job): return job.run()\n{steps}");
    let mut files = vec![("shop.py".to_string(), program)];
    for i in 0..MANY {
        let text = format!(
            "from shop import low, step{MANY}\ndef run(): return low()\ndef test_t{i}(): run()\ndef test_far{i}(): step{MANY}(1)\n"
        );
        files.push((format!("tests/test_a{i}.py"), text));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let index = indexed(&files);
    let started = Instant::now();
    let found = index.tests_reaching(["shop.py::low"]).len();
    let took = started.elapsed();
    assert_eq!(found, 2 * MANY);
    assert!(took < Duration::from_secs(20), "{took:?}");
}
