//! What the name of a type means in Java, Kotlin and Scala.
//!
//! Types used to go by their last name. A private record called `Path` in one test then
//! stood for `java.nio.file.Path`, and whoever reads a file was linked with whoever uses
//! that test (#160). A name means here what the language lets it mean: these pin that it
//! means no more than that, and, in the same trees, that nothing that is meant is missed.

mod common;

use common::{indexed, selected};

/// A test of `body` in package `c`, with these lines above its class.
fn test_file(name: &str, imports: &str, body: &str) -> (String, String) {
    (
        format!("src/test/java/c/{name}.java"),
        format!("package c;\n\n{imports}\n\nclass {name} {{\n{body}\n}}\n"),
    )
}

/// Which of the types that are asked about lead to a test with this in it. Its class is not
/// called after one of them: where nothing else leads to a test, its name is enough.
fn meant(files: &[(&str, &str)], imports: &str, body: &str, of: &[&str]) -> Vec<String> {
    let (path, source) = test_file("NamesTest", imports, body);
    let mut files = files.to_vec();
    files.push((&path, &source));
    let index = indexed(&files);
    let is_meant = |of: &&&str| {
        assert!(index.get_symbol(of).is_some(), "{of} is not in the index");
        let tests = selected(&index, of, 1);
        tests.iter().any(|test| test.starts_with("c.NamesTest"))
    };
    of.iter()
        .filter(is_meant)
        .map(|of| of.to_string())
        .collect()
}

/// The way that linked most of async-test-lib.
#[test]
fn a_nested_record_is_not_what_another_file_imports() {
    let index = indexed(&[
        (
            "src/test/java/a/CoverageTest.java",
            "package a;\n\nclass CoverageTest {\n    private record Path(int depth) {}\n\n    @Test\n    void covers() { new Path(1).depth(); }\n}\n",
        ),
        (
            "src/test/java/a/FilesTest.java",
            "package a;\n\nimport java.nio.file.Path;\n\nclass FilesTest {\n    @Test\n    void reads() { Path.of(\"x\"); }\n}\n",
        ),
        (
            "src/test/java/a/StarTest.java",
            "package a;\n\nimport java.nio.file.*;\n\nclass StarTest {\n    @Test\n    void reads() { Path.of(\"x\"); }\n}\n",
        ),
    ]);
    for depth in 1..4 {
        assert_eq!(
            selected(&index, "a.CoverageTest.Path", depth),
            ["a.CoverageTest::covers"],
            "depth {depth}"
        );
    }
    let all = index.tests_reaching(["a.CoverageTest.Path"]);
    assert_eq!(Vec::from_iter(all), ["a.CoverageTest::covers"]);
}

/// Three types of one name in three packages, and one inside another type.
const GATES: [(&str, &str); 5] = [
    (
        "src/main/java/a/Gate.java",
        "package a;\n\npublic class Gate {\n    public static final int MOST = 3;\n    public static int count() { return 1; }\n    public static class Key {}\n}\n",
    ),
    (
        "src/main/java/b/Gate.java",
        "package b;\n\npublic class Gate {\n    public static class Key {}\n}\n",
    ),
    (
        "src/main/java/d/e/Gate.java",
        "package d.e;\n\npublic class Gate {}\n",
    ),
    (
        "src/main/java/b/Yard.java",
        "package b;\n\npublic class Yard {\n    public static class Gate {}\n    public static class Fence extends a.Gate {}\n}\n",
    ),
    (
        "src/main/java/b/Iron.java",
        "package b;\n\npublic class Iron extends Yard {}\n",
    ),
];

#[test]
fn a_name_means_what_java_lets_it_mean() {
    let of = [
        "a.Gate",
        "b.Gate",
        "d.e.Gate",
        "b.Yard.Gate",
        "a.Gate.Key",
        "b.Gate.Key",
    ];
    let cases: [(&str, &str, &str, &[&str]); 18] = [
        (
            "an import",
            "import a.Gate;",
            "@Test void it() { new Gate(); }",
            &["a.Gate"],
        ),
        (
            "a star",
            "import b.*;",
            "@Test void it() { new Gate(); }",
            &["b.Gate"],
        ),
        (
            "two stars",
            "import java.util.*;\nimport d.e.*;",
            "@Test void it() { new Gate(); }",
            &["d.e.Gate"],
        ),
        (
            "nothing that brings it",
            "import java.util.List;",
            "@Test void it() { new Gate(); }",
            &[],
        ),
        (
            "an import from elsewhere",
            "import org.other.Gate;",
            "@Test void it() { new Gate(); }",
            &[],
        ),
        (
            "all of its name",
            "",
            "@Test void it() { new d.e.Gate(); }",
            &["d.e.Gate"],
        ),
        (
            "all of its name in lines",
            "",
            "@Test void it() { new d\n .e\n .Gate(); }",
            &["d.e.Gate"],
        ),
        (
            "the type around it",
            "import b.Yard;",
            "@Test void it() { new Yard.Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "an import of a type in it",
            "import b.Yard.Gate;",
            "@Test void it() { new Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "all that is in a type",
            "import b.Yard.*;",
            "@Test void it() { new Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "the same for static",
            "import static b.Yard.*;",
            "@Test void it() { new Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "a type below the one around it",
            "import b.Iron;",
            "@Test void it() { new Iron.Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "an import by a type below",
            "import b.Iron.Gate;",
            "@Test void it() { new Gate(); }",
            &["b.Yard.Gate"],
        ),
        (
            "two in one name",
            "",
            "@Test void it() { new a.Gate.Key(); }",
            &["a.Gate", "a.Gate.Key"],
        ),
        (
            "one of two of a name",
            "import b.Gate;",
            "@Test void it() { new Gate.Key(); }",
            &["b.Gate", "b.Gate.Key"],
        ),
        (
            "a method that is imported",
            "import static a.Gate.count;",
            "@Test void it() { check(count()); }",
            &["a.Gate"],
        ),
        (
            "a constant that is imported",
            "import static a.Gate.MOST;",
            "@Test void it() { check(MOST); }",
            &["a.Gate"],
        ),
        (
            "a class without a name",
            "import b.Yard;",
            "@Test void it() { run(new Yard() { Object x() { return new Gate(); } }); }",
            &["b.Yard.Gate"],
        ),
    ];
    for (how, imports, body, expected) in cases {
        assert_eq!(meant(&GATES, imports, body, &of), expected, "{how}");
    }
}

