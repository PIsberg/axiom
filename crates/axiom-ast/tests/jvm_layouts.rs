//! Java, Kotlin and Scala written the ways that the line parser did not know.
//!
//! It wanted an annotation, a modifier and a brace where the commonest style has
//! them, and dropped the rest without a word: a parameterized test whose table
//! takes several lines, a package-private method, a Kotlin test with a sentence
//! for a name, and every method of a class whose brace is on the next line.

mod common;

use common::{indexed, kind, selected};

const GATE: &str = "package com.example;

public class Gate {
    private final int depth;

    public Gate(int depth) {
        this.depth = depth;
    }

    public boolean isOpen() {
        return depth > 0;
    }
}
";

#[test]
fn an_annotation_can_take_several_lines() {
    let index = indexed(&[
        ("src/main/java/com/example/Gate.java", GATE),
        (
            "src/test/java/com/example/GateTest.java",
            "package com.example;

class GateTest {
    @ParameterizedTest(name = \"{0} is {1}\")
    @CsvSource({
        \"1, true\",
        \"0, false\"
    })
    void opens(int depth, boolean open) {
        assertEquals(open, new Gate(depth).isOpen());
    }

    @RepeatedTest(3)
    void repeats() {
        new Gate(1).isOpen();
    }

    @org.junit.jupiter.api.Test
    void isNamedInFull() {
        new Gate(1).isOpen();
    }

    @TestFactory
    Stream<DynamicTest> makes() {
        return Stream.of(new Gate(1)).map(g -> dynamicTest(\"open\", g::isOpen));
    }

    @BeforeEach
    void open() {
        System.gc();
    }

    @TestConfiguration
    static class Beans {
        Gate gate() {
            return new Gate(1);
        }
    }
}
",
        ),
    ]);
    let of = |name: &str| kind(&index, &format!("com.example.GateTest::{name}"));
    for test in ["opens", "repeats", "isNamedInFull", "makes"] {
        assert_eq!(of(test).as_deref(), Some("test"), "{test}");
    }
    assert_ne!(of("open").as_deref(), Some("test"));
    let radius = selected(&index, "com.example.Gate", 1);
    for test in ["opens", "repeats", "isNamedInFull", "makes"] {
        let key = format!("com.example.GateTest::{test}");
        assert!(radius.contains(&key), "{test} is not in {radius:?}");
    }
}

/// A method needs no modifier, and what it returns can be anything.
#[test]
fn a_method_needs_no_modifier() {
    let source = "package com.example;

import java.util.*;

class Store<T extends Comparable<T>> {
    private final Map<String, List<T>> items = new HashMap<>();
    static final Comparator<String> ORDER = Comparator.naturalOrder();

    List<String> names() {
        return List.copyOf(items.keySet());
    }

    Map<String, List<T>> all() { return items; }

    <R> R with(Function<T, R> f) {
        return f.apply(null);
    }

    T[] array(int size) throws IOException {
        if (size > 0) {
            fill(size);
        } else if (size < 0) {
            throw new IOException(\"no\");
        }
        for (T item : list()) {
            use(item);
        }
        return null;
    }

    Gate copy(
            Gate other,
            int depth) {
        return new Gate(depth) {
            @Override
            public boolean isOpen() {
                return false;
            }
        };
    }

    int size;
}

interface Reads {
    Gate read(String name);

    default Gate first() {
        return read(\"a\");
    }
}

enum Level {
    LOW(1),
    HIGH(2) {
        @Override
        int weight() {
            return 3;
        }
    };

    private final int value;

    Level(int value) {
        this.value = value;
    }

    int weight() {
        return value;
    }
}

record Point(int x, int y) {
    Point {
        check(x);
    }

    Point moved(int by) {
        return new Point(x + by, y);
    }
}
";
    let index = indexed(&[("src/main/java/com/example/Store.java", source)]);
    let methods = |of: &str| -> Vec<String> {
        let prefix = format!("com.example.{of}::");
        let paths = index.symbol_paths().into_iter();
        paths
            .filter_map(|key| key.strip_prefix(&prefix).map(str::to_string))
            .collect()
    };
    assert_eq!(methods("Store"), ["all", "array", "copy", "names", "with"]);
    assert_eq!(methods("Reads"), ["first", "read"]);
    assert_eq!(methods("Level"), ["Level", "weight"]);
    assert_eq!(methods("Point"), ["moved"]);
    let owners: Vec<String> = index
        .symbol_paths()
        .into_iter()
        .filter(|key| !key.contains("::"))
        .collect();
    assert_eq!(
        owners,
        ["Level", "Point", "Reads", "Store"].map(|name| format!("com.example.{name}"))
    );
}

/// The brace on the line after, as many C# and older Java projects have it.
#[test]
fn a_brace_can_be_on_the_next_line() {
    let index = indexed(&[
        (
            "src/main/java/com/example/Gate.java",
            "package com.example;

public class Gate
    extends Door
    implements Opens
{
    private int depth;

    public Gate(int depth)
    {
        this.depth = depth;
    }

    public boolean isOpen()
    {
        if (depth > 0)
        {
            return true;
        }
        return false;
    }

    static class Lock
    {
        void turn()
        {
        }
    }

    int depth()
    {
        return depth;
    }
}
",
        ),
        (
            "src/test/java/com/example/GateTest.java",
            "package com.example;

public class GateTest
{
    @Test
    public void opens()
    {
        assertTrue(new Gate(1).isOpen());
    }
}
",
        ),
    ]);
    let of = |name: &str| kind(&index, &format!("com.example.{name}"));
    for method in ["Gate::isOpen", "Gate::depth"] {
        assert_eq!(of(method).as_deref(), Some("method"), "{method}");
    }
    assert!(
        index
            .symbol_paths()
            .iter()
            .any(|key| key.ends_with("Lock::turn")),
        "{:?}",
        index.symbol_paths()
    );
    assert_eq!(of("GateTest::opens").as_deref(), Some("test"));
    let mut parents = index.get_supertypes("Gate");
    parents.sort();
    assert_eq!(parents, ["Door", "Opens"]);
    assert!(
        selected(&index, "com.example.Gate", 1)
            .contains(&"com.example.GateTest::opens".to_string())
    );
}

/// Kotlin takes a sentence for a name, and its tests mostly have one.
#[test]
fn a_kotlin_test_can_be_named_by_a_sentence() {
    let index = indexed(&[
        (
            "src/main/kotlin/com/example/Gate.kt",
            "package com.example\n\nclass Gate(val depth: Int) {\n    fun isOpen(): Boolean = depth > 0\n}\n",
        ),
        (
            "src/test/kotlin/com/example/GateTest.kt",
            "package com.example

class GateTest {
    @Test
    fun `opens when it is deep`() {
        assertTrue(Gate(1).isOpen())
    }

    @ParameterizedTest
    @ValueSource(
        ints = [1, 2],
    )
    fun `stays open for a::b`(depth: Int) = assertTrue(Gate(depth).isOpen())

    private fun gate() = Gate(1)
}
",
        ),
    ]);
    let tests = [
        "com.example.GateTest::opens when it is deep",
        "com.example.GateTest::stays open for a:b",
    ];
    for test in tests {
        assert_eq!(kind(&index, test).as_deref(), Some("test"), "{test}");
    }
    let radius = selected(&index, "com.example.Gate", 1);
    for test in tests {
        assert!(
            radius.iter().any(|t| t == test),
            "{test} is not in {radius:?}"
        );
    }
}

/// What a class or a function is called in front of its name differs, and so does
/// where its header ends.
#[test]
fn a_kotlin_declaration_is_found_however_it_is_spelled() {
    let index = indexed(&[(
        "src/main/kotlin/com/example/Shapes.kt",
        "@file:JvmName(\"Shapes\")
package com.example

import com.other.Door as Gateway

data class Point(val x: Int, val y: Int) : Comparable<Point>, Shape by Base() {
    override fun compareTo(other: Point) = x - other.x
}

open class Base(
    val name: String = \"(\",
    private val door: Gateway,
) : Gateway(name),
    Shape {
    val size: Int
        get() = name.length

    private val listener = object : Listener {
        override fun heard() = Unit
    }

    init {
        fun local() = 1
    }

    companion object {
        fun of(name: String): Base = Base(name)
    }

    inner class Part {
        fun turn() {}
    }

    fun last() = name
}

sealed interface Shape
fun interface Opens { fun open(): Boolean }
annotation class Marked
enum class Level(val weight: Int) {
    LOW(1),
    HIGH(2) {
        override fun next() = LOW
    };

    open fun next() = HIGH
}
object Registry { fun add(shape: Shape) = shape }

fun Point.moved(by: Int) = copy(x = x + by)
fun <T : Any> List<T>.second(): T = this[1]
internal suspend inline fun <reified T> load(
    crossinline read: () -> T,
): T {
    return read()
}
infix fun Int.at(y: Int) = Point(this, y)
",
    )]);
    let mut found = index.symbol_paths();
    found.sort();
    let expected = [
        "Base",
        "Base.Part",
        "Base.Part::turn",
        "Base::last",
        "Base::of",
        "Level",
        "Level::next",
        "Marked",
        "Opens",
        "Opens::open",
        "Point",
        "Point::compareTo",
        "Registry",
        "Registry::add",
        "Shape",
        "Shapes::at",
        "Shapes::load",
        "Shapes::moved",
        "Shapes::second",
    ];
    assert_eq!(found, expected.map(|name| format!("com.example.{name}")));
    let parents = |name: &str| {
        let mut parents = index.get_supertypes(name);
        parents.sort();
        parents
    };
    assert_eq!(parents("Point"), ["Comparable", "com.example.Shape"]);
    assert_eq!(parents("Base"), ["Gateway", "com.example.Shape"]);
}

/// With braces, and with the indentation that Scala 3 takes in their place.
#[test]
fn a_scala_declaration_is_found_however_it_is_spelled() {
    let index = indexed(&[(
        "src/main/scala/com/example/Shapes.scala",
        "package com.example
package shapes

import com.other.{Door, Gate}

sealed trait Shape extends Product with Serializable {
  def area: Double
  def scaled(by: Double)(implicit ctx: Context): Shape
}

final case class Square(side: Double) extends Shape with Ordered[Square] {
  def area: Double = side * side
  override def scaled(by: Double)(implicit ctx: Context): Shape = {
    def helper(x: Double) = x * by
    copy(helper(side))
  }
  private[shapes] def +(other: Square): Square = Square(side + other.side)
  def last = side
}

case object Nothing extends Shape {
  val area = 0.0
  def scaled(by: Double)(implicit ctx: Context) = this
}

implicit class Wide(val shape: Shape) extends AnyVal { def wide: Boolean = shape.area > 1 }

object Indented:
  def first(x: Int): Int =
    val y = x + 1
    def nested(z: Int) = z
    nested(y)

  class Inner(val a: Int) extends Shape:
    def area = a.toDouble

  def second = first(1)

enum Color(val rgb: Int):
  case Red extends Color(1)
  case Green extends Color(2)
  def shown = rgb.toHexString

extension (shape: Shape) def twice: Shape = shape

def top() = 1
",
    )]);
    let mut found = index.symbol_paths();
    found.sort();
    let expected = [
        "Color",
        "Color::shown",
        "Indented",
        "Indented.Inner",
        "Indented.Inner::area",
        "Indented::first",
        "Indented::second",
        "Nothing",
        "Nothing::scaled",
        "Shape",
        "Shape::area",
        "Shape::scaled",
        "Shapes::top",
        "Shapes::twice",
        "Square",
        "Square::area",
        "Square::last",
        "Square::scaled",
        "Wide",
        "Wide::wide",
    ];
    assert_eq!(
        found,
        expected.map(|name| format!("com.example.shapes.{name}"))
    );
    let mut parents = index.get_supertypes("Square");
    parents.sort();
    assert_eq!(parents, ["Ordered", "com.example.shapes.Shape"]);
}

/// ScalaTest and Kotest name a test by a text in a call, and run a whole class of
/// them. Without the class there would be no test to select at all.
#[test]
fn a_spec_is_a_test_and_its_base_is_not() {
    let index = indexed(&[
        (
            "src/main/scala/com/example/Gate.scala",
            "package com.example\n\nclass Gate {\n  def isOpen = true\n}\n",
        ),
        (
            "src/test/scala/com/example/GateSpec.scala",
            "package com.example

abstract class BaseSpec extends AnyFlatSpec

class GateSpec extends BaseSpec {
  \"a gate\" should \"open\" in { assert(new Gate().isOpen) }
}
",
        ),
    ]);
    let of = |name: &str| kind(&index, &format!("com.example.{name}"));
    assert_eq!(of("GateSpec").as_deref(), Some("test"));
    assert_eq!(of("BaseSpec").as_deref(), Some("class"));
    assert!(selected(&index, "com.example.Gate", 1).contains(&"com.example.GateSpec".to_string()));
}

/// What a symbol does can be on the line that declares it, and what a test is given
/// is above it.
#[test]
fn the_hash_covers_one_line_and_the_annotations() {
    let hash = |values: &str, body: &str| {
        let source = format!(
            "package a;\n\nclass GateTest {{\n    @ParameterizedTest\n    @ValueSource(ints = {values})\n    void opens(int depth) {{ {body}; }}\n\n    int other() {{ return 1; }}\n}}\n"
        );
        let index = indexed(&[("src/test/java/a/GateTest.java", &source)]);
        let of = |key: &str| index.get_symbol(key).expect(key);
        assert_eq!(of("a.GateTest::opens").source_range, (6, 6));
        assert_eq!(
            of("a.GateTest::opens").signature.as_deref(),
            Some("void opens(int depth)")
        );
        (of("a.GateTest::opens").hash, of("a.GateTest::other").hash)
    };
    let (opens, other) = hash("{1, 2}", "check(depth)");
    assert_ne!(hash("{1, 2}", "check(-depth)").0, opens);
    assert_ne!(hash("{1, 3}", "check(depth)").0, opens);
    assert_eq!(hash("{1, 3}", "check(-depth)").1, other);
}

/// A framework gives a class what its constructor asks for, and in Kotlin that is
/// in the header of the class.
#[test]
fn what_a_kotlin_class_is_given_leads_to_it() {
    let index = indexed(&[
        (
            "src/main/kotlin/a/Store.kt",
            "package a\n\ninterface Store {\n    fun all(): Int\n}\n\n@Repository\nclass DbStore : Store {\n    override fun all() = 1\n}\n",
        ),
        (
            "src/main/kotlin/b/Report.kt",
            "package b\n\n@Service\nclass Report(\n    @Qualifier(\"db\") private val store: a.Store,\n) {\n    fun total() = store.all()\n}\n",
        ),
        (
            "src/test/kotlin/b/ReportTest.kt",
            "package b\n\nclass ReportTest {\n    @Test\n    fun totals() {\n        check(Report(fake()).total() == 1)\n    }\n}\n",
        ),
    ]);
    let radius = selected(&index, "a.DbStore", 2);
    assert!(
        radius.contains(&"b.ReportTest::totals".to_string()),
        "{radius:?}"
    );
}

/// A write replaces a symbol up to its end, so one without an end is refused.
#[test]
fn a_body_that_does_not_close_has_no_end() {
    for (file, whole) in [
        (
            "src/A.java",
            "class A {\n    int size() {\n        return 1;\n    }\n\n    int last() {\n        return 2;\n    }\n}\n",
        ),
        (
            "src/A.kt",
            "class A {\n    fun size(): Int {\n        return 1\n    }\n\n    fun last(): Int {\n        return 2\n    }\n}\n",
        ),
    ] {
        let index = indexed(&[(file, whole)]);
        assert_eq!(index.locate_source("A::size", whole), Ok((1, 4)), "{file}");
        let broken = whole
            .replacen("1;\n    }", "1;", 1)
            .replacen("1\n    }", "1", 1);
        assert_ne!(whole, broken);
        let found = index.locate_source("A::size", &broken);
        assert!(found.is_err(), "{file}: {found:?}");
    }
}

/// Comments nest in Kotlin and Scala and not in Java, and a name between backticks
/// takes a backslash for what it is. Read otherwise, a quote in what is left over
/// opens a string that hides the code after it.
#[test]
fn a_comment_in_a_comment_and_a_backslash_in_a_name_hide_nothing() {
    let nested = "/* a /* b */ \" and ' */\n";
    let kotlin = format!("package a\n\n{nested}fun first() = \"x\"\n\nfun last() = 1\n");
    let index = indexed(&[("src/A.kt", &kotlin)]);
    assert_eq!(index.symbol_paths(), ["a.A::first", "a.A::last"]);

    let scala =
        format!("package a\n\n{nested}object B {{\n  def first = \"x\"\n  def last = 1\n}}\n");
    let index = indexed(&[("src/B.scala", &scala)]);
    assert_eq!(index.symbol_paths(), ["a.B", "a.B::first", "a.B::last"]);

    let java = "package a;\n\n/* a /* b */ class C {\n    String first() { return \"x\"; }\n}\n";
    let index = indexed(&[("src/C.java", java)]);
    assert_eq!(index.symbol_paths(), ["a.C", "a.C::first"]);

    let named =
        "package a\n\nfun `ends in \\`() = 1\n\nfun `and another`() = 2\n\nfun last() = 3\n";
    let index = indexed(&[("src/D.kt", named)]);
    assert_eq!(
        index.symbol_paths(),
        ["a.D::and another", "a.D::ends in \\", "a.D::last"]
    );
}
