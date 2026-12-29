//! Source inside a string literal is not a declaration.
//!
//! Every parser used to match declarations on the raw line, so a fixture written
//! as a string literal put its declarations into the index. On this repository
//! that produced `blast_radius.rs::looks_like_a_pattern`, which is not a
//! function but a line inside a string in a test.
//!
//! The cost was not a larger index. It made the real function ambiguous, so
//! `axiom symbol --path looks_like_a_pattern` refused a real name because a test
//! mentioned it in a fixture. Ambiguity is the right answer to a name that means
//! two things; the defect was that it only meant two things because a string was
//! read as code.
//!
//! A repository whose subject is parsing writes source inside strings
//! constantly, so this is not an edge case here.

use axiom_ast::AstIndex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "axiom-strings-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).expect("write the fixture file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scan(dir: &TempDir) -> AstIndex {
    let index = AstIndex::new();
    index.scan_directory(dir.path()).expect("scan the fixture");
    index
}

/// The exact shape that caused it: a test writing a Rust fixture as a string.
#[test]
fn a_rust_fixture_written_as_a_string_contributes_no_symbols() {
    let dir = TempDir::new("rust");
    dir.write(
        "real.rs",
        "pub fn the_only_real_function() -> bool {\n    true\n}\n",
    );
    dir.write(
        "writes_a_fixture.rs",
        "pub fn writer() {\n\
         \x20   let fixture = \"pub fn ghost_from_a_string() -> bool { true }\";\n\
         \x20   let multi = \"fn first_ghost() {}\nstruct GhostStruct {}\n\";\n\
         \x20   let _ = (fixture, multi);\n\
         }\n",
    );

    let symbols = scan(&dir).symbol_paths();
    let short: Vec<&str> = symbols
        .iter()
        .map(|s| s.rsplit("::").next().unwrap_or(s))
        .collect();

    assert!(
        short.contains(&"the_only_real_function") && short.contains(&"writer"),
        "the real declarations must still be indexed: {symbols:?}"
    );
    for ghost in ["ghost_from_a_string", "first_ghost", "GhostStruct"] {
        assert!(
            !short.contains(&ghost),
            "{ghost} is text inside a string literal, not a declaration: {symbols:?}"
        );
    }
}

/// The consequence, stated as the thing a caller sees.
///
/// A name that means one thing has to resolve. Before the fix a fixture
/// mentioning it made it mean two, and the lookup was refused.
#[test]
fn a_real_name_is_not_made_ambiguous_by_a_fixture_that_mentions_it() {
    let dir = TempDir::new("ambiguity");
    dir.write(
        "engine.rs",
        "pub fn looks_like_a_pattern(query: &str) -> bool {\n\
         \x20   query.contains('*')\n\
         }\n",
    );
    dir.write(
        "engine_test.rs",
        "pub fn fixture() {\n\
         \x20   let src = \"fn looks_like_a_pattern(query: &str) -> bool { true }\";\n\
         \x20   let _ = src;\n\
         }\n",
    );

    let index = scan(&dir);
    let found = index
        .get_symbol("looks_like_a_pattern")
        .expect("one real declaration means the name resolves");
    assert!(
        found.symbol_path.contains("engine.rs"),
        "it must resolve to the real one: {}",
        found.symbol_path
    );
}

/// A declaration that genuinely contains a string keeps it in the stored
/// signature. Stripping decides what a declaration *is*; it must not decide what
/// the declaration *says*.
#[test]
fn a_declaration_containing_a_string_keeps_it_in_the_signature() {
    let dir = TempDir::new("signature");
    dir.write(
        "defaults.py",
        "def greet(name=\"world\"):\n    return name\n",
    );

    let index = scan(&dir);
    let node = index.get_symbol("greet").expect("greet is indexed");
    let signature = node.signature.unwrap_or_default();
    assert!(
        signature.contains("world"),
        "the stored signature is the raw declaration, strings and all: {signature:?}"
    );
}

/// The same rule for every language the indexer reads.
///
/// Each of these files declares exactly one thing and mentions another inside a
/// string literal. Written as one test so that a parser fixed in isolation
/// cannot leave a sibling behind, which is how this defect existed in five
/// places at once.
#[test]
fn no_parser_reads_a_string_literal_as_a_declaration() {
    let dir = TempDir::new("all");
    dir.write(
        "gate.py",
        "def real_python():\n    src = \"def ghost_python(): pass\"\n    return src\n",
    );
    dir.write(
        "gate.ts",
        "function realTypescript(): string {\n\
         \x20 const src = \"function ghostTypescript() { return 1; }\";\n\
         \x20 return src;\n\
         }\n",
    );
    dir.write(
        "gate.go",
        "package main\n\n\
         func RealGo() string {\n\
         \x20   src := \"func GhostGo() bool { return true }\"\n\
         \x20   return src\n\
         }\n",
    );
    dir.write(
        "Gate.java",
        "public class RealJava {\n\
         \x20   public String build() {\n\
         \x20       return \"public class GhostJava { public void ghostMethod() {} }\";\n\
         \x20   }\n\
         }\n",
    );

    let symbols = scan(&dir).symbol_paths();
    let short: Vec<&str> = symbols
        .iter()
        .map(|s| s.rsplit("::").next().unwrap_or(s))
        .collect();

    for real in ["real_python", "realTypescript", "RealGo", "RealJava"] {
        assert!(
            short.contains(&real),
            "{real} is a real declaration and must be indexed: {symbols:?}"
        );
    }
    for ghost in [
        "ghost_python",
        "ghostTypescript",
        "GhostGo",
        "GhostJava",
        "ghostMethod",
    ] {
        assert!(
            !short.contains(&ghost),
            "{ghost} is text inside a string literal, not a declaration: {symbols:?}"
        );
    }
}