/// `Class.forName`, `@MethodSource`, a weaver that puts calls into bytecode: each has the name of
/// a type in a string, and nothing else in the source says so.
#[test]
fn a_string_can_name_a_type() {
    let of = [
        "a.Gate",
        "b.Gate",
        "d.e.Gate",
        "b.Yard.Gate",
        "b.Yard.Fence",
        "a.Gate.Key",
    ];
    let cases: [(&str, &str, &[&str]); 13] = [
        (
            "all of its name",
            "@Test void it() { load(\"a.Gate\"); }",
            &["a.Gate"],
        ),
        (
            "as bytecode has it",
            "@Test void it() { load(\"d/e/Gate\"); }",
            &["d.e.Gate"],
        ),
        (
            "as a descriptor has it",
            "@Test void it() { load(\"(ILa/Gate;)V\"); }",
            &["a.Gate"],
        ),
        (
            "one in another",
            "@Test void it() { load(\"b.Yard$Gate\"); }",
            &["b.Yard.Gate"],
        ),
        (
            "a method of it",
            "@Test @MethodSource(\"a.Gate#count\") void it(int i) {}",
            &["a.Gate"],
        ),
        (
            "a member of it",
            "@Test void it() { load(\"a.Gate.count\"); }",
            &["a.Gate"],
        ),
        (
            "in a sentence",
            "@Test void it() { is(\"No a.Gate is open\"); }",
            &["a.Gate"],
        ),
        (
            "by a constant",
            "static final String AT = \"a.Gate\";\n@Test void it() { load(AT); }",
            &["a.Gate"],
        ),
        (
            "put together",
            "@Test void it() { load(ROOT + \"Fence\"); }",
            &["b.Yard.Fence"],
        ),
        (
            "put together with a dot",
            "@Test void it() { load(ROOT + \".Gate\"); }",
            &["a.Gate", "b.Gate", "d.e.Gate", "b.Yard.Gate"],
        ),
        (
            "a word",
            "@Test void it() { is(\"Gate\"); is(\"The Gate\", 1 + \"Gate is\", 1 + \"Gate.\"); }",
            &[],
        ),
        (
            "of no package here",
            "@Test void it() { load(\"x.Gate\"); load(\"/a.b/Gate\"); }",
            &[],
        ),
        (
            "in a comment",
            "@Test void it() { /* \"a.Gate\" */ run(); // \"a.Gate\"\n }",
            &[],
        ),
    ];
    for (how, body, expected) in cases {
        assert_eq!(meant(&GATES, "", body, &of), expected, "{how}");
    }
}

/// What a compiler drops and what only a person reads loads nothing. `@AIKeepInSync(mirrors)` in
/// async-test-lib named types to tests that do not run them (#168).
#[test]
fn a_string_that_an_annotation_has_for_people_names_no_type() {
    let named = "import se.deversity.vibetags.annotations.AIKeepInSync;\nimport org.junit.jupiter.api.DisplayName;\n";
    let star = "import se.deversity.vibetags.annotations.*;\n";
    let kept = "@AIKeepInSync(mirrors = {\"x\", \"a.Gate\"}) @Test void it() {}";
    let cases = [
        ("not there at run time", named, kept, false),
        (
            "the same by its path",
            "",
            "@Test @se.deversity.vibetags.annotations.AIContext(focus = \"a.Gate\") void it() {}",
            false,
        ),
        (
            "for people",
            named,
            "@DisplayName(\"a.Gate opens\") @Test void it() {}",
            false,
        ),
        (
            "one of another package",
            "import x.AIKeepInSync;\n",
            kept,
            true,
        ),
        ("one that can be of any", star, kept, true),
        (
            "one that JUnit reads",
            named,
            "@DisplayName(\"it\") @MethodSource(\"a.Gate#count\") @Test void it() {}",
            true,
        ),
    ];
    for (how, imports, body, is_named) in cases {
        let found = meant(&GATES, imports, body, &["a.Gate"]);
        assert_eq!(!found.is_empty(), is_named, "{how}");
    }
}

/// Whether a test that calls `b.Site.own` leads to `a.Gate`, when that class is this.
fn is_named_by(path: &str, site: &str) -> bool {
    let (test, source) = test_file("SiteTest", "", "@Test void it() { b.Site.own(\"x\"); }");
    let mut files = GATES.to_vec();
    files.extend([(path, site), (&test, &source)]);
    let index = indexed(&files);
    let led = selected(&index, "b.Site::own", 1);
    assert_eq!(led, ["c.SiteTest::it"], "{site}");
    !selected(&index, "a.Gate", 8).is_empty()
}

