//! What a Go test depends on.
//!
//! Every name in a Go file says what it means: one that stands alone is the package's
//! own, and one behind an import is that package's. Going by the name alone led from
//! `t.Run` in every test to each method called `Run`, and from `fmt.Errorf` to every
//! `Errorf` in the tree.

mod common;

use common::{Tree, indexed, kind, selected};

const MODULE: (&str, &str) = ("go.mod", "module example.com/shop\n\ngo 1.24\n");

/// As `go test` runs them. An example without its output is only compiled.
#[test]
fn a_test_is_what_go_test_runs() {
    let text = "package gate

import \"testing\"

func TestOpen(t *testing.T) {}
func Test(t *testing.T) {}
func Test_close(t *testing.T) {}
func Testimony(t *testing.T) {}
func TestHelper(t *testing.T, deep bool) {}
func TestMain(m *testing.M) { m.Run() }
func BenchmarkOpen(b *testing.B) {}
func FuzzOpen(f *testing.F) {}
func ExampleGate() {
\tprintln(1)
\t// Output: 1
}
func ExampleQuiet() {
\tprintln(1)
}
func helper(t *testing.T) {}
";
    let index = indexed(&[
        MODULE,
        ("gate_test.go", text),
        ("gate.go", text),
        ("testdata/gate_test.go", text),
    ]);
    let keys = index.symbol_paths().into_iter();
    let tests: Vec<String> = keys
        .filter(|key| kind(&index, key).as_deref() == Some("test"))
        .collect();
    let expected = [
        "BenchmarkOpen",
        "ExampleGate",
        "FuzzOpen",
        "Test",
        "TestOpen",
        "Test_close",
    ];
    assert_eq!(tests, expected.map(|name| format!("gate_test.go::{name}")));
}

/// Everything at the top of a file, also what is declared in one bracket.
#[test]
fn all_that_a_file_declares_is_there() {
    let text = "package gate

import (
\t\"fmt\"
\tother \"example.com/shop/other\"
)

type (
\tGate struct {
\t\topen bool
\t}
\tNames []string
)

const Deep = 5
const (
\tFirst = iota
\tSecond
\t_
\tThird, Fourth = 1 +
\t\t2, 3
)

var limit, extra = 1, 2
var (
\ttable = map[string]func() bool{
\t\t\"open\": func() bool {
\t\t\tvar inner = 1
\t\t\treturn inner == 1
\t\t},
\t}
\t_ fmt.Stringer = (*Gate)(nil)
)

func (g *Gate) Open() interface{ Close() } {
\ttype local struct{}
\tconst nested = 1
\treturn nil
}

func (Gate) String() string { return `func fake() {}` }

func assembly(x int) int

func New[T any](
\tof T,
) (g *Gate, err error) {
\treturn
}

func last() {}
";
    let index = indexed(&[("a/gate.go", text)]);
    let names: Vec<(String, String)> = index
        .symbol_paths()
        .into_iter()
        .map(|key| {
            let kind = kind(&index, &key).unwrap();
            (key.replace("a/gate.go::", ""), kind)
        })
        .collect();
    let names: Vec<(&str, &str)> = names
        .iter()
        .map(|(n, k)| (n.as_str(), k.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("Deep", "const"),
            ("First", "const"),
            ("Fourth", "const"),
            ("Gate", "struct"),
            ("Gate::Open", "method"),
            ("Gate::String", "method"),
            ("Names", "type"),
            ("New", "function"),
            ("Second", "const"),
            ("Third", "const"),
            ("assembly", "function"),
            ("extra", "variable"),
            ("last", "function"),
            ("limit", "variable"),
            ("table", "variable"),
        ]
    );
    let new = index.get_symbol("New").unwrap();
    assert_eq!(new.source_range, (45, 47));
}

const GATE: &str = "package gate

type Gate struct{ latch Latch }

const depth = 3

var steps = []func(*Gate){first, second}

func first(g *Gate)  {}
func second(g *Gate) {}
func helper() int    { return depth }

