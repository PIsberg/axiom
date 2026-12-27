//! What a Rust test depends on.
//!
//! Which declaration a name means is said by the modules and the `use` lines of the
//! file it is in. Going by the name alone led from every `Vec::new()` to each `new` in
//! the tree, and nothing led through a constant or into a program that a test starts.

mod common;

use common::{indexed, selected};

const PACKAGE: (&str, &str) = (
    "gate/Cargo.toml",
    "[package]\nname = \"my-gate\"\nversion = \"0.1.0\"\n\n[dependencies]\nregex = \"1\"\n",
);

const LIB: &str = "
mod latch;
pub mod door;
pub use latch::Latch;

pub struct Gate { latch: Latch, doors: Vec<door::Door> }

pub const DEPTH: usize = step(1);
static STEPS: &[fn(usize) -> usize] = &[step, deeper];

fn step(x: usize) -> usize { x }
fn deeper(x: usize) -> usize { x + 1 }
fn unused() {}

impl Gate {
    pub fn new() -> Self { Self { latch: Latch::new(), doors: Vec::new() } }
    pub fn open(&self) -> bool { self.latch.lift() }
    pub fn run(&self) { for step in STEPS { step(1); } }
    pub fn try_new() -> Result<Self, String> { Ok(Self::new()) }
    pub fn first(&self) -> Option<&door::Door> { self.doors.first() }
}

impl std::fmt::Display for Gate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) }
}

pub trait Rings { fn ring(&self) { chime(); } fn name(&self) -> String; }
fn chime() {}
impl Rings for Gate { fn name(&self) -> String { String::new() } }
impl Rings for str { fn name(&self) -> String { quiet() } }
fn quiet() -> String { String::new() }

#[macro_export]
macro_rules! gate { () => { $crate::Gate::new() }; }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside() { assert_eq!(step(DEPTH), 1); }
}
";

const LATCH: &str = "
use super::unused as spare;

#[derive(Default)]
pub struct Latch;

impl Latch {
    pub fn new() -> Self { Latch }
    pub fn lift(&self) -> bool { true }
    pub fn run(&self) { spare(); }
}
";

const DOOR: &str = "
pub struct Door { pub width: u8 }
impl Door {
    pub fn new() -> Self { Door { width: standard::width() } }
    pub fn run(&self) {}
}
pub fn open() {}
mod standard { pub fn width() -> u8 { super::open(); 1 } }
";

const MAIN: &str = "
use my_gate::Gate;

fn main() { start(); }
fn start() { Gate::new().run(); }
";

/// Which of these the test with this body selects at depth 1, of a test outside the crate.
fn reached(uses: &str, body: &str, symbols: &[&str]) -> Vec<String> {
    let test = format!("{uses}\n\n#[test]\nfn outside() {{\n{body}\n}}\n");
    let index = indexed(&[
        PACKAGE,
        ("gate/src/lib.rs", LIB),
        ("gate/src/latch.rs", LATCH),
        ("gate/src/door.rs", DOOR),
        ("gate/src/main.rs", MAIN),
        ("gate/tests/outside.rs", &test),
        (
            "gate/tests/common/mod.rs",
            "pub fn helper() {}\npub struct Tree;\nimpl Tree { pub fn new() -> Self { Tree } }\n",
        ),
        (
            "other/src/lib.rs",
            "pub fn step() {}\npub fn helper() {}\npub struct Gate;\nimpl Gate { pub fn new() {} }\n",
        ),
        (
            "other/tests/outside.rs",
            "struct Tree;\nimpl Tree { fn new() {} }\n",
        ),
    ]);
    let is_reached = |symbol: &&&str| {
        let file = ["gate/src/", "gate/tests/", "other/"]
            .iter()
            .find_map(|at| {
                let key = format!("{at}{symbol}");
                index.symbol_paths().contains(&key).then_some(key)
            });
        let key = file.unwrap_or_else(|| panic!("{symbol}: {:?}", index.symbol_paths()));
        let tests = selected(&index, &key, 1);
        tests.contains(&"gate/tests/outside.rs::outside".to_string())
    };
    let found = symbols.iter().filter(is_reached);
    found.map(|symbol| symbol.to_string()).collect()
}

const NEWS: &[&str] = &[
    "lib.rs::Gate::new",
    "latch.rs::Latch::new",
    "door.rs::Door::new",
    "common/mod.rs::Tree::new",
    "src/lib.rs::Gate::new",
    "tests/outside.rs::Tree::new",
];
const RUNS: &[&str] = &[
    "lib.rs::Gate::run",
    "latch.rs::Latch::run",
    "door.rs::Door::run",
];