/// Nothing is loaded by a string that a name is only compared with. `SiteCapture` of
/// async-test-lib looks through a list of its own classes in each frame of a stack, and 1,447
/// tests led to them by it (#168).
#[test]
fn a_string_that_is_only_compared_names_no_type() {
    let is_named = |field: &str, body: &str| {
        let site = format!(
            "package b;\n\npublic class Site {{\n{field}\n    public static boolean own(String name) {{\n{body}\n    }}\n}}\n"
        );
        is_named_by("src/main/java/b/Site.java", &site)
    };
    let one = "    private static final String ONE = \"a.Gate\";";
    let set = "    private static final Set<String> ALL = Set.of(\"a.Gate\", \"x\");";
    let list = "    private static final String[] ALL = {\n        \"a.Gate\",\n        \"b.Yard.Fence\",\n    };";
    let none = [
        ("", "return name.equals(\"a.Gate\");"),
        ("", "return \"a.Gate\".equals(name);"),
        ("", "return name.startsWith(\"a/Gate\", 2);"),
        (
            one,
            "return name.startsWith(ONE) && name.length() == Site.ONE.length();",
        ),
        (set, "return ALL.contains(name);"),
        (
            list,
            "for (String own : ALL) { if (name.startsWith(own) && (name.length() == own.length() || name.charAt(own.length()) == '$')) return true; } return false;",
        ),
        (
            list,
            "for (final String own : ALL) if (own.equals(name)) return true; return false;",
        ),
    ];
    for (field, body) in none {
        assert!(!is_named(field, body), "{field} {body}");
    }

    let is_one = "return name.equals(ONE);";
    let open = one.replace("private ", "");
    let marked = one.replace("private", "@Value private");
    let not_final = one.replace("final ", "");
    let longer = one.replace(";", " + \".Key\";");
    let some = [
        ("", "return is(name, \"a.Gate\");"),
        ("", "return name.equals(\"a.Gate\" + name);"),
        ("", "return name.replace(\"a.Gate\", \"x\").isEmpty();"),
        // What was compared with it is loaded, or can be.
        (
            "",
            "if (name.equals(\"a.Gate\")) Class.forName(name); return true;",
        ),
        (
            list,
            "for (String own : ALL) if (own.equals(name)) mine.loadClass(name); return true;",
        ),
        (one, "if (name.equals(ONE)) hand(ONE); return true;"),
        // Others can use it, or give it another value.
        (&open, is_one),
        (&marked, is_one),
        (&not_final, is_one),
        (&longer, is_one),
        (list, "for (String own : ALL) { hand(own); } return true;"),
        (
            list,
            "for (String own : ALL) if (own.equals(name)) hand(own); return true;",
        ),
        (
            list,
            "for (String own : ALL) { is(own.equals(name)); } return hand(ALL[0]);",
        ),
        (list, "return hand(ALL);"),
        (set, "ALL.forEach(Site::hand); return true;"),
    ];
    for (field, body) in some {
        assert!(is_named(field, body), "{field} {body}");
    }
    // Where a test compares with it, the type is likely what has just run.
    let body = "@Test void it() { assertTrue(name.equals(\"a.Gate\")); }";
    assert_eq!(meant(&GATES, "", body, &["a.Gate"]), ["a.Gate"]);
}

#[test]
fn a_kotlin_string_that_is_only_compared_names_no_type() {
    let is_named = |field: &str, body: &str| {
        let site = format!(
            "package b\n\nobject Site {{\n    val first = listOf(1)\n{field}\n    fun own(name: String): Boolean {{\n{body}\n    }}\n}}\n"
        );
        is_named_by("src/main/kotlin/b/Site.kt", &site)
    };
    let one = "    private const val ONE = \"a.Gate\"";
    let list = "    private val ALL = listOf(\"a.Gate\", \"x\")";
    let none = [
        ("", "return name == \"a.Gate\""),
        ("", "return \"a.Gate\" != name"),
        (one, "return name == ONE || name.startsWith(ONE)"),
        (list, "return ALL.contains(name)"),
        (
            list,
            "for (own in ALL) { if (name.startsWith(own)) return true }\nreturn false",
        ),
    ];
    for (field, body) in none {
        assert!(!is_named(field, body), "{field} {body}");
    }
    let marked = one.replace("private", "@Value(\"x\")\n    private");
    let longer = format!("{list}\n        .map {{ hand(it) }}");
    let some = [
        ("", "return hand(\"a.Gate\")"),
        ("", "val name = \"a.Gate\"\nreturn hand(name)"),
        ("", "return name == \"a.Gate\" + name"),
        (one, "return name == ONE && hand(\"$ONE\")"),
        (one, "return name == ONE && hand(\"x ${ONE}\")"),
        (
            list,
            "for (own in ALL) { if (name == own) hand(\"$own\") }\nreturn false",
        ),
        (list, "return hand(ALL)"),
        (&marked, "return name == ONE"),
        (&longer, "return ALL.contains(name)"),
    ];
    for (field, body) in some {
        assert!(is_named(field, body), "{field} {body}");
    }
}

/// Many constants, and many loops over one, take no longer than the file is.
#[test]
fn many_loops_over_a_list_of_strings_do_not_multiply() {
    let loops = "for (String own : ALL) { is(own.equals(name)); ".repeat(20_000);
    let deep = format!("{loops}{}", "}".repeat(20_000));
    let fields: String = (0..20_000)
        .map(|i| format!("private static final String F{i} = \"a.Gate\";\nboolean m{i}() {{ return name.equals(F{i}); }}\n"))
        .collect();
    let site = format!(
        "package b;\n\nclass Site {{\nprivate static final String[] ALL = {{ \"a.Gate\" }};\n{fields}void it() {{ {deep} }}\n}}\n"
    );
    let started = std::time::Instant::now();
    indexed(&[("src/main/java/b/Site.java", &site)]);
    let took = started.elapsed();
    assert!(took.as_secs() < 60, "{took:?}");

    // As many classes that each have a constant of the same name.
    let classes: String = (0..200_000)
        .map(|i| format!("class C{i} {{ private static final String F = \"a.Gate\"; }}\n"))
        .collect();
    let started = std::time::Instant::now();
    indexed(&[(
        "src/main/java/b/Sites.java",
        &format!("package b;\n\n{classes}"),
    )]);
    let took = started.elapsed();
    assert!(took.as_secs() < 60, "{took:?}");
}

/// Nothing is called on a type that only a string names, so what its methods give is not what
/// the calls beside it give.
#[test]
fn nothing_is_called_on_what_a_string_names() {
    let files = [
        (
            "src/main/java/a/Gate.java",
            "package a;\n\npublic class Gate {\n    public Lock open() { return null; }\n}\n",
        ),
        (
            "src/main/java/a/Lock.java",
            "package a;\n\npublic class Lock {}\n",
        ),
    ];
    let of = ["a.Gate", "a.Lock"];
    let by_string = "@Test void it() { load(\"a.Gate\"); door.open(); }";
    assert_eq!(meant(&files, "", by_string, &of), ["a.Gate"]);
    let by_name = "@Test void it() { new a.Gate().open(); }";
    assert_eq!(meant(&files, "", by_name, &of), of);
}