/// One quote read as the wrong thing turns the rest of the file inside out:
/// what follows is taken for a string and nothing declared in it is indexed.
/// Each of these is ordinary source with such a quote in its first function.
#[test]
fn a_quote_that_opens_nothing_does_not_hide_the_rest_of_the_file() {
    let two_more = "function two() {\n  return 2;\n}\nfunction three() {\n  return 3;\n}\n";
    let rust = "\npub fn two() {}\n\npub fn three() {}\n";
    let go = "\nfunc two() {\n}\n\nfunc three() {\n}\n";
    let jvm = "    int two() {\n        return 2;\n    }\n    int three() {\n        return 3;\n    }\n}\n";
    let kotlin = "fun two() = 2\nfun three() = 3\n";
    let c = "int two() {\n    return 2;\n}\nint three() {\n    return 3;\n}\n";
    let script = |body: &str| format!("function one(s) {{\n  return {body};\n}}\n{two_more}");
    let cases = [
        ("regex.js", script("s.replace(/\"/g, '')")),
        ("class.js", script("s.split(/[/\"]/)")),
        ("template.ts", script("`a \" b`")),
        ("nested.ts", script("`a ${s ? `\" ${s}` : \"}\"} \" b`")),
        ("url.ts", script("`http://x/${s}`")),
        ("text.jsx", script("<p>5\" tall, don't</p>")),
        ("tick.jsx", script("<p>one ` tick</p>")),
        ("header.js", script("s;\n  if (s) /[`]/.test(s)")),
        ("block.js", script("s;\n  if (s) {}\n  /[`]/.test(s)")),
        ("editing.ts", script("`never closed")),
        ("raw.rs", format!("pub fn one() -> &'static str {{\n    r#\"a \" b\"#\n}}\n{rust}")),
        ("path.rs", format!("pub fn one() -> &'static str {{\n    r\"C:\\\"\n}}\n{rust}")),
        ("nested.rs", format!("/* a /* b */ \" */\npub fn one() {{}}\n{rust}")),
        ("raw.go", format!("package p\n\nfunc one() string {{\n\treturn `a \" b`\n}}\n{go}")),
        ("path.go", format!("package p\n\nfunc one() string {{\n\treturn `C:\\`\n}}\n{go}")),
        ("Block.java", format!("class Block {{\n    String one() {{\n        return \"\"\"\n            a \" b\n            \"\"\";\n    }}\n{jvm}")),
        ("Raw.kt", format!("fun one() = \"\"\"a \" b\\\"\"\"\n{kotlin}")),
        ("Map.kt", format!("fun one() = \"${{m[\"k\"]}}\"\n{kotlin}")),
        ("raw.cpp", format!("const char* one() {{\n    return R\"x(a \" b)x\";\n}}\n{c}")),
        ("size.py", "def one():\n    # a 5\" disk, isn't it\n    return 1\n\ndef two():\n    return 2\n\ndef three():\n    return 3\n".to_string()),
    ];
    for (name, source) in cases {
        let dir = TempDir::new("quote");
        dir.write(name, &source);
        let symbols = scan(&dir).symbol_paths();
        for declared in ["one", "two", "three"] {
            assert!(
                symbols
                    .iter()
                    .any(|s| s.rsplit("::").next() == Some(declared)),
                "{declared} is missing from {name}: {symbols:?}\n{source}"
            );
        }
    }
}

/// The blocks a Java method sits in were counted on the raw line, so a brace in
/// a string closed its class.
#[test]
fn a_brace_in_a_java_string_closes_nothing() {
    let dir = TempDir::new("brace");
    dir.write(
        "Gate.java",
        "public class Gate {\n    public class Inner {\n        public String close() {\n            return \"}}\";\n        }\n        public String after() {\n            return \"\";\n        }\n    }\n}\n",
    );
    let symbols = scan(&dir).symbol_paths();
    assert!(
        symbols.contains(&"Gate.Inner::after".to_string()),
        "{symbols:?}"
    );
}

