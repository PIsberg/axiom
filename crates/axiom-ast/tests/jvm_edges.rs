//! What a Java, Kotlin or Scala method depends on.
//!
//! Every method had every import and every type of its file. On 2,766 files of the
//! JDK that made 9.8 million edges, and what an agent was told a method uses was a
//! list of what its file mentions. A method has what its own code can get to in the
//! file now, and these pin that nothing a test needs went with the rest.

mod common;

use common::{indexed, selected};

const MAIN: [(&str, &str); 3] = [
    (
        "src/main/java/a/Gate.java",
        "package a;\n\npublic class Gate {\n    public static int count() { return 1; }\n    public boolean isOpen() { return true; }\n}\n",
    ),
    (
        "src/main/java/a/Disk.java",
        "package a;\n\npublic class Disk {\n    void sync() {}\n}\n",
    ),
    (
        "src/main/java/b/Store.java",
        "package b;

import a.Disk;
import a.Gate;
import java.util.List;

public class Store {
    private final Disk disk = new Disk();
    private Gate gate;

    public void save() {
        flush();
    }

    private void flush() {
        disk.sync();
    }

    public String name() {
        return \"store\";
    }

    public boolean ready() {
        return this.gate.isOpen();
    }
}
",
    ),
];

#[test]
fn a_method_has_what_it_can_get_to_in_its_file() {
    let index = indexed(&MAIN);
    let has = |key: &str, name: &str| {
        let node = index.get_symbol(key).expect(key);
        node.dependencies.iter().any(|dep| dep == name)
    };
    for method in ["save", "flush"] {
        let key = format!("b.Store::{method}");
        assert!(has(&key, "a.Disk") && !has(&key, "a.Gate"), "{method}");
    }
    assert!(has("b.Store::ready", "a.Gate") && !has("b.Store::ready", "a.Disk"));
    assert!(!has("b.Store::name", "a.Gate") && !has("b.Store::name", "a.Disk"));
    // The class stands for all that is in it, and for what the file imports.
    for name in ["a.Disk", "a.Gate", "java.util.List"] {
        assert!(has("b.Store", name), "{name}");
    }
    // What is in no file here is no edge.
    assert!(!has("b.Store::name", "String") && !has("b.Store", "String"));
}

/// Each test gets to `Gate` another way, and none of them is missed.
#[test]
fn a_test_has_what_runs_for_it() {
    let checks = |body: &str| {
        let mut files = MAIN.to_vec();
        let source = format!(
            "package b;\n\nimport a.*;\nimport static a.Gate.count;\n\nclass StoreTest extends Base {{\n{body}\n    @Test\n    void other() {{\n        check(1);\n    }}\n}}\n"
        );
        files.push(("src/test/java/b/StoreTest.java", &source));
        let index = indexed(&files);
        let tests = selected(&index, "a.Gate", 1);
        let of = |name: &str| tests.contains(&format!("b.StoreTest::{name}"));
        (of("it"), of("other"))
    };
    let only_it = [
        ("its own code", "@Test void it() { check(new Gate()); }"),
        ("a static import", "@Test void it() { check(count()); }"),
        (
            "a helper",
            "@Test void it() { check(make()); }\n Object make() { return again(); }\n Object again() { return new Gate(); }",
        ),
        (
            "a field",
            "private Gate gate;\n @Test void it() { check(gate.isOpen()); }",
        ),
        (
            "a class beside it",
            "@Test void it() { check(new Fake().size()); }\n static class Fake { int size() { return of(); }\n int of() { return new Gate().hashCode(); } }",
        ),
        (
            "what gives it its cases",
            "@ParameterizedTest @MethodSource(\"cases\") void it(Object o) { check(o); }\n static Stream<Arguments> cases() { return Stream.of(arguments(new Gate())); }",
        ),
        (
            "an anonymous class",
            "@Test void it() { run(new Runnable() { public void run() { check(new Gate()); } }); }",
        ),
    ];
    for (how, body) in only_it {
        assert_eq!(checks(body), (true, false), "{how}");
    }
    let every_test = [
        (
            "set-up",
            "private Object gate;\n @BeforeEach void prepare() { gate = make(); }\n Object make() { return new Gate(); }\n @Test void it() { check(1); }",
        ),
        (
            "tear-down",
            "@AfterAll static void close() { new Gate(); }\n @Test void it() { check(1); }",
        ),
        (
            "a field that is made with the object",
            "private final Object gate = new Gate();\n @Test void it() { check(1); }",
        ),
        (
            "a block",
            "static { new Gate().isOpen(); }\n @Test void it() { check(1); }",
        ),
        (
            "what a class above calls",
            "@Override protected Object make() { return new Gate(); }\n @Test void it() { check(1); }",
        ),
        (
            "a constructor",
            "StoreTest() { new Gate(); }\n @Test void it() { check(1); }",
        ),
    ];
    for (how, body) in every_test {
        assert_eq!(checks(body), (true, true), "{how}");
    }
    assert_eq!(checks("@Test void it() { check(2); }"), (false, false));
}