/// What a type inherits has a name in it, and one of its own package needs no import.
#[test]
fn a_name_means_what_the_types_around_it_have() {
    let mut files = GATES.to_vec();
    files.extend([
        (
            "src/test/java/c/Gate.java",
            "package c;\n\nclass Gate {}\n",
        ),
        (
            "src/test/java/c/YardTest.java",
            "package c;\n\nclass YardTest extends b.Iron {\n    @Test void inherits() { new Gate(); }\n\n    @Nested\n    class Inside {\n        @Test void too() { new Gate(); }\n    }\n}\n",
        ),
        (
            "src/test/java/c/OwnTest.java",
            "package c;\n\nimport b.*;\n\nclass OwnTest {\n    @Test void own() { new Gate(); }\n}\n",
        ),
        (
            "src/test/java/c/HelperTest.java",
            "package c;\n\nimport a.Gate;\n\nclass HelperTest {\n    @Test void helped() { help(); }\n    static class Helper {\n        static class Lock {}\n        static void help() { new Lock(); }\n    }\n}\n",
        ),
        (
            "src/main/java/a/Lock.java",
            "package a;\n\nclass Lock {}\n",
        ),
    ]);
    let index = indexed(&files);
    let tests = |of: &str| selected(&index, of, 1);
    let inherits = ["c.YardTest.Inside::too", "c.YardTest::inherits"];
    assert_eq!(tests("b.Yard.Gate"), inherits);
    assert!(tests("c.Gate").contains(&"c.OwnTest::own".to_string()));
    assert_eq!(tests("c.HelperTest.Helper.Lock"), ["c.HelperTest::helped"]);
    for other in ["a.Gate", "a.Lock", "d.e.Gate"] {
        assert!(tests(other).is_empty(), "{other}");
    }
}

/// What a call gives is named in the file that declares it, with the imports of that one.
#[test]
fn what_a_call_gives_is_a_name_in_another_file() {
    let index = indexed(&[
        (
            "src/main/java/a/Door.java",
            "package a;\n\nimport x.Report;\n\npublic class Door {\n    public Report check() { return null; }\n    public y.Verdict judge() { return null; }\n    public Lock lock() { return null; }\n    public static class Lock {}\n}\n",
        ),
        (
            "src/main/java/x/Report.java",
            "package x;\n\npublic class Report {}\n",
        ),
        (
            "src/main/java/y/Report.java",
            "package y;\n\npublic class Report {}\n",
        ),
        (
            "src/main/java/x/Verdict.java",
            "package x;\n\npublic class Verdict {}\n",
        ),
        (
            "src/main/java/y/Verdict.java",
            "package y;\n\npublic class Verdict {}\n",
        ),
        (
            "src/main/java/y/Lock.java",
            "package y;\n\npublic class Lock {}\n",
        ),
        (
            "src/test/java/c/DoorTest.java",
            "package c;\n\nimport a.Door;\nimport y.*;\n\nclass DoorTest {\n    @Test void checks() { new Door().check(); }\n    @Test void judges() { new Door().judge(); }\n    @Test void locks() { new Door().lock(); }\n}\n",
        ),
    ]);
    let cases: [(&str, &[&str]); 6] = [
        ("x.Report", &["c.DoorTest::checks"]),
        ("y.Report", &[]),
        ("x.Verdict", &[]),
        ("y.Verdict", &["c.DoorTest::judges"]),
        ("a.Door.Lock", &["c.DoorTest::locks"]),
        ("y.Lock", &[]),
    ];
    for (of, expected) in cases {
        assert_eq!(selected(&index, of, 1), expected, "{of}");
    }
}

/// A class extends one type and not each of that name, and is injected with one.
#[test]
fn a_type_above_is_one_type() {
    let index = indexed(&[
        (
            "src/main/java/a/Handler.java",
            "package a;\n\npublic interface Handler {}\n",
        ),
        (
            "src/main/java/b/Handler.java",
            "package b;\n\npublic interface Handler {}\n",
        ),
        (
            "src/main/java/b/Runnable.java",
            "package b;\n\npublic interface Runnable {}\n",
        ),
        (
            "src/main/java/c/Open.java",
            "package c;\n\nimport a.Handler;\n\npublic class Open implements Handler, Runnable, java.io.Closeable {}\n",
        ),
        (
            "src/main/java/c/Shut.java",
            "package c;\n\npublic class Shut implements b.Handler {}\n",
        ),
        (
            "src/main/java/d/Desk.java",
            "package d;\n\nimport b.Handler;\n\n@Component\npublic class Desk {\n    @Autowired private Handler handler;\n}\n",
        ),
        (
            "src/test/java/d/DeskTest.java",
            "package d;\n\nclass DeskTest {\n    @Test void stands() { new Desk(); }\n}\n",
        ),
    ]);
    let sorted = |mut names: Vec<String>| {
        names.sort();
        names
    };
    assert_eq!(sorted(index.get_implementors("a.Handler")), ["c.Open"]);
    assert_eq!(sorted(index.get_implementors("b.Handler")), ["c.Shut"]);
    assert!(index.get_implementors("b.Runnable").is_empty());
    // A name on its own stands for all that have it.
    assert_eq!(
        sorted(index.get_implementors("Handler")),
        ["c.Open", "c.Shut"]
    );
    let above = sorted(index.get_supertypes("c.Open"));
    assert!(above.contains(&"a.Handler".to_string()), "{above:?}");
    assert!(
        above.contains(&"java.io.Closeable".to_string()),
        "{above:?}"
    );
    // What implements the one that is injected can be behind it.
    let test = ["d.DeskTest::stands"];
    assert_eq!(Vec::from_iter(index.tests_reaching(["c.Shut"])), test);
    assert!(index.tests_reaching(["c.Open"]).is_empty());
}