/// What a comment is depends on the language, and what is code inside a string
/// does too. A call read out of the one is an edge that is not there; a call
/// lost with the other is a test that is never selected.
#[test]
fn a_call_is_read_where_the_language_runs_it() {
    let calls = |name: &str, source: &str| -> bool {
        let dir = TempDir::new("calls");
        dir.write(name, source);
        let index = scan(&dir);
        let caller = index.get_symbol("caller").expect("caller is indexed");
        let is_it = |d: &String| d.rsplit("::").next() == Some("helper");
        caller.dependencies.iter().any(is_it)
    };
    let python =
        |line: &str| format!("def helper():\n    return 2\n\ndef caller(x):\n    {line}\n");
    for line in [
        "return x // helper()",
        "return f\"{helper()}\"",
        "return f\"{x:#x}\" + helper()",
        "return f\"{x:>{helper()}}\"",
        "return f\"{x[1:2]}{helper()}\"",
        "return f'''\n{helper()}\n'''",
    ] {
        assert!(calls("a.py", &python(line)), "{line}");
    }
    for line in [
        "pass  # unlike helper()",
        "return \"{helper()}\"",
        "return f\"{{helper()}}\"",
    ] {
        assert!(!calls("a.py", &python(line)), "{line}");
    }

    let script = |line: &str| {
        format!("function helper() {{\n  return 2;\n}}\nfunction caller(x) {{\n  {line}\n}}\n")
    };
    for line in [
        "return `${helper()}`;",
        "return x / helper() / 2;",
        "return (x) / helper() / 2;",
    ] {
        assert!(calls("a.ts", &script(line)), "{line}");
    }
    for line in ["return `helper()`;", "return /helper()/.test(x);"] {
        assert!(!calls("a.ts", &script(line)), "{line}");
    }
}

/// Python was the one parser that still matched the raw line, so a docstring
/// showing an example declared it, and text at the margin ended the body.
#[test]
fn a_python_docstring_is_not_code() {
    let source = |last: &str| {
        format!(
            "class Gate:\n    def opens(self):\n        \"\"\"Use it.\n\ndef ghost():\n    pass\n        \"\"\"\n        return {last}\n\n    def closes(self):\n        return 2\n"
        )
    };
    let dir = TempDir::new("docstring");
    dir.write("gate.py", &source("1"));
    let before = scan(&dir);
    let mut symbols = before.symbol_paths();
    symbols.sort();
    assert_eq!(
        symbols,
        [
            "gate.py::Gate",
            "gate.py::Gate::closes",
            "gate.py::Gate::opens"
        ]
    );

    dir.write("gate.py", &source("3"));
    let hash = |index: &AstIndex| index.get_symbol("opens").expect("opens").hash;
    assert_ne!(
        hash(&before),
        hash(&scan(&dir)),
        "the line after the docstring is part of the body"
    );
}

/// A backslash takes the end of its line along, and on Windows that is two characters.
/// The string then ended after the first, and its closing quote opened another.
#[test]
fn a_string_continued_over_a_line_end_is_one_in_a_windows_file_too() {
    for (ext, continued) in [
        (
            "py",
            "def a():\n    return 'it \\\n\"\"\"'\n\ndef b():\n    \"\"\"Doc.\"\"\"\n",
        ),
        (
            "ts",
            "function a() {\n  return 'it \\\n`'\n}\nfunction b() {\n  return `x`;\n}\n",
        ),
        (
            "c",
            "char *a(void) {\n  return \"it \\\n} {\";\n}\nchar *b(void) {\n  return \"\";\n}\n",
        ),
    ] {
        for text in [continued.to_string(), continued.replace('\n', "\r\n")] {
            let dir = TempDir::new("continued");
            dir.write(&format!("a.{ext}"), &text);
            let index = scan(&dir);
            for name in ["a", "b"] {
                let key = format!("a.{ext}::{name}");
                assert!(index.symbol_paths().contains(&key), "{key} in {text:?}");
            }
        }
    }
}

/// A name can have any letter in it. One was cut in the middle of a character, and that
/// ended the scan.
#[test]
fn a_call_by_a_name_of_other_letters_is_found() {
    for (file, text) in [
        (
            "a.py",
            "def な(): pass\ndef größe(): pass\ndef use():\n    な()\n    größe()\n",
        ),
        (
            "a.js",
            "function な() {}\nfunction größe() {}\nfunction use() {\n  な();\n  größe();\n}\n",
        ),
        (
            "a.go",
            "package a\nfunc な() {}\nfunc größe() {}\nfunc use() {\n\tな()\n\tgröße()\n}\n",
        ),
        (
            "a.rs",
            "fn な() {}\nfn größe() {}\nfn using() {\n    な();\n    größe();\n}\n",
        ),
        (
            "a.c",
            "void な(void) {}\nvoid größe(void) {}\nvoid use(void) {\n  な();\n  größe();\n}\n",
        ),
        (
            "A.java",
            "class A {\n  void な() {}\n  void größe() {}\n  void use() {\n    な();\n    größe();\n  }\n}\n",
        ),
    ] {
        let dir = TempDir::new("letters");
        dir.write(file, text);
        let index = AstIndex::new();
        index.scan_directory(dir.path()).expect("scan");
        for name in ["な", "größe"] {
            assert!(
                index.get_symbol(name).is_some(),
                "{file} declares {name}: {:?}",
                index.symbol_paths()
            );
        }
    }
}