func New() *Gate { return &Gate{} }

func (g *Gate) Open() { g.turn() }
func (g *Gate) turn() { for _, step := range steps { step(g) } }
func (g *Gate) Run()  {}
func (g *Gate) String() string { return \"\" }
";

fn shop(tests: &str) -> axiom_ast::AstIndex {
    indexed(&[
        MODULE,
        ("gate/gate.go", GATE),
        (
            "gate/latch.go",
            "package gate\n\ntype Latch struct{}\n\nfunc (l Latch) Run() {}\n",
        ),
        (
            "other/other.go",
            "package other\n\nfunc New() int { return 1 }\nfunc helper() {}\nfunc Errorf() {}\nvar Limit = 1\n\ntype Shelf struct{}\n\nfunc (s *Shelf) Fill() {}\n",
        ),
        ("gate/gate_test.go", tests),
    ])
}

fn tests_of(names: &[&str]) -> Vec<String> {
    let key = |name: &&str| format!("gate/gate_test.go::{name}");
    names.iter().map(key).collect()
}

/// A name that stands alone is the package's own, and one behind an import that one's.
#[test]
fn a_name_means_what_the_package_and_the_imports_say() {
    let index = shop(
        "package gate

import (
\t\"fmt\"
\t\"testing\"

\tother2 \"example.com/shop/other\"
)

func TestOwn(t *testing.T)   { New().Open() }
func TestOther(t *testing.T) { other2.New() }
func TestValue(t *testing.T) { check(helper, other2.Limit) }
func TestOut(t *testing.T)   { fmt.Errorf(\"a\") }
",
    );
    assert_eq!(
        selected(&index, "gate/gate.go::New", 1),
        tests_of(&["TestOwn"])
    );
    assert_eq!(
        selected(&index, "other/other.go::New", 1),
        tests_of(&["TestOther"])
    );
    assert_eq!(
        selected(&index, "gate/gate.go::helper", 1),
        tests_of(&["TestValue"])
    );
    assert_eq!(selected(&index, "other/other.go::helper", 3), tests_of(&[]));
    assert_eq!(
        selected(&index, "other/other.go::Limit", 1),
        tests_of(&["TestValue"])
    );
    assert_eq!(selected(&index, "other/other.go::Errorf", 3), tests_of(&[]));
    // A constant, and a function in a table.
    assert_eq!(
        selected(&index, "gate/gate.go::depth", 2),
        tests_of(&["TestValue"])
    );
    assert_eq!(
        selected(&index, "gate/gate.go::second", 4),
        tests_of(&["TestOwn"])
    );
}

/// `t.Run` is no gate's, whatever else is called `Run`.
#[test]
fn a_method_is_looked_for_in_the_type_it_is_called_on() {
    let index = shop(
        "package gate

import \"testing\"

func TestSub(t *testing.T) { t.Run(\"a\", func(t *testing.T) { t.Error(1) }) }
func TestRun(t *testing.T) { New().Run() }
func TestTyped(t *testing.T) { run(New()) }
func TestRebound(t *testing.T) {
\tfor _, t := range all() {
\t\tt.Run()
\t}
}

func run(g *Gate) { g.Run() }
",
    );
    assert_eq!(
        selected(&index, "gate/gate.go::Gate::Run", 1),
        tests_of(&["TestRebound", "TestRun"])
    );
    assert_eq!(
        selected(&index, "gate/gate.go::Gate::Run", 2),
        tests_of(&["TestRebound", "TestRun", "TestTyped"])
    );
    // `run` says which one it calls.
    assert_eq!(
        selected(&index, "gate/latch.go::Latch::Run", 2),
        tests_of(&["TestRebound", "TestRun"])
    );
    // Nobody writes `String`: what prints a gate calls it.
    assert_eq!(
        selected(&index, "gate/gate.go::Gate::String", 3),
        tests_of(&["TestRebound", "TestRun", "TestTyped"])
    );
}

/// Every `b.String()` led to each `String` in the tree, whatever `b` was made of.
#[test]
fn a_value_has_the_methods_of_what_it_is_made_of() {
    let run = |body: &str| {
        let text = format!(
            "package gate

import (
\t\"bytes\"
\t\"net/http/httptest\"
\t\"testing\"

\t\"example.com/shop/other\"
)

func both() (*Gate, Latch) {{ return nil, Latch{{}} }}
func any[Latch any]() Latch {{ var l Latch; return l }}

func TestA(t *testing.T) {{
{body}
}}
"
        );
        let index = shop(&text);
        let is_in = |symbol: &str| !selected(&index, symbol, 1).is_empty();
        (
            is_in("gate/gate.go::Gate::Run"),
            is_in("gate/latch.go::Latch::Run"),
        )
    };
    let (gate, latch, either, neither) =
        ((true, false), (false, true), (true, true), (false, false));
    for (body, expected) in [
        ("\tvar x Gate\n\tx.Run()", gate),
        ("\tvar x, y Gate\n\ty.Run()", gate),
        ("\tvar (\n\t\ta = 1\n\t\tx Latch\n\t)\n\tx.Run()", latch),
        ("\tvar x = Latch{}\n\tx.Run()", latch),
        ("\tx := Gate{\n\t\tlatch: Latch{},\n\t}\n\tx.Run()", gate),
        ("\tx := &Gate{}\n\tx.Run()", gate),
        ("\tx := new(Latch)\n\tx.Run()", latch),
        ("\tx := New()\n\tx.Run()", gate),
        ("\tx := Latch(y)\n\tx.Run()", latch),
        ("\tx, y := both()\n\ty.Run()", latch),
        ("\tif x := New(); x.Run() {\n\t}", gate),
        ("\tvar b bytes.Buffer\n\tb.Run()", neither),
        ("\tw := httptest.NewRecorder()\n\tw.Run()", neither),
        // What does not say it can be either.
        ("\tx := New().latch\n\tx.Run()", either),
        ("\tx := any[Gate]()\n\tx.Run()", either),
        ("\tx := bytes.Clone(nil)\n\tx.Run()", either),
        ("\tvar x interface{ Run() }\n\tx.Run()", either),
        ("\tswitch x := y {\n\t}\n\ty.Run()", either),
        // For as long as the block it is in.
        (
            "\tx := New()\n\t{\n\t\tx := Latch{}\n\t\t_ = x\n\t}\n\tx.Run()",
            gate,
        ),
        (
            "\tx := New()\n\tif x := (Latch{}); true {\n\t\tx.Run()\n\t}",
            either,
        ),
        (
            "\tx := New()\n\tfor _, x := range all() {\n\t\tx.Run()\n\t}",
            either,
        ),
        (
            "\tx := New()\n\tfor _, x := range []struct{ a int }{{1}} {\n\t\tx.Run()\n\t}",
            either,
        ),
        (
            "\tx := New()\n\tif x := new(Latch); true {\n\t\t_ = x\n\t}\n\tx.Run()",
            gate,
        ),
        ("\tx := New()\n\tx, y := all()\n\tx.Run()", either),
        (
            "\tx := New()\n\tf := func(x Latch) error {\n\t\tx.Run()\n\t}",
            latch,
        ),
        (
            "\tx := New()\n\tf := func(x Latch) error {\n\t\treturn nil\n\t}\n\tx.Run()",
            gate,
        ),
        (
            "\tx := New()\n\tvar f func(x Latch) int\n\tif true {\n\t\tx.Run()\n\t}",
            gate,
        ),
        (
            "\tx := New()\n\tswitch {\n\tcase a:\n\t\tx := Latch{}\n\t\t_ = x\n\tcase b:\n\t\tx.Run()\n\t}",
            gate,
        ),
        // The one on the right is the one before.
        ("\tx := New()\n\t{\n\t\tx := Latch(x.Run())\n\t}", gate),
        ("\tNew := all\n\tx := New()\n\tx.Run()", either),
    ] {
        assert_eq!(run(body), expected, "{body}");
    }
}

/// A parameter that is called as the package its type is from.
#[test]
fn a_parameter_does_not_hide_its_own_type() {
    let index = shop(
        "package gate

import (
\t\"testing\"

\t\"example.com/shop/other\"
)

func TestA(t *testing.T) { check(nil) }

func check(other *other.Shelf) { other.Fill() }
",
    );
    assert_eq!(
        selected(&index, "other/other.go::Shelf", 2),
        tests_of(&["TestA"])
    );
    assert_eq!(
        selected(&index, "other/other.go::Shelf::Fill", 2),
        tests_of(&["TestA"])
    );
}

/// A test outside of the package has it by its import, or with a dot as its own.
#[test]
fn a_test_from_outside_the_package_reaches_it() {
    let out = "package gate_test

import (
\t\"testing\"

\t\"example.com/shop/gate\"
\t. \"example.com/shop/other\"
)

func New() {}

func TestOut(t *testing.T) { gate.New() }
func TestDot(t *testing.T) { Errorf() }
func TestMine(t *testing.T) { New() }
";
    let index = shop(out);
    assert_eq!(
        selected(&index, "gate/gate.go::New", 1),
        tests_of(&["TestOut"])
    );
    assert_eq!(
        selected(&index, "other/other.go::Errorf", 1),
        tests_of(&["TestDot"])
    );
    assert_eq!(
        selected(&index, "gate/gate_test.go::New", 1),
        tests_of(&["TestMine"])
    );
}

/// `TestMain` and `init` run for every test of the package, in any of its files.
#[test]
fn what_runs_before_the_tests_of_a_package_is_theirs() {
    let main = "package gate

import (
\t\"testing\"

\t\"example.com/shop/other\"
)

func init() { other.Errorf() }

func TestMain(m *testing.M) { other.New(); m.Run() }
";
    let index = indexed(&[
        MODULE,
        (
            "other/other.go",
            "package other\n\nfunc New() {}\nfunc Errorf() {}\nfunc Far() {}\n",
        ),
        ("gate/main_test.go", main),
        (
            "gate/reg.go",
            "package gate\n\nimport \"example.com/shop/other\"\n\nfunc init() { other.Far() }\n",
        ),
        (
            "gate/gate_test.go",
            "package gate\n\nimport \"testing\"\n\nfunc TestA(t *testing.T) {}\n",
        ),
        (
            "deep/deep_test.go",
            "package deep\n\nimport \"testing\"\n\nfunc TestB(t *testing.T) {}\n",
        ),
    ]);
    for name in ["New", "Errorf"] {
        assert_eq!(
            selected(&index, &format!("other/other.go::{name}"), 1),
            tests_of(&["TestA"])
        );
    }
    assert_eq!(
        selected(&index, "gate/reg.go::init", 1),
        tests_of(&["TestA"])
    );
    assert_eq!(
        selected(&index, "other/other.go::Far", 2),
        tests_of(&["TestA"])
    );
}

/// The methods of a suite run through the function that hands it over, and `go test`
/// knows only that one.
#[test]
fn a_suite_runs_its_methods_and_what_it_sets_up() {
    let index = shop(
        "package gate

import (
\t\"testing\"

\t\"example.com/shop/other\"
\t\"github.com/stretchr/testify/suite\"
)

type Base struct{ suite.Suite }

func (b *Base) SetupTest() { other.Errorf() }

type GateSuite struct{ Base }

func (s *GateSuite) SetupSuite() { other.New() }
func (s *GateSuite) TestOpens()  { New().Open() }
func (s *GateSuite) check()      {}

func TestGate(t *testing.T) { suite.Run(t, new(GateSuite)) }
func TestElse(t *testing.T) {}
",
    );
    let both = tests_of(&["GateSuite::TestOpens", "TestGate"]);
    assert_eq!(selected(&index, "gate/gate.go::Gate::Open", 1), both);
    assert_eq!(selected(&index, "other/other.go::New", 1), both);
    assert_eq!(selected(&index, "other/other.go::Errorf", 1), both);
}

/// Ginkgo's are written in `var _ = Describe(...)`, and one test runs all of them.
#[test]
fn what_a_variable_without_a_name_holds_is_the_tests() {
    let index = indexed(&[
        MODULE,
        ("gate/gate.go", GATE),
        (
            "gate/gate_test.go",
            "package gate

import (
\t\"testing\"

\t. \"github.com/onsi/ginkgo/v2\"
)

var _ = Describe(\"a gate\", func() {
\tvar g *Gate
\tBeforeEach(func() { g = New() })
\tIt(\"opens\", func() { g.Open() })
})

func TestGate(t *testing.T) { RunSpecs(t, \"Gate\") }
",
        ),
        (
            "gate/other_test.go",
            "package gate\n\nvar _ = ginkgo.Describe(\"b\", func() { helper() })\n\nvar _ interface{} = (*Gate)(nil)\n",
        ),
    ]);
    for name in ["Gate::Open", "New", "helper"] {
        assert_eq!(
            selected(&index, &format!("gate/gate.go::{name}"), 1),
            tests_of(&["TestGate"]),
            "{name}"
        );
    }
    assert_eq!(
        selected(&index, "gate/gate.go::Gate::Run", 1),
        tests_of(&[])
    );
    assert!(index.symbol_paths().iter().all(|key| !key.ends_with("::_")));
}

/// Without a `go.mod` in the tree the end of the path has to do. With one, what does
/// not start with its module is somebody else's.
#[test]
fn an_import_is_a_directory_of_the_module() {
    let test = |path: &str| {
        format!(
            "package a\n\nimport (\n\t\"testing\"\n\t\"{path}\"\n)\n\nfunc TestA(t *testing.T) {{ gate.New() }}\n"
        )
    };
    let gate = "package gate\n\nfunc New() {}\n";
    let reached = |files: &[(&str, &str)]| {
        let index = Tree::of(files).scan();
        !selected(&index, "gate.go::New", 1).is_empty()
    };
    let (whole, vendored, root) = (
        test("example.com/shop/internal/gate"),
        test("example.com/else/internal/gate"),
        test("example.com/gate"),
    );
    assert!(reached(&[
        ("internal/gate/gate.go", gate),
        ("a/a_test.go", &whole)
    ]));
    assert!(reached(&[("gate/gate.go", gate), ("a/a_test.go", &whole)]));
    assert!(reached(&[
        (
            "svc/go.mod",
            "// The shop.\nmodule \"example.com/shop\" // here\n"
        ),
        ("svc/internal/gate/gate.go", gate),
        ("svc/a/a_test.go", &whole),
    ]));
    assert!(!reached(&[
        MODULE,
        ("internal/gate/gate.go", gate),
        ("a/a_test.go", &vendored),
    ]));
    assert!(reached(&[
        ("go.mod", "module example.com/gate\n"),
        ("gate.go", gate),
        ("a/a_test.go", &root),
    ]));
}

/// The same name for each system it is built for is one name.
#[test]
fn a_name_that_each_system_declares_means_all_of_them() {
    let test = "package gate\n\nimport \"testing\"\n\nfunc TestA(t *testing.T) { open() }\n";
    let systems = ["linux", "windows", "darwin", "freebsd", "plan9", "js"];
    let files: Vec<String> = systems
        .map(|system| format!("gate/gate_{system}.go"))
        .into();
    for many in [2, systems.len()] {
        let mut tree = vec![MODULE, ("gate/gate_test.go", test)];
        let own = files[..many].iter();
        tree.extend(own.map(|file| (file.as_str(), "package gate\n\nfunc open() {}\n")));
        let index = indexed(&tree);
        for file in &files[..many] {
            assert_eq!(
                selected(&index, &format!("{file}::open"), 1),
                tests_of(&["TestA"])
            );
        }
    }
}
