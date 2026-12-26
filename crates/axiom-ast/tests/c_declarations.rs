//! What a C or C++ file declares, and what it only calls.
//!
//! The parser went by single lines: one with a parenthesis that ended in `;` was
//! a function. That is what a call looks like. `helper(y);` inside `compute` made
//! a second `helper`, so the name was refused as ambiguous, and it took the place
//! of the call, so nothing led from `compute` to the real one. A definition whose
//! brace is on the next line, the usual style in C, was not seen at all.

mod common;

use common::{Tree, indexed, kind, selected};

const HELPER: &str = "#include \"helper.h\"

int helper(int x) {
    return x + 1;
}

int other(int x)
{
    return x;
}
";
const HEADER: &str = "int helper(int x);\nint other(int x);\nint elsewhere(int x);\n";
const COMPUTE: &str = "#include \"helper.h\"

int compute(int y) {
    int z = 0;
    helper(y);
    printf(\"%d\", z);
    z = other(y);
    struct point p;
    if (z) {
        return helper(z);
    }
    return z;
}
";
const TEST: &str = "#include \"helper.h\"

void test_compute(void)
{
    compute(1);
}
";

#[test]
fn a_call_is_not_a_declaration() {
    let index = indexed(&[("src/helper.c", HELPER), ("src/main.c", COMPUTE)]);
    assert_eq!(
        index.symbol_paths(),
        [
            "src/helper.c::helper",
            "src/helper.c::other",
            "src/main.c::compute"
        ]
    );
    let compute = index.get_symbol("compute").expect("compute");
    for callee in ["helper", "other"] {
        assert!(
            compute.dependencies.iter().any(|d| d == callee),
            "compute calls {callee}: {:?}",
            compute.dependencies
        );
    }
}

#[test]
fn a_test_is_reached_through_the_functions_it_calls() {
    let index = indexed(&[
        ("src/helper.c", HELPER),
        ("src/helper.h", HEADER),
        ("src/main.c", COMPUTE),
        ("tests/test_main.c", TEST),
    ]);
    let test = "tests/test_main.c::test_compute";
    assert_eq!(selected(&index, "compute", 1), [test]);
    assert_eq!(selected(&index, "helper", 2), [test]);
    assert_eq!(selected(&index, "other", 2), [test]);
}

/// A prototype and its definition are one function, and a name that means one
/// function has to resolve. One that is defined nowhere in the tree is all there
/// is to know about it.
#[test]
fn a_prototype_stands_for_a_function_only_when_nothing_defines_it() {
    let index = indexed(&[
        ("src/helper.c", HELPER),
        ("src/helper.h", HEADER),
        (
            "src/gate.h",
            "namespace shop {\nclass Gate {\npublic:\n    Gate(int d);\n    ~Gate();\n    bool isOpen() const;\n    virtual void shut() = 0;\nprivate:\n    int depth;\n};\nclass Later;\n}\n",
        ),
        (
            "src/gate.cpp",
            "#include \"gate.h\"\nusing namespace shop;\n\nGate::Gate(int d)\n    : depth{d}, open(true)\n{\n}\n\nbool Gate::isOpen() const { return depth > 0; }\n",
        ),
    ]);
    assert_eq!(
        index.symbol_paths(),
        [
            "src/gate.cpp::Gate::Gate",
            "src/gate.cpp::Gate::isOpen",
            "src/gate.h::shop::Gate",
            "src/gate.h::shop::Gate::shut",
            "src/gate.h::shop::Gate::~Gate",
            "src/helper.c::helper",
            "src/helper.c::other",
            "src/helper.h::elsewhere",
        ]
    );
    let of = |key: &str| kind(&index, key).expect(key);
    assert_eq!(of("src/helper.h::elsewhere"), "declaration");
    assert_eq!(of("src/helper.c::helper"), "function");
}

/// Shapes that are ordinary in C and C++ and were read as something else.
#[test]
fn a_definition_is_found_however_it_is_laid_out() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "return_type.c",
            "static struct node *\nmake_node(int a,\n          int b)\n{\n    return 0;\n}\n",
            &["make_node"],
        ),
        (
            "old_style.c",
            "int add(a, b)\n    int a;\n    int b;\n{\n    return a + b;\n}\nint after(void) { return 1; }\n",
            &["add", "after"],
        ),
        (
            "macros.c",
            "MODULE_LICENSE(\"GPL\")\nstatic DEFINE_MUTEX(lock);\nDECLARE_THING(x);\nint run(void) EXCLUSIVE(lock)\n{\n    return 0;\n}\n",
            &["run"],
        ),
        (
            "attributes.c",
            "__attribute__((noinline)) static int slow(int x)\n{\n    return x;\n}\nstatic __declspec(dllexport) int shown(void) { return 1; }\n",
            &["shown", "slow"],
        ),
        (
            "branches.c",
            "#ifdef WIDE\nint width(long x) {\n#else\nint width(int x) {\n#endif\n    return 1;\n}\nint after(void) { return 1; }\n",
            &["after", "width"],
        ),
        (
            "linkage.h",
            "#ifdef __cplusplus\nextern \"C\" {\n#endif\nint exported(void);\n#ifdef __cplusplus\n}\n#endif\nint also(void);\n",
            &["also", "exported"],
        ),
        (
            "tables.c",
            "static const struct ops table = {\n    .open = my_open,\n    .next = { first(1), second(2) },\n};\nint numbers[] = { 1, 2 };\nint after(void) { return 1; }\n",
            &["after"],
        ),
        (
            "types.h",
            "typedef struct {\n    int x;\n} point_t;\ntypedef struct node {\n    struct node *next;\n} node;\nstruct later;\nunion both { int i; float f; };\nenum { A, B };\nenum class Color : int { Red };\n",
            &["Color", "both", "node", "point_t"],
        ),
        (
            "space.cpp",
            "namespace shop\n{\nclass EXPORT Gate final : public Base\n{\npublic:\n    explicit Gate(int d) : depth{d} {}\n    int depth;\n};\nstd::function<void(int)> handler(int x)\n{\n    return [x](int) { call(x); };\n}\ntemplate <typename T>\nvoid Stack<T>::push(T x) { items.add(x); }\n}\n",
            &[
                "shop::Gate",
                "shop::Gate::Gate",
                "shop::Stack::push",
                "shop::handler",
            ],
        ),
        (
            "operators.cpp",
            "struct V {\n    V& operator+=(const V& o) { return *this; }\n    bool operator()(int x) const { return x; }\n    explicit operator bool() const { return true; }\n};\nbool operator==(const V& a, const V& b) { return true; }\n",
            &[
                "V",
                "V::operator bool",
                "V::operator()",
                "V::operator+=",
                "operator==",
            ],
        ),
    ];
    for (name, source, expected) in cases {
        let found: Vec<String> = indexed(&[(name, source)])
            .symbol_paths()
            .into_iter()
            .map(|key| key.split_once("::").expect("a file key").1.to_string())
            .collect();
        assert_eq!(&found, expected, "{name}:\n{source}");
    }
}