/// What is injected is known by a type from outside the tree as well, however each of the
/// two files brings it in, and also when a type of the tree has the same last name.
#[test]
fn a_type_from_outside_joins_who_has_it_with_who_wants_it() {
    let index = indexed(&[
        (
            "src/main/java/z/Clock.java",
            "package z;\n\npublic class Clock {}\n",
        ),
        (
            "src/main/java/a/Quartz.java",
            "package a;\n\nimport java.time.*;\n\npublic class Quartz extends Clock {}\n",
        ),
        (
            "src/main/java/b/Desk.java",
            "package b;\n\nimport java.time.Clock;\n\n@Component\npublic class Desk {\n    @Autowired private Clock clock;\n}\n",
        ),
        (
            "src/test/java/b/DeskTest.java",
            "package b;\n\nclass DeskTest {\n    @Test void ticks() { new Desk(); }\n}\n",
        ),
    ]);
    let test = ["b.DeskTest::ticks"];
    assert_eq!(Vec::from_iter(index.tests_reaching(["a.Quartz"])), test);
    assert!(index.tests_reaching(["z.Clock"]).is_empty());
}

/// Two types of one name in two types of one package were one symbol.
#[test]
fn the_key_of_a_nested_type_has_the_types_around_it() {
    let index = indexed(&[
        (
            "src/main/java/a/Door.java",
            "package a;\n\npublic class Door {\n    public static class Builder {\n        Builder() {}\n        Door build() { return null; }\n        static class Step { void go() {} }\n    }\n}\n",
        ),
        (
            "src/main/java/a/Gate.java",
            "package a;\n\npublic class Gate {\n    public static class Builder {\n        Gate build() { return null; }\n    }\n}\n",
        ),
        (
            "src/main/kotlin/a/Shop.kt",
            "package a\n\nclass Shop {\n    companion object {\n        fun open() = Shop()\n        class Sign\n    }\n    object Till { fun count() = 1 }\n}\n",
        ),
        (
            "src/main/scala/a/Yard.scala",
            "package a\n\nobject Yard {\n  case class Fence(height: Int)\n  class Post { def stand() = 1 }\n}\n",
        ),
    ]);
    let keys = index.symbol_paths();
    for key in [
        "a.Door.Builder",
        "a.Door.Builder::Builder",
        "a.Door.Builder::build",
        "a.Door.Builder.Step::go",
        "a.Gate.Builder::build",
        "a.Shop::open",
        "a.Shop.Sign",
        "a.Shop.Till::count",
        "a.Yard.Fence",
        "a.Yard.Post::stand",
    ] {
        assert!(keys.iter().any(|k| k == key), "{key} is not in {keys:?}");
    }
    assert!(!keys.iter().any(|key| key.starts_with("a.Builder")));
    // The last part of a key is enough to ask for it, as long as only one has it.
    let step = index.get_symbol("Step::go").expect("one of that name");
    assert_eq!(step.symbol_path, "a.Door.Builder.Step::go");
    assert_eq!(index.candidates_for("Builder::build").len(), 2);
}

const SHAPES: [(&str, &str); 3] = [
    (
        "src/main/kotlin/a/Shapes.kt",
        "package a\n\nsealed class Shape {\n    class Circle : Shape()\n    companion object {\n        class Unit\n    }\n}\n\nclass Circle\n",
    ),
    (
        "src/main/kotlin/b/Circle.kt",
        "package b\n\nclass Circle\n\nclass Shape {\n    class Circle\n}\n",
    ),
    (
        "src/main/kotlin/b/Bent.kt",
        "package b\n\nopen class Bent : a.Shape()\n",
    ),
];

#[test]
fn a_name_means_what_kotlin_lets_it_mean() {
    let of = ["a.Circle", "a.Shape.Circle", "b.Circle", "b.Shape.Circle"];
    let cases: [(&str, &str, &str, &[&str]); 8] = [
        ("an import", "import a.Circle", "Circle()", &["a.Circle"]),
        (
            "another name",
            "import b.Circle as Round",
            "Round()",
            &["b.Circle"],
        ),
        (
            "another name leaves the first",
            "import b.Circle as Round",
            "Circle()",
            &[],
        ),
        ("a star", "import b.*", "Circle()", &["b.Circle"]),
        (
            "the type around it",
            "import a.Shape",
            "Shape.Circle()",
            &["a.Shape.Circle"],
        ),
        (
            "all of its name",
            "",
            "a.Shape.Circle()",
            &["a.Shape.Circle"],
        ),
        (
            "a type from elsewhere",
            "import org.other.Circle",
            "Circle()",
            &[],
        ),
        (
            "all that is in a type",
            "import b.Shape.*",
            "Circle()",
            &["b.Shape.Circle"],
        ),
    ];
    for (how, import, code, expected) in cases {
        let source = format!(
            "package c\n\n{import}\n\nclass NamesTest {{\n    @Test\n    fun it() {{ check({code}) }}\n}}\n"
        );
        let mut files = SHAPES.to_vec();
        files.push(("src/test/kotlin/c/NamesTest.kt", &source));
        let index = indexed(&files);
        let is_meant = |of: &&&str| !selected(&index, of, 1).is_empty();
        let found: Vec<&&str> = of.iter().filter(is_meant).collect();
        assert_eq!(found, expected.iter().collect::<Vec<_>>(), "{how}");
    }
}