/// Set-up runs for the tests of a class inside as well, and what is written on a class
/// and what it extends count for all that is in it.
#[test]
fn a_test_has_what_the_classes_around_it_bring() {
    let mut files = MAIN.to_vec();
    files.extend([
        (
            "src/test/java/b/Base.java",
            "package b;\n\nabstract class Base {\n    Object gate = new a.Gate();\n}\n",
        ),
        (
            "src/test/java/b/Checks.java",
            "package b;

@ExtendWith(DiskRule.class)
class Checks extends Base {
    @BeforeEach
    void prepare() {
        new Store();
    }

    @Nested
    class WhenOpen {
        @Test
        void inner() {
            check(1);
        }
    }

    @Test
    void outer() {
        check(1);
    }
}
",
        ),
        (
            "src/test/java/b/DiskRule.java",
            "package b;\n\nclass DiskRule {\n    a.Disk disk;\n}\n",
        ),
    ]);
    let index = indexed(&files);
    let both = ["b.Checks.WhenOpen::inner", "b.Checks::outer"];
    assert_eq!(selected(&index, "b.Store", 1), both);
    assert_eq!(selected(&index, "b.Base", 1), both);
    assert_eq!(selected(&index, "b.DiskRule", 1), both);
    assert_eq!(selected(&index, "a.Gate", 2), both);
}

/// Two classes in one file can have a method of the same name, and nested test classes mostly do.
/// Where a method says what it is called it does not call the other one.
#[test]
fn a_method_does_not_use_what_has_the_same_name() {
    let java = "package b;

import a.*;

class StoreTest {
    @Nested
    class WhenOpen {
        @Test
        void empty() {
            new Gate();
        }
    }

    @Nested
    class WhenShut {
        @Test
        void empty() {
        }
    }

    static class Loud implements Runnable {
        public void run() {
            new Disk();
        }
    }

    static class Quiet implements Runnable {
        public void run() {
        }
    }

    @Test
    void quiet() {
        new Quiet().run();
    }

    @ParameterizedTest
    @MethodSource
    void cases(Object it) {
    }

    static Stream<Object> cases() {
        return Stream.of(new Store());
    }

    @Test
    void again() {
        again(1);
    }

    void again(int times) {
        new Store();
    }
}
";
    let kotlin = "package b

import a.*

class StoreTest {
    @Nested
    inner class WhenOpen {
        @Test
        fun empty() {
            Gate()
        }
    }

    @Nested
    inner class WhenShut {
        @Test
        fun empty() {
        }
    }

    class Loud : Runnable {
        override fun run() {
            Disk()
        }
    }

    class Quiet : Runnable {
        override fun run() {
        }
    }

    @Test
    fun again() {
        again(1)
    }

    fun again(times: Int) {
        Store()
    }
}
";
    for (name, source) in [("StoreTest.java", java), ("StoreTest.kt", kotlin)] {
        let mut files = MAIN.to_vec();
        files.push((name, source));
        let index = indexed(&files);
        let uses = |key: &str, name: &str| {
            let node = index.get_symbol(key).expect(key);
            node.dependencies.iter().any(|dep| dep == name)
        };
        assert_eq!(
            selected(&index, "a.Gate", 1),
            ["b.StoreTest.WhenOpen::empty"],
            "{name}"
        );
        assert!(uses("b.StoreTest.Loud::run", "a.Disk"), "{name}");
        assert!(!uses("b.StoreTest.Quiet::run", "a.Disk"), "{name}");
        // A call to its other half is one, and the cases of a test can be called as it is.
        let mut stored = vec!["b.StoreTest::again"];
        if name.ends_with("java") {
            stored.push("b.StoreTest::cases");
        }
        assert_eq!(selected(&index, "b.Store", 1), stored, "{name}");
    }
}