/// The lines a source write replaces. The return type above the name is the one
/// part of these that stays outside.
#[test]
fn the_extent_of_a_definition_holds_its_body() {
    let source = "int before(void);\n\nint add(a, b)\n    int a;\n    int b;\n{\n    return a + b;\n}\n\nstatic int\nsub(int a,\n    int b)\n{\n    return a - b;\n}\n\nint after(void) { return 1; }\n";
    let index = indexed(&[("math.c", source)]);
    let lines: Vec<&str> = source.lines().collect();
    let extent = |symbol: &str| {
        let (start, end) = index.locate_source(symbol, source).expect(symbol);
        lines[start..end].join("\n")
    };
    assert_eq!(
        extent("add"),
        "int add(a, b)\n    int a;\n    int b;\n{\n    return a + b;\n}"
    );
    assert_eq!(
        extent("sub"),
        "sub(int a,\n    int b)\n{\n    return a - b;\n}"
    );
}

/// A test written with a framework's macro is known by the names the framework
/// runs it by, and not as one more function called TEST.
#[test]
fn a_test_macro_declares_the_test_it_names() {
    let index = indexed(&[
        (
            "src/gate.cpp",
            "bool Gate::isOpen(int d) {\n    return d > 0;\n}\nbool Gate::isShut(int d) {\n    return d == 0;\n}\n",
        ),
        (
            "src/gate_check.cc",
            "#include <gtest/gtest.h>\n\nstatic Gate makeGate() { return Gate(); }\n\nTEST(GateSuite, OpensAtDepth) {\n    EXPECT_TRUE(makeGate().isOpen(1));\n}\n\nTEST_F(GateFixture, StaysShut)\n{\n    EXPECT_TRUE(gate.isShut(0));\n}\n",
        ),
        (
            "src/catch_check.cc",
            "TEST_CASE(\"gate opens :: twice\", \"[gate]\") {\n    REQUIRE(Gate().isOpen(1));\n}\n",
        ),
        (
            "src/boost_check.cc",
            "BOOST_AUTO_TEST_CASE(shuts)\n{\n    BOOST_TEST(Gate().isShut(0));\n}\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "Gate::isOpen", 1),
        [
            "src/catch_check.cc::gate opens : twice",
            "src/gate_check.cc::GateSuite.OpensAtDepth"
        ]
    );
    assert_eq!(
        selected(&index, "Gate::isShut", 1),
        [
            "src/boost_check.cc::shuts",
            "src/gate_check.cc::GateFixture.StaysShut"
        ]
    );
    assert_eq!(index.total_tests_count(), 4, "{:?}", index.symbol_paths());
}

/// A path that has "test" somewhere in it is not a test's path.
#[test]
fn a_function_is_a_test_by_where_it_is_and_not_by_a_word_in_the_path() {
    let one = "int newest(void) {\n    return 1;\n}\n";
    let index = indexed(&[
        ("src/latest.c", one),
        ("src/contest/entry.c", one),
        ("tests/newest.c", one),
        ("src/newest_test.c", one),
    ]);
    let of = |file: &str| kind(&index, &format!("{file}::newest")).expect(file);
    assert_eq!(of("src/latest.c"), "function");
    assert_eq!(of("src/contest/entry.c"), "function");
    assert_eq!(of("tests/newest.c"), "test");
    assert_eq!(of("src/newest_test.c"), "test");
}

/// The short name of a symbol in a file at the root was its extension, for every
/// extension that a hand-kept list had left out.
#[test]
fn a_file_at_the_root_is_no_package_whatever_its_extension() {
    let extensions: Vec<&str> = axiom_ast::AstIndex::indexed_extensions()
        .filter(|ext| !["java", "kt", "scala"].contains(ext))
        .collect();
    assert!(extensions.contains(&"cc") && extensions.contains(&"mjs"));
    for ext in extensions {
        let tree = Tree::of(&[]);
        let (target, caller) = match ext {
            "py" => (
                "def target():\n    return 1\n",
                "def test_it():\n    target()\n",
            ),
            "rs" => (
                "fn target() {}\n",
                "#[test]\nfn test_it() {\n    target();\n}\n",
            ),
            "go" => (
                "package a\n\nfunc target() {\n}\n",
                "package a\n\nfunc TestIt(t *testing.T) {\n\ttarget()\n}\n",
            ),
            "ts" | "js" | "tsx" | "jsx" | "mjs" | "cjs" => (
                "function target() {\n}\n",
                "function testIt() {\n  target();\n}\n",
            ),
            _ => (
                "int target() {\n}\n",
                "void test_it() {\n    target();\n}\n",
            ),
        };
        tree.write(&format!("target.{ext}"), target);
        let caller_file = if ext == "go" { "it_test" } else { "test_it" };
        tree.write(&format!("{caller_file}.{ext}"), caller);
        let index = tree.scan();
        assert_eq!(selected(&index, "target", 1).len(), 1, "{ext}");
    }
}

/// Its signature stops at the brace, and what comes after the brace is what a
/// change to it changes.
#[test]
fn the_hash_of_a_function_on_one_line_covers_what_it_does() {
    let hash = |body: &str| {
        let index = indexed(&[("a.c", &format!("int depth(void) {{ return {body}; }}\n"))]);
        index.get_symbol("depth").expect("depth").hash
    };
    assert_ne!(hash("1"), hash("2"));
    assert_eq!(hash("1"), hash("1"));
}

/// No semicolon ends a list of macros, and it can be longer than any header is.
#[test]
fn a_long_list_of_macros_does_not_hide_what_follows_it() {
    let list: String = (0..1_000)
        .map(|i| format!("OPCODE({i}, name_{i})\n"))
        .collect();
    let index = indexed(&[(
        "a.c",
        &format!("{list}int after(void) {{\n    return 1;\n}}\n"),
    )]);
    assert_eq!(index.symbol_paths(), ["a.c::after"]);
}