/// In Scala an import can start from where it stands, and a package has what is in those
/// around it. Where none of the rules here find a name, it means all that have it.
#[test]
fn a_name_means_what_scala_lets_it_mean() {
    let files = [
        (
            "src/main/scala/a/Gate.scala",
            "package a\n\nclass Gate\n\nobject Gates {\n  class Lock\n}\n",
        ),
        (
            "src/main/scala/a/model/User.scala",
            "package a.model\n\nclass User\nclass Gate\n",
        ),
        (
            "src/main/scala/b/User.scala",
            "package b\n\nclass User\nclass Gate\n",
        ),
    ];
    let of = [
        "a.Gate",
        "a.Gates.Lock",
        "a.model.User",
        "a.model.Gate",
        "b.User",
        "b.Gate",
    ];
    let cases: [(&str, &str, &str, &str, &[&str]); 9] = [
        (
            "an import",
            "package c",
            "import b.User",
            "new User",
            &["b.User"],
        ),
        ("a star", "package c", "import b._", "new User", &["b.User"]),
        (
            "a star of Scala 3",
            "package c",
            "import b.*",
            "new User",
            &["b.User"],
        ),
        (
            "another name",
            "package c",
            "import b.{User => Person}",
            "new Person",
            &["b.User"],
        ),
        (
            "a package around it",
            "package a\npackage core",
            "",
            "new Gate",
            &["a.Gate"],
        ),
        (
            "an import from where it is",
            "package a\npackage core",
            "import model.User",
            "new User",
            &["a.model.User"],
        ),
        (
            "a package that is imported",
            "package c",
            "import a.model",
            "new model.User",
            &["a.model.User"],
        ),
        (
            "what an object has",
            "package c",
            "import a.Gates._",
            "new Lock",
            &["a.Gates.Lock"],
        ),
        (
            "a value that has it",
            "package c",
            "",
            "new User",
            &["a.model.User", "b.User"],
        ),
    ];
    for (how, package, import, code, expected) in cases {
        let source = format!(
            "{package}\n\n{import}\n\nclass NamesTest {{\n  @Test def it() = {{ check({code}) }}\n}}\n"
        );
        let mut files = files.to_vec();
        files.push(("src/test/scala/c/NamesTest.scala", &source));
        let index = indexed(&files);
        let is_meant = |of: &&&str| !selected(&index, of, 1).is_empty();
        let found: Vec<&&str> = of.iter().filter(is_meant).collect();
        assert_eq!(found, expected.iter().collect::<Vec<_>>(), "{how}");
    }
}

/// `import module` brings all packages of a module, and no file here says which those are.
#[test]
fn a_name_from_a_module_can_be_any_of_that_name() {
    let index = indexed(&[
        (
            "src/main/java/a/Gate.java",
            "package a;\n\npublic class Gate {}\n",
        ),
        (
            "src/main/java/b/Door.java",
            "package b;\n\npublic class Door {}\n",
        ),
        (
            "src/test/java/c/NamesTest.java",
            "package c;\n\nimport module my.gates;\nimport org.other.Door;\n\nclass NamesTest {\n    @Test void it() { new Gate(); new Door(); }\n}\n",
        ),
    ]);
    assert_eq!(selected(&index, "a.Gate", 1), ["c.NamesTest::it"]);
    assert!(selected(&index, "b.Door", 1).is_empty());
}

/// A service file writes the name that the JVM has for a type in another.
#[test]
fn a_service_is_found_by_all_of_its_name() {
    let index = indexed(&[
        (
            "src/main/java/a/Codecs.java",
            "package a;\n\npublic class Codecs {\n    public interface Codec {}\n    static class Plain implements Codec {}\n    static Object load() { return ServiceLoader.load(Codec.class); }\n}\n",
        ),
        (
            "src/main/java/b/Plain.java",
            "package b;\n\npublic class Plain {}\n",
        ),
        (
            "src/test/java/a/CodecsTest.java",
            "package a;\n\nclass CodecsTest {\n    @Test void loads() { Codecs.load(); }\n}\n",
        ),
        (
            "src/test/java/a/OtherTest.java",
            "package a;\n\nclass OtherTest {\n    @Test void other() { check(1); }\n}\n",
        ),
    ]);
    index.provides("a.Codecs$Codec", ["a.Codecs$Plain"]);
    let tests = index.tests_reaching(["a.Codecs.Plain"]);
    assert_eq!(Vec::from_iter(tests), ["a.CodecsTest::loads"]);
    assert!(index.tests_reaching(["b.Plain"]).is_empty());
}

/// An edit that brings in a type of the same name changes what the others mean by it.
#[test]
fn a_type_that_is_new_takes_over_its_name() {
    let test = (
        "src/test/java/b/NamesTest.java",
        "package b;\n\nimport a.*;\n\nclass NamesTest {\n    @Test void it() { new Gate(); }\n}\n",
    );
    let gate = (
        "src/main/java/a/Gate.java",
        "package a;\n\npublic class Gate {}\n",
    );
    let own = ("src/main/java/b/Gate.java", "package b;\n\nclass Gate {}\n");
    let before = indexed(&[test, gate]);
    assert_eq!(selected(&before, "a.Gate", 1), ["b.NamesTest::it"]);
    let after = indexed(&[test, gate, own]);
    assert_eq!(selected(&after, "b.Gate", 1), ["b.NamesTest::it"]);
    assert!(
        after
            .differs_from(&before)
            .contains(&"b.NamesTest::it".to_string())
    );
}

/// Many types of one name in one file, and many who mention it.
#[test]
fn many_types_of_one_name_are_not_kept_for_each_who_mentions_it() {
    const MANY: usize = 2_000;
    let types: String = (0..MANY)
        .map(|i| format!("    static class T{i} {{ static class Key {{}} void m{i}() {{ new Key(); all(); }} }}\n"))
        .collect();
    let calls: String = (0..MANY).map(|i| format!("m{i}(); ")).collect();
    let index = indexed(&[(
        "src/test/java/a/AllTest.java",
        &format!(
            "package a;\n\nclass AllTest {{\n{types}    static void all() {{ {calls} }}\n    @Test void it() {{ all(); }}\n}}\n"
        ),
    )]);
    let kept: usize = index
        .list_symbols()
        .iter()
        .map(|n| n.dependencies.len())
        .sum();
    assert!(kept < 5_000_000, "{kept} dependencies");
    for i in [0, MANY / 2, MANY - 1] {
        let key = format!("a.AllTest.T{i}.Key");
        assert!(!index.tests_reaching([key.as_str()]).is_empty(), "{key}");
    }
}