/// A function outside any type is called by its own name, and nobody writes the name
/// of its file.
#[test]
fn a_kotlin_function_is_reached_by_who_calls_it() {
    let index = indexed(&[
        (
            "src/main/kotlin/a/Shapes.kt",
            "package a\n\nclass Gate(val depth: Int)\n\nfun Gate.deeper() = Gate(depth + 1)\n\nfun Gate.deepest() = deeper().deeper()\n\nfun unused() = 1\n",
        ),
        (
            "src/test/kotlin/b/ShapeChecks.kt",
            "package b

import a.Gate as Door
import a.deeper
import a.deepest

class ShapeChecks {
    private val door by lazy { Door(1) }

    @Test
    fun `goes deeper`() {
        assertEquals(2, door.deeper().depth)
    }

    @Test
    fun `goes all the way`() {
        assertEquals(3, door.deepest().depth)
    }
}
",
        ),
    ]);
    let test = |name: &str| format!("b.ShapeChecks::{name}");
    assert_eq!(
        selected(&index, "a.Shapes::deeper", 1),
        [test("goes deeper")]
    );
    assert_eq!(
        selected(&index, "a.Shapes::deeper", 2),
        [test("goes all the way"), test("goes deeper")]
    );
    assert!(selected(&index, "a.Shapes::unused", 3).is_empty());
    assert_eq!(selected(&index, "a.Gate", 1).len(), 2);
}

/// What a call returns is used, and nobody has to write its type down. It is known
/// from the type the method is called on, so another `check` elsewhere says nothing.
#[test]
fn a_method_has_what_the_methods_it_calls_return() {
    let index = indexed(&[
        (
            "src/main/java/a/Doors.java",
            "package a;\n\nclass Checker {\n    Report check() { return null; }\n}\n\nclass DoorChecker extends Checker {\n}\n\nclass Report {\n    Verdict verdict() { return null; }\n}\n\nclass Verdict {\n    boolean isGood() { return true; }\n}\n\nclass Other {\n    Unrelated check() { return null; }\n}\n\nclass Unrelated {\n    void verdict() {}\n}\n",
        ),
        (
            "src/test/java/a/Checks.java",
            "package a;\n\nclass Checks {\n    private final DoorChecker door = new DoorChecker();\n\n    @Test\n    void isGood() {\n        assertTrue(door.check().verdict().isGood());\n    }\n\n    @Test\n    void isMade() {\n        assertNotNull(door);\n    }\n}\n",
        ),
    ]);
    for name in ["a.Report", "a.Verdict"] {
        assert_eq!(selected(&index, name, 1), ["a.Checks::isGood"], "{name}");
    }
    assert!(selected(&index, "a.Unrelated", 1).is_empty());
    assert_eq!(selected(&index, "a.DoorChecker", 1).len(), 2);
}