/// `X::new()` is the one of `X`, and `X` what the file says it is.
#[test]
fn a_path_leads_to_what_the_modules_and_the_uses_say() {
    for (uses, body, expected) in [
        (
            "use my_gate::Gate;",
            "Gate::new();",
            &["lib.rs::Gate::new"][..],
        ),
        (
            "use my_gate::Gate as G;",
            "G::new();",
            &["lib.rs::Gate::new"],
        ),
        (
            "use my_gate::*;",
            "Latch::new();",
            &["latch.rs::Latch::new"],
        ),
        (
            "use my_gate::{door::{self, Door as D}, Latch};",
            "D::new(); Latch::new();",
            &["latch.rs::Latch::new", "door.rs::Door::new"],
        ),
        ("", "my_gate::door::Door::new();", &["door.rs::Door::new"]),
        (
            "use my_gate::door;",
            "door::Door::new();",
            &["door.rs::Door::new"],
        ),
        (
            "mod common;\nuse common::Tree;",
            "Tree::new();",
            &["common/mod.rs::Tree::new"],
        ),
        (
            "",
            "Vec::<u8>::new(); String::new(); regex::Regex::new();",
            &[],
        ),
        ("use regex::Regex;", "Regex::new();", &[]),
        (
            "",
            "use my_gate::Gate; Gate::new();",
            &["lib.rs::Gate::new"],
        ),
        ("", "[1].map(my_gate::Gate::new);", &["lib.rs::Gate::new"]),
    ] {
        assert_eq!(reached(uses, body, NEWS), expected, "{uses} {body}");
    }
}

/// A method is looked for in the type of what it is called on, as far as that is said.
#[test]
fn a_method_is_the_one_of_the_type_its_value_has() {
    let (gate, latch, door) = (&RUNS[..1], &RUNS[1..2], &RUNS[2..]);
    let uses = "use my_gate::{door::Door, Gate, Latch, Rings};";
    for (body, expected) in [
        ("Gate::new().run();", gate),
        ("let x = Gate::new(); x.run();", gate),
        ("let x = Gate::new(); { let x = Latch; x.run(); }", latch),
        ("let x = Gate::new(); { let x = Latch; } x.run();", gate),
        ("let x = Gate::try_new().unwrap(); x.run();", gate),
        ("let x = Gate::try_new()?; x.run();", gate),
        ("let x: &Latch = y(); x.run();", latch),
        ("let mut x = Door { width: 1 }; x.run();", door),
        ("let x = Box::new(Gate::new()); x.run();", gate),
        ("let x = Gate::new(); let y = &x.latch; y.run();", latch),
        ("if let Some(x) = Gate::new().first() { x.run(); }", door),
        (
            "let Ok(x) = Gate::try_new() else { return }; x.run();",
            gate,
        ),
        ("for x in &Gate::new().doors { x.run(); }", door),
        ("let f = |x: &Door| { x.run(); };", door),
        ("let f = |x: &Door| x.run();", door),
        ("let x = Gate::new(); f(|x: Door| 1, x.run());", gate),
        ("let x = String::new(); x.run();", &[]),
        ("let x = vec![1]; x.run();", &[]),
        // What does not say it can be any of them.
        ("let x = make(); x.run();", RUNS),
        ("let x = Gate::new(); for x in all() { x.run(); }", RUNS),
        (
            "let x = Gate::new(); match y { Some(x) => x.run(), _ => {} }",
            RUNS,
        ),
        (
            "let x = Gate::new(); match y { Some(x) if x.run() => {} _ => {} }",
            RUNS,
        ),
        (
            "let x = Gate::new(); if let Some(x) = all() { x.run(); }",
            RUNS,
        ),
        ("let x = Gate::new(); f(|x| x.run());", RUNS),
        ("let x = Gate::new(); let (x, y) = all(); x.run();", RUNS),
        // And what follows those is the one from before.
        (
            "let x = Gate::new(); match y { Some(x) => {} _ => x.run(), }",
            gate,
        ),
        (
            "let x = Gate::new(); match y { Kind { x, .. } => {} _ => {} } x.run();",
            gate,
        ),
        (
            "let x = Gate::new(); if let Some(x) = all() {} else { x.run(); }",
            gate,
        ),
        ("let x = Gate::new(); for x in all() {} x.run();", gate),
        ("let x = Gate::new(); f(|x| 1); x.run();", gate),
        ("let x = Gate::new(); let y = [0; 3]; x.run();", gate),
    ] {
        assert_eq!(reached(uses, body, RUNS), expected, "{body}");
    }
}