/// A hundred types for a name are kept. For each name of a long file they are not, and the
/// way to a test is there all the same.
#[test]
fn many_names_that_mean_many_types_do_not_multiply() {
    let count = |many: usize, one: &str, between: &str| {
        let all = (0..many).map(|i| one.replace('#', &i.to_string()));
        all.collect::<Vec<_>>().join(between)
    };
    let holders = |many: usize| {
        let holder = |i| format!("interface S{i} {{ {} }}\n", count(200, "class N# {}", " "));
        (0..many).map(holder).collect::<String>()
    };
    let nested = "class L0123456789 {\n".repeat(40);
    let shapes = [
        // What many methods mention.
        format!(
            "{}class AllTest implements {} {{\n{}\n@Test void it() {{ N7 last; }}\n}}",
            holders(100),
            count(100, "S#", ", "),
            count(
                500,
                &format!("void m() {{ {} }}", count(200, "N# a;", " ")),
                "\n"
            )
            .split("void m()")
            .enumerate()
            .map(|(i, part)| if i == 0 {
                part.into()
            } else {
                format!("void m{i}(){part}")
            })
            .collect::<String>(),
        ),
        // What is found in a type around them.
        format!(
            "class AllTest {{\n{}class T implements {} {{}}\n{}\n@Test void it() {{ T.N7 last; }}\n}}",
            holders(150),
            count(150, "S#", ", "),
            count(40_000, "class X# extends T.N7 {}", "\n"),
        ),
        // The keys of the types around them.
        format!(
            "{nested}{}\n@Test void it() {{ m7(); }}\n{}",
            count(60_000, "void m#() {}", "\n"),
            "}".repeat(40),
        ),
    ];
    let reached = ["a.S50.N7", "a.AllTest.S50.N7", "a.L0123456789"];
    let mut wrong = Vec::new();
    for (source, changed) in shapes.iter().zip(reached) {
        let source = format!("package a;\n\n{source}\n");
        let index = indexed(&[("src/test/java/a/AllTest.java", &source)]);
        let symbols = index.list_symbols();
        let names = symbols.iter().flat_map(|node| &node.dependencies);
        let room: usize = names.map(|name| name.len() + 24).sum();
        let is_reached = !index.tests_reaching([changed]).is_empty();
        if room > 200_000_000 || !is_reached {
            wrong.push((changed, room, is_reached));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");

    // What is extended is from outside, and has the name of a type that is not meant.
    let long = "l".repeat(200);
    let shapes = [
        count(3_000, "import a#.B;", "\n"),
        count(100, &format!("import {long}.a#.*;"), "\n"),
    ];
    for imports in shapes {
        let types = count(3_000, "class C# extends B {}", "\n");
        let index = indexed(&[
            ("p/All.java", &format!("package p;\n{imports}\n{types}\n")),
            ("q/B.java", "package q;\n\nclass B {}\n"),
        ]);
        let all = (0..3_000).flat_map(|i| index.get_supertypes(&format!("p.C{i}")));
        let room: usize = all.map(|name| name.len() + 24).sum();
        assert!(room < 40_000_000, "{room} bytes");
        assert!(!index.get_supertypes("p.C2999").is_empty());
    }
}

/// `@ExtendWith` on an annotation is for the tests that carry it. A listener that only asks for
/// the annotation runs none of that, and one such made each class of a project lead to every
/// test (#169).
#[test]
fn what_an_annotation_brings_is_for_who_carries_it() {
    let main = [
        (
            "src/main/java/a/Ext.java",
            "package a;\n\npublic class Ext implements Extension {\n    void start() { new Runner(); }\n}\n",
        ),
        (
            "src/main/java/a/Runner.java",
            "package a;\n\npublic class Runner {}\n",
        ),
        (
            "src/main/java/a/Limits.java",
            "package a;\n\npublic class Limits {\n    public static final int MOST = 3;\n}\n",
        ),
    ];
    let java = "package a.api;\n\nimport a.Ext;\nimport a.Limits;\nimport org.junit.jupiter.api.extension.ExtendWith;\n\n@Retention(RetentionPolicy.RUNTIME)\n@ExtendWith(Ext.class)\npublic @interface Checked {\n    int times() default Limits.MOST;\n    enum Mode { ALL }\n}\n";
    let kotlin = "package a.api\n\nimport a.Ext\nimport a.Limits\nimport org.junit.jupiter.api.extension.ExtendWith\n\n@Retention(AnnotationRetention.RUNTIME)\n@ExtendWith(Ext::class)\npublic annotation class Checked(val times: Int = Limits.MOST) {\n    enum class Mode { ALL }\n}\n";
    let deep = "package b;\n\n@a.api.Checked(times = 2)\npublic @interface Deep {}\n";

    // What carries it, however that is written.
    let in_java = [
        ("carried", "@Test @Checked void it() {}"),
        ("with a path", "@Test @a.api.Checked void it() {}"),
        ("by another one", "@Test @b.Deep void it() {}"),
        ("around", "@Nested @Checked class In { @Test void it() {} }"),
        (
            "on a field",
            "@Checked Object o = new Object();\n@Test void it() {}",
        ),
        (
            "on a type",
            "@Test void it() { List<@Checked String> all; }",
        ),
        (
            "on a class it uses",
            "@Test void it() { new Used(); }\n@Checked static class Used {}",
        ),
        (
            "its own",
            "@ExtendWith(a.Ext.class) @interface Own {}\n@Test @Own void it() {}",
        ),
        (
            "read from it",
            "@Test void it() { start(Checked.class.getAnnotation(ExtendWith.class)); }",
        ),
        (
            "looked for on it",
            "@Test void it() { start(findAnnotation(Checked.class, ExtendWith.class)); }",
        ),
        ("handed on", "@Test void it() { start(Checked.class); }"),
        (
            "kept",
            "@Test void it() { Class<?> c = Checked.class; start(c); }",
        ),
        (
            "read from what has it",
            "@Test void it() { start(m.getAnnotation(Checked.class).annotationType()); }",
        ),
        (
            "by a string",
            "@Test void it() { load(\"a.api.Checked\"); }",
        ),
    ];
    let not_in_java = [
        (
            "asked for",
            "@Test void it() { isAnnotated(m, Checked.class); }",
        ),
        (
            "asked for with a path",
            "@Test void it() { findAnnotatedMethods(of(m, 1), a.api.Checked.class, TOP_DOWN); }",
        ),
        (
            "read",
            "@Test void it() { Checked one = m.getAnnotation(Checked.class); one.times(); }",
        ),
        ("a part of it", "@Test void it() { use(Checked.Mode.ALL); }"),
        (
            "its own",
            "@ExtendWith(a.Ext.class) @interface Own {}\n@Test void it() { isAnnotated(m, Own.class); }",
        ),
        (
            "another one asked for",
            "@Test void it() { isAnnotated(m, b.Deep.class); }",
        ),
    ];
    let in_kotlin = [
        ("carried", "@Test @Checked fun it() {}"),
        ("with a path", "@Test @a.api.Checked fun it() {}"),
        ("in a list", "@[Test Checked] fun it() {}"),
        (
            "for a field",
            "@field:Checked val o = Any()\n@Test fun it() {}",
        ),
        (
            "read from it",
            "@Test fun it() { start(Checked::class.java.getAnnotation(ExtendWith::class.java)) }",
        ),
    ];
    let not_in_kotlin = [
        (
            "asked for",
            "@Test fun it() { isAnnotated(m, Checked::class.java) }",
        ),
        (
            "asked for as it is",
            "@Test fun it() { isAnnotated(m, Checked::class) }",
        ),
    ];
    let checks = |checked: (&str, &str), test: (&str, &str), how: &str, has_it: bool| {
        let mut files = main.to_vec();
        files.extend([checked, ("src/main/java/b/Deep.java", deep), test]);
        let index = indexed(&files);
        let is_selected = |of: &str, depth: usize| !selected(&index, of, depth).is_empty();
        let how = format!("{how} in {}", test.0);
        assert_eq!(is_selected("a.Ext", 1), has_it, "{how}");
        for of in ["a.Ext", "a.Runner", "a.Ext::start"] {
            assert_eq!(!index.tests_reaching([of]).is_empty(), has_it, "{of} {how}");
        }
        // What is in the annotation itself is for whoever has to do with it.
        if !how.starts_with("its own") {
            let count = index.tests_reaching(["a.Limits"]).len();
            assert_eq!(count, 1, "{how}");
        }
    };
    let checked_java = ("src/main/java/a/api/Checked.java", java);
    let checked_kotlin = ("src/main/kotlin/a/api/Checked.kt", kotlin);
    for checked in [checked_java, checked_kotlin] {
        let all = in_java.map(|it| (it, true)).into_iter();
        for ((how, body), has_it) in all.chain(not_in_java.map(|it| (it, false))) {
            let test = format!(
                "package c;\n\nimport a.api.Checked;\nimport org.junit.jupiter.api.extension.ExtendWith;\n\nclass ItTest {{\n{body}\n}}\n"
            );
            checks(checked, ("src/test/java/c/ItTest.java", &test), how, has_it);
        }
        let all = in_kotlin.map(|it| (it, true)).into_iter();
        for ((how, body), has_it) in all.chain(not_in_kotlin.map(|it| (it, false))) {
            let test = format!(
                "package c\n\nimport a.api.Checked\nimport org.junit.jupiter.api.extension.ExtendWith\n\nclass ItTest {{\n{body}\n}}\n"
            );
            checks(checked, ("src/test/kotlin/c/ItTest.kt", &test), how, has_it);
        }
    }
}

/// One annotation can bring many classes, and many methods can carry many annotations. What is
/// too much to give to each is still on the way there.
#[test]
fn many_annotations_that_bring_much_do_not_multiply() {
    let brings = |name: &str, parts: std::ops::Range<usize>| {
        let parts: Vec<String> = parts.map(|i| format!("P{i}.class")).collect();
        format!(
            "@Import({{{}}})\n@interface {name} {{}}\n",
            parts.join(", ")
        )
    };
    let parts: String = (0..9_000).map(|i| format!("class P{i} {{}}\n")).collect();
    let small: String = (0..100)
        .map(|i| brings(&format!("S{i:03}"), i * 90..(i + 1) * 90))
        .collect();
    let carried: String = (0..100).map(|i| format!("@S{i:03} ")).collect();
    let methods: String = (0..1_000)
        .map(|i| format!("    @Test {carried}void t{i}() {{}}\n"))
        .collect();
    let index = indexed(&[
        ("a/P.java", &format!("package a;\n{parts}")),
        ("a/Small.java", &format!("package a;\n{small}")),
        (
            "a/Large.java",
            &format!("package a;\n{}", brings("Large", 0..150)),
        ),
        (
            "a/ManyTest.java",
            &format!("package a;\nclass ManyTest {{\n{methods}}}\n"),
        ),
        (
            "a/LargeTest.java",
            "package a;\nclass LargeTest {\n    @Test @Large void it() {}\n}\n",
        ),
    ]);
    let nodes = index.list_symbols();
    // All of it would be 9 million.
    let names: usize = nodes.iter().map(|node| node.dependencies.len()).sum();
    assert!(names < 3_500_000, "{names}");
    let large = nodes
        .iter()
        .find(|node| node.symbol_path == "a.LargeTest::it");
    assert!(large.unwrap().dependencies.len() < 100);
    assert_eq!(index.tests_reaching(["a.P149"]).len(), 1_001);
    assert_eq!(index.tests_reaching(["a.P0"]).len(), 1_001);
    assert_eq!(index.tests_reaching(["a.P8999"]).len(), 1_000);
}