/// However much there is to follow in a file, a method has what its own lines say, and
/// no test in it is passed over.
#[test]
fn a_large_file_costs_no_method_its_own_lines() {
    let calls: String = (0..800).map(|i| format!("m{i}(); ")).collect();
    let methods: String = (0..800)
        .map(|i| format!("    void m{i}() {{ {calls} new T{i}(); }}\n"))
        .collect();
    let types: String = (0..800).map(|i| format!("class T{i} {{}}\n")).collect();
    let tests = "    @Test void it() { m7(); }\n    @Test void also() { m8(); }\n";
    let index = indexed(&[
        (
            "a/LargeTest.java",
            &format!("package a;\n\nclass LargeTest {{\n{methods}{tests}}}\n"),
        ),
        ("a/T.java", &format!("package a;\n\n{types}")),
    ]);
    for i in [0, 399, 799] {
        let node = index
            .get_symbol(&format!("a.LargeTest::m{i}"))
            .expect("indexed");
        assert!(node.dependencies.contains(&format!("a.T{i}")), "m{i}");
        let tests = selected(&index, &format!("a.T{i}"), 1);
        assert_eq!(tests, ["a.LargeTest::also", "a.LargeTest::it"], "T{i}");
    }
}

/// The tests of a class run in what extends it too. No symbol says so, so that class
/// goes on standing for them.
#[test]
fn a_class_that_inherits_tests_is_a_test() {
    let index = indexed(&[
        (
            "src/main/java/a/Gate.java",
            "package a;\n\nclass Gate {}\n\nclass Iron {}\n",
        ),
        (
            "src/test/java/a/GateContract.java",
            "package a;\n\nabstract class GateContract {\n    @Test\n    void opens() { make(); }\n    abstract Object make();\n}\n",
        ),
        (
            "src/test/java/a/IronTest.java",
            "package a;\n\nclass IronTest extends GateContract {\n    @Override\n    Object make() { return new Iron(); }\n\n    @Test\n    void shines() {}\n}\n",
        ),
        (
            "src/test/java/a/GateTest.java",
            "package a;\n\nclass GateTest {\n    @Test\n    void isMade() { new Gate(); }\n\n    @Nested\n    class IronTests {\n        @Test\n        void isIron() { new Iron(); }\n    }\n}\n",
        ),
        (
            "src/test/kotlin/a/GateSpec.kt",
            "package a\n\nclass GateSpec : StringSpec({\n    \"is made\" { Gate() }\n})\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "a.Gate", 1),
        ["a.GateSpec", "a.GateTest::isMade"]
    );
    assert_eq!(
        selected(&index, "a.Iron", 1),
        [
            "a.GateTest.IronTests::isIron",
            "a.IronTest",
            "a.IronTest::shines"
        ]
    );
    assert_eq!(index.total_tests_count(), 6);
}

/// A field gives its type to who reads it, as a method does to who calls it.
#[test]
fn a_method_has_what_it_reads_from_what_it_calls() {
    let index = indexed(&[
        (
            "src/main/java/a/Run.java",
            "package a;\n\nclass Run {\n    final Map<Key, List<Door>> doors = null, more;\n    static Run start() { return null; }\n}\n\nclass Door {\n    Report report;\n}\n\nclass Key {}\n\nrecord Report(int count, @Nullable Verdict verdict) {}\n\nclass Verdict {\n    boolean isGood() { return true; }\n}\n",
        ),
        (
            "src/test/java/a/RunTest.java",
            "package a;\n\nclass RunTest {\n    @Test\n    void isGood() {\n        for (var door : Run.start().more.values()) {\n            assertTrue(door.report.verdict().isGood());\n        }\n    }\n\n    @Test\n    void isMade() {\n        assertNotNull(Run.start());\n    }\n}\n",
        ),
        (
            "src/main/kotlin/b/Shop.kt",
            "package b\n\nclass Shop(val till: Till, private val names: Map<String, Tag>) {\n    val stock = Stock()\n    fun open() = Sign(\"open\")\n}\n\nclass Till\nclass Tag\nclass Stock\nclass Sign(val text: String)\n",
        ),
        (
            "src/test/kotlin/b/ShopTest.kt",
            "package b\n\nclass ShopTest {\n    private val shop = shop()\n\n    @Test\n    fun hasATill() = assertNotNull(Shop.make().till)\n\n    @Test\n    fun hasStock() = assertNotNull(Shop.make().stock)\n\n    @Test\n    fun opens() = assertEquals(1, Shop.make().open().text.length)\n}\n",
        ),
    ]);
    for name in ["a.Key", "a.Door", "a.Report", "a.Verdict"] {
        assert_eq!(selected(&index, name, 1), ["a.RunTest::isGood"], "{name}");
    }
    assert_eq!(selected(&index, "a.Run", 1).len(), 2);
    for (name, test) in [
        ("b.Till", "hasATill"),
        ("b.Stock", "hasStock"),
        ("b.Sign", "opens"),
    ] {
        let test = format!("b.ShopTest::{test}");
        assert_eq!(selected(&index, name, 1), [test], "{name}");
    }
    assert!(selected(&index, "b.Tag", 1).is_empty());
}

/// The same for functions that are in no type: there is nothing around them to fall
/// back on but the file.
#[test]
fn a_large_file_of_functions_costs_no_test() {
    let calls: String = (0..800).map(|i| format!("m{i}(); ")).collect();
    let functions: String = (0..800)
        .map(|i| format!("fun m{i}() {{ {calls} T{i}() }}\n"))
        .collect();
    let types: String = (0..800).map(|i| format!("class T{i}\n")).collect();
    let tests = "@Test fun it() { m7() }\n@Test fun also() { m8() }\n";
    let index = indexed(&[
        (
            "a/LargeTest.kt",
            &format!("package a\n\n{functions}{tests}"),
        ),
        ("a/T.kt", &format!("package a\n\n{types}")),
    ]);
    for i in [0, 399, 799] {
        let tests = selected(&index, &format!("a.T{i}"), 1);
        assert_eq!(tests, ["a.LargeTest::also", "a.LargeTest::it"], "T{i}");
    }
}

/// A method that calls more on more types than are looked up has whatever anything of
/// those names gives.
#[test]
fn a_method_that_calls_too_much_misses_nothing() {
    let methods: String = (1..250)
        .map(|i| format!("    void m{i}() {{}}\n"))
        .collect();
    let types: String = (0..250)
        .map(|i| {
            let first = if i % 249 == 0 { "Far" } else { "void" };
            format!("class T{i} {{\n    {first} m0() {{}}\n{methods}}}\n")
        })
        .collect();
    let mentions: String = (0..250)
        .map(|i| format!("a(T{i}.class); x.m{i}(); "))
        .collect();
    let index = indexed(&[
        (
            "a/T.java",
            &format!("package a;\n\n{types}\nclass Far {{}}\n"),
        ),
        (
            "a/MuchTest.java",
            &format!("package a;\n\nclass MuchTest {{\n    @Test void it() {{ {mentions} }}\n}}\n"),
        ),
    ]);
    assert_eq!(selected(&index, "a.Far", 1), ["a.MuchTest::it"]);
}

/// A call that gives more types than are kept for each caller costs none of them a test,
/// and gives no test to a type that nothing gives.
#[test]
fn a_call_that_gives_too_much_misses_nothing() {
    let many = |one: &str, between: &str| {
        let all: Vec<String> = (0..1_200)
            .map(|i| one.replace('#', &i.to_string()))
            .collect();
        all.join(between)
    };
    let index = indexed(&[
        (
            "a/All.java",
            &format!(
                "package a;\n\nclass All {{\n    Map<{}> all() {{}}\n}}\n",
                many("T#", ", ")
            ),
        ),
        (
            "a/T.java",
            &format!(
                "package a;\n\n{}\nclass Other {{}}\n",
                many("class T# {}", "\n")
            ),
        ),
        (
            "a/AllTest.java",
            "package a;\n\nclass AllTest {\n    @Test void one() { new All().all(); }\n    @Test void two() { new All().all(); }\n    @Test void none() { new All(); }\n}\n",
        ),
    ]);
    for of in ["a.T0", "a.T1199", "a.All"] {
        let mut both = vec!["a.AllTest::one", "a.AllTest::two"];
        if of == "a.All" {
            both.insert(0, "a.AllTest::none");
        }
        assert_eq!(selected(&index, of, 1), both, "{of}");
    }
    assert!(selected(&index, "a.Other", 1).is_empty());
}