/// A trait can be implemented for a type of somebody else.
#[test]
fn a_trait_of_the_tree_is_reached_by_what_has_it() {
    let names = &[
        "lib.rs::Gate::name",
        "lib.rs::str::name",
        "lib.rs::Rings::ring",
    ];
    let uses = "use my_gate::{Gate, Rings};";
    for (body, expected) in [
        ("Gate::new().name();", &names[..1]),
        ("Gate::new().ring();", &names[2..]),
        ("Gate::ring(&x);", &names[2..]),
        ("let x: &str = y; x.name();", &names[1..2]),
        ("let x: &dyn Rings = y; x.name();", &names[..2]),
        ("fn f<T: Rings>(x: T) { x.name(); } f(1);", &[]),
    ] {
        assert_eq!(reached(uses, body, names), expected, "{body}");
    }
}

/// The parsers of this very crate are called through a table.
#[test]
fn a_function_in_a_constant_is_reached_through_it() {
    let index = indexed(&[
        PACKAGE,
        ("gate/src/lib.rs", LIB),
        (
            "gate/tests/a.rs",
            "
use my_gate::{Gate, DEPTH};
#[test]
fn runs() { Gate::new().run(); }
#[test]
fn reads() { println!(\"{DEPTH}\"); }
",
        ),
    ]);
    let tests =
        |symbol: &str, depth: usize| selected(&index, &format!("gate/src/lib.rs::{symbol}"), depth);
    assert_eq!(tests("STEPS", 2), ["gate/tests/a.rs::runs"]);
    assert_eq!(tests("deeper", 3), ["gate/tests/a.rs::runs"]);
    assert_eq!(
        tests("DEPTH", 1),
        ["gate/src/lib.rs::tests::inside", "gate/tests/a.rs::reads"]
    );
    assert_eq!(tests("step", 1), ["gate/src/lib.rs::tests::inside"]);
    assert!(tests("unused", 5).is_empty());
}

/// Nobody writes `fmt`, and whoever has a gate can print it.
#[test]
fn what_others_call_belongs_to_its_type() {
    let uses = "use my_gate::Gate;";
    let fmt = &["lib.rs::Gate::fmt"][..];
    assert!(reached(uses, "let x: Gate = y();", fmt).is_empty());
    let test = format!("{uses}\n#[test]\nfn a() {{ let x: Gate = y(); }}\n");
    let index = indexed(&[
        PACKAGE,
        ("gate/src/lib.rs", LIB),
        ("gate/tests/a.rs", &test),
    ]);
    assert_eq!(
        selected(&index, "gate/src/lib.rs::Gate::fmt", 2),
        ["gate/tests/a.rs::a"]
    );
}

/// A test that starts the program runs its `main`.
#[test]
fn a_test_that_starts_the_program_depends_on_it() {
    let all = ["main.rs::main", "bin/tool.rs::main"];
    for (toml, start, expected) in [
        ("", "env!(\"CARGO_BIN_EXE_my-gate\")", &all[..1]),
        ("", "env!(\"CARGO_BIN_EXE_tool\")", &all[1..]),
        ("", "Command::cargo_bin(\"tool\")", &all[1..]),
        (
            "[[bin]]\nname = \"gate\"\npath = \"src/main.rs\"\n",
            "env!(\"CARGO_BIN_EXE_gate\")",
            &all[..1],
        ),
    ] {
        let toml = format!("{}\n{toml}", PACKAGE.1);
        let test = format!("#[test]\nfn a() {{ Command::new({start}); }}\n");
        let index = indexed(&[
            ("gate/Cargo.toml", &toml),
            ("gate/src/lib.rs", LIB),
            ("gate/src/main.rs", MAIN),
            ("gate/src/bin/tool.rs", "fn main() {}\n"),
            ("other/src/main.rs", "fn main() {}\n"),
            ("gate/tests/a.rs", &test),
        ]);
        let found: Vec<&str> = all
            .into_iter()
            .filter(|main| !selected(&index, &format!("gate/src/{main}"), 1).is_empty())
            .collect();
        assert_eq!(found, expected, "{start}");
        assert!(selected(&index, "other/src/main.rs::main", 1).is_empty());
    }
}

/// `gate!()` is what it is made into, where it was written.
#[test]
fn a_macro_depends_on_what_it_writes() {
    let index = indexed(&[
        PACKAGE,
        ("gate/src/lib.rs", LIB),
        (
            "gate/tests/a.rs",
            "#[test]\nfn a() { my_gate::gate!(); }\n#[test]\nfn b() { println!(); }\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "gate/src/lib.rs::gate", 1),
        ["gate/tests/a.rs::a"]
    );
    assert_eq!(
        selected(&index, "gate/src/lib.rs::Gate::new", 2),
        ["gate/tests/a.rs::a"]
    );
}

/// `#[serde(with = "...")]` and the like name a function.
#[test]
fn an_attribute_can_name_a_function() {
    let index = indexed(&[(
        "src/lib.rs",
        "
fn sorted() {}
fn parse() {}
#[derive(Serialize)]
struct Saved {
    #[serde(serialize_with = \"sorted\")]
    all: u8,
    #[arg(value_parser = parse)]
    one: u8,
}
#[test]
fn a() { let x: Saved = y; }
",
    )]);
    for name in ["sorted", "parse"] {
        assert_eq!(selected(&index, name, 2), ["src/lib.rs::a"], "{name}");
    }
}

/// Without modules to say it, a name that is nowhere else is the one there is.
#[test]
fn a_name_that_nothing_explains_is_not_dropped() {
    let index = indexed(&[
        (
            "parse.rs",
            "pub fn parse_header() {}\npub struct Header;\nimpl Header { pub fn read() {} }\npub type Result = u8;\n",
        ),
        (
            "suite.rs",
            "#[test]\nfn a() -> Result<()> { parse_header(); Header::read(); }\n",
        ),
    ]);
    for name in ["parse_header", "Header", "Header::read"] {
        let key = format!("parse.rs::{name}");
        assert_eq!(selected(&index, &key, 1), ["suite.rs::a"], "{name}");
    }
    // This one is Rust's own.
    assert!(selected(&index, "parse.rs::Result", 1).is_empty());
}

/// What a value is that nothing explains is one of what can be called there: something
/// that takes `self`, that is not private to a module elsewhere, and that is in a crate
/// this one can use.
#[test]
fn a_method_is_one_that_can_be_called_there() {
    let library = "
pub mod a;
mod b;
pub struct Whole;
impl Whole {
    pub fn all(&self) {}
    pub(crate) fn crate_only(&mut self) {}
    fn hidden(self: Box<Self>) {}
    pub fn no_self(x: &str) {}
    fn unused(x: u8, self_: u8) {}
}
fn beside(x: X) { x.all(); x.crate_only(); x.hidden(); x.no_self(); x.unused(); x.inner(); x.apart(); x.of_test(); }
";
    let a = "
struct Inner;
impl Inner { fn inner(&'a self) {} }
fn above(x: X) { x.all(); x.crate_only(); x.hidden(); x.inner(); }
";
    let b = "fn sibling(x: X) { x.hidden(); x.inner(); }\n";
    let calls = "x.all(); x.crate_only(); x.hidden(); x.no_self(); x.inner(); x.apart(); x.of_test(); x.ring();";
    let outside = format!(
        "struct Mine;\nimpl Mine {{ pub fn of_test(&self) {{}} }}\nfn test(x: X) {{ {calls} }}\n"
    );
    let index = indexed(&[
        (
            "gate/Cargo.toml",
            "[package]\nname = \"my-gate\"\n\n[lib]\nname = \"gates\"\n",
        ),
        ("gate/src/lib.rs", library),
        ("gate/src/a.rs", a),
        ("gate/src/b.rs", b),
        ("gate/tests/outside.rs", &outside),
        (
            "gate/tests/another.rs",
            &format!("fn test(x: X) {{ {calls} }}\n"),
        ),
        (
            "gate/src/lost.rs",
            &format!("fn test(x: X) {{ {calls} }}\n"),
        ),
        ("apart/Cargo.toml", "[package]\nname = \"apart\"\n"),
        (
            "apart/src/lib.rs",
            &format!(
                "
pub struct Apart;
impl Apart {{ pub fn apart(&self) {{}} }}
trait Rings {{ fn ring(&self) {{}} }}
fn test(x: X) {{ {calls} }}
"
            ),
        ),
        (
            "user/Cargo.toml",
            "[package]\nname = \"user\"\n\n[dependencies]\nmiddle.workspace = true\n",
        ),
        (
            "user/src/main.rs",
            &format!("fn main(x: X) {{ {calls} }}\n"),
        ),
        (
            "middle/Cargo.toml",
            "[package]\nname = \"real-middle\"\n[dependencies.my-gate]\npath = \"../gate\"\n",
        ),
        ("middle/src/lib.rs", "pub fn nothing() {}\n"),
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"middle\"]\n[workspace.dependencies]\nmiddle = { package = \"real-middle\", path = \"middle\" }\n",
        ),
    ]);
    let methods = [
        "Whole::all",
        "Whole::crate_only",
        "Whole::hidden",
        "Whole::no_self",
        "Whole::unused",
        "Inner::inner",
        "Mine::of_test",
        "Apart::apart",
        "Rings::ring",
    ];
    for (caller, expected) in [
        ("gate/src/lib.rs::beside", &methods[..3]),
        (
            "gate/src/a.rs::above",
            &[
                "Whole::all",
                "Whole::crate_only",
                "Whole::hidden",
                "Inner::inner",
            ],
        ),
        ("gate/src/b.rs::sibling", &methods[2..3]),
        (
            "gate/tests/outside.rs::test",
            &["Whole::all", "Mine::of_test", "Rings::ring"],
        ),
        (
            "gate/tests/another.rs::test",
            &["Whole::all", "Rings::ring"],
        ),
        ("apart/src/lib.rs::test", &["Apart::apart", "Rings::ring"]),
        // What it needs needs that one.
        ("user/src/main.rs::main", &["Whole::all", "Rings::ring"]),
        // Nothing says what this one is a part of, so it can be a part of any.
        (
            "gate/src/lost.rs::test",
            &[
                "Whole::all",
                "Whole::crate_only",
                "Whole::hidden",
                "Inner::inner",
                "Mine::of_test",
                "Apart::apart",
                "Rings::ring",
            ],
        ),
    ] {
        let node = index
            .get_symbol(caller)
            .unwrap_or_else(|| panic!("{caller}"));
        let is_used = |method: &&str| {
            node.dependencies
                .iter()
                .any(|to| to.ends_with(&format!("::{method}")))
        };
        let found: Vec<&str> = methods.into_iter().filter(is_used).collect();
        assert_eq!(found, expected, "{caller}: {:?}", node.dependencies);
    }
}

/// A part of a `Value` is no type of this tree, whatever is asked of it.
#[test]
fn what_is_in_a_value_of_somebody_else_is_not_ours() {
    let index = indexed(&[
        PACKAGE,
        (
            "gate/src/lib.rs",
            "
use serde_json::Value;
pub struct Kind;
impl Kind { pub fn as_str(&self) {} }
fn call() -> Value { todo() }
fn theirs() { let x = call(); x[\"a\"][\"b\"].as_str(); x[\"a\"].get(\"b\").unwrap().as_str(); }
fn ours(x: X) { x[\"a\"].as_str(); }
",
        ),
    ]);
    let depends = |of: &str| {
        let node = index.get_symbol(&format!("gate/src/lib.rs::{of}")).unwrap();
        node.dependencies
            .contains(&"gate/src/lib.rs::Kind::as_str".to_string())
    };
    assert!(!depends("theirs"));
    assert!(depends("ours"));
}

/// `5.seconds()` is not Rust's own, and `1.max(2)` is.
#[test]
fn a_number_has_what_a_trait_gives_it() {
    let index = indexed(&[(
        "src/lib.rs",
        "
trait Units { fn seconds(self); fn minutes(self); }
impl Units for u64 { fn seconds(self) {} fn minutes(self) {} }
impl Units for f64 { fn seconds(self) {} fn minutes(self) {} }
struct Most;
impl Most { fn max(&self, x: u8) {} }
fn whole() { 5.seconds(); 1.max(2); }
fn part() { 1.5.minutes(); }
",
    )]);
    let depends = |of: &str| {
        let node = index.get_symbol(&format!("src/lib.rs::{of}"));
        node.expect("it is there").dependencies
    };
    let both = |name: &str| ["f64", "u64"].map(|of| format!("src/lib.rs::{of}::{name}"));
    assert_eq!(depends("whole"), both("seconds"));
    assert_eq!(depends("part"), both("minutes"));
}
