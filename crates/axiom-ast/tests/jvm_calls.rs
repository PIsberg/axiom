//! Which tests a change to one method of Java selects.
//!
//! The graph goes by types, so each test that has a class was one for every method in it. In a
//! class with many users that is most of a suite for any line. Each case here has a test that is
//! left out now beside one that must never be.

mod common;

use axiom_ast::AstIndex;
use common::{Tree, indexed};

fn reaching(index: &AstIndex, symbol: &str) -> Vec<String> {
    index.tests_reaching([symbol]).into_iter().collect()
}

/// A file with this in the package `p`, and what JUnit is called by.
fn java(name: &str, code: &str) -> (String, String) {
    let place = match name.ends_with("Test") {
        true => "src/test/java/p",
        false => "src/main/java/p",
    };
    let imports = match name.ends_with("Test") {
        true => "import org.junit.jupiter.api.Test;\n",
        false => "",
    };
    (
        format!("{place}/{name}.java"),
        format!("package p;\n{imports}{code}\n"),
    )
}

fn tree(files: &[(String, String)]) -> AstIndex {
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    indexed(&files)
}

const GATE: &str = "public class Gate {
  private int turns = 0;
  public Gate() { turns = 1; }
  public void open() { turns++; }
  public void shut() { turns--; }
  public String toString() { return \"gate\"; }
}";

#[test]
fn a_method_is_for_who_says_its_name() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "Hall",
            "public class Hall {\n  public Gate gate() { return new Gate(); }\n}",
        ),
        java(
            "GateTest",
            "class GateTest {
  @Test void opens() { new Gate().open(); }
  @Test void shuts() { new Gate().shut(); }
  @Test void inAHall() { new Hall().gate().open(); }
  @Test void says() { new Gate().toString(); }
}",
        ),
    ]);
    let (opens, shuts) = ("p.GateTest::opens", "p.GateTest::shuts");
    let (hall, says) = ("p.GateTest::inAHall", "p.GateTest::says");
    assert_eq!(reaching(&index, "p.Gate::open"), [hall, opens]);
    assert_eq!(reaching(&index, "p.Gate::shut"), [shuts]);
    // Whoever has a gate can run these without a word of it, as `"" + gate` does.
    for name in ["p.Gate", "p.Gate::Gate", "p.Gate::toString"] {
        assert_eq!(reaching(&index, name), [hall, opens, says, shuts], "{name}");
    }
}

/// `open()` on a `Door` runs the one of a `Gate`, which the test does not have to mention.
#[test]
fn a_method_is_called_on_what_is_above_it() {
    let index = tree(&[
        java(
            "Door",
            "public interface Door {\n  void open();\n  void shut();\n}",
        ),
        java(
            "Gate",
            "public class Gate implements Door {\n  public void open() {}\n  public void shut() {}\n}",
        ),
        java(
            "Doors",
            "public class Doors {\n  public static Door any() { return new Gate(); }\n}",
        ),
        java(
            "DoorTest",
            "class DoorTest {
  @Test void opens() { Doors.any().open(); }
  @Test void shuts() { Door door = Doors.any(); door.shut(); }
}",
        ),
    ]);
    assert_eq!(reaching(&index, "p.Gate::open"), ["p.DoorTest::opens"]);
    assert_eq!(reaching(&index, "p.Gate::shut"), ["p.DoorTest::shuts"]);
}

/// What a type from outside can call is for all who have the class, also when a test calls it
/// itself. Of some types of the JDK it is known what that is.
#[test]
fn what_is_called_from_outside_of_the_tree() {
    let uses = "class JobTest {
  @Test void runs() { new Thread(new Job()).start(); }
  @Test void runsIt() { new Job().run(); }
  @Test void stops() { new Job().stop(); }
  @Test void handles() { Bus.add(new Hook()); }
  @Test void handlesIt() { new Hook().handle(); }
  @Test void resets() { new Hook().reset(); }
  @Test void beans() { Bus.add(new Beans()); }
  @Test void makesIt() { new Beans().job(); }
  @Test void helps() { new Beans().help(); }
}";
    let index = tree(&[
        java(
            "Job",
            "public class Job implements Runnable {\n  public void run() {}\n  public void stop() {}\n}",
        ),
        java(
            "Hook",
            "import org.bus.Listener;\npublic class Hook extends Listener {\n  public void handle() {}\n  public void reset() {}\n}",
        ),
        java(
            "Beans",
            "import org.bus.Bean;\npublic class Beans {\n  @Bean public String job() { return null; }\n  public void help() {}\n}",
        ),
        java("JobTest", uses),
    ]);
    let of = |name: &str| format!("p.JobTest::{name}");
    assert_eq!(
        reaching(&index, "p.Job::run"),
        [of("runs"), of("runsIt"), of("stops")]
    );
    assert_eq!(reaching(&index, "p.Job::stop"), [of("stops")]);
    // What a `Listener` has is not known, so that can be any method.
    for name in ["p.Hook::handle", "p.Hook::reset"] {
        assert_eq!(
            reaching(&index, name),
            [of("handles"), of("handlesIt"), of("resets")],
            "{name}"
        );
    }
    // Who looks for an annotation does not say a name.
    assert_eq!(
        reaching(&index, "p.Beans::job"),
        [of("beans"), of("helps"), of("makesIt")]
    );
    assert_eq!(reaching(&index, "p.Beans::help"), [of("helps")]);
}

/// A name of the JDK is not always the JDK's. What `org.bus.Function` calls nobody knows here.
#[test]
fn a_type_from_outside_with_a_name_of_the_jdk() {
    let test = "class JobTest {
  @Test void hands() { Bus.add(new Job()); }
  @Test void calls() { new Job().handle(); }
}";
    let job = "public class Job implements Function<String, String> {
  public String apply(String it) { return it; }
  public void handle() {}
}";
    let (calls, hands) = ("p.JobTest::calls", "p.JobTest::hands");
    let selects = |imports: &str| {
        let index = tree(&[
            java("Job", &format!("{imports}\n{job}")),
            java("JobTest", test),
        ]);
        reaching(&index, "p.Job::handle")
    };
    assert_eq!(selects("import java.util.function.Function;"), [calls]);
    assert_eq!(
        selects("import java.util.*;\nimport java.util.function.*;"),
        [calls]
    );
    assert_eq!(selects("import org.bus.Function;"), [calls, hands]);
    assert_eq!(
        selects("import java.util.function.*;\nimport org.bus.*;"),
        [calls, hands]
    );
}

/// A method is found by a string, or without any name by who asks for all of them.
#[test]
fn a_method_that_is_looked_up() {
    let index = tree(&[
        java("Gate", GATE),
        java("Names", "public class Names {\n  static final String OPEN = \"open\";\n}"),
        java(
            "Calls",
            "public class Calls {
  static void named(Object on, String name) throws Exception { on.getClass().getMethod(name).invoke(on); }
  static void each(Object on) throws Exception {
    for (var one : on.getClass().getDeclaredMethods()) one.invoke(on);
  }
}",
        ),
        java(
            "GateTest",
            "class GateTest {
  @Test void byName() throws Exception { Calls.named(new Gate(), \"open\"); }
  @Test void byAnother() throws Exception { Calls.named(new Gate(), Names.OPEN); }
  @Test void opens() { new Gate().open(); }
  @Test void all() throws Exception { Calls.each(new Gate()); }
  @Test void none() throws Exception { Calls.each(new Object()); }
  @Test void shuts() { new Gate().shut(); }
}",
        ),
    ]);
    let (all, by_name) = ("p.GateTest::all", "p.GateTest::byName");
    let (another, opens) = ("p.GateTest::byAnother", "p.GateTest::opens");
    let shuts = "p.GateTest::shuts";
    assert_eq!(
        reaching(&index, "p.Gate::open"),
        [all, another, by_name, opens]
    );
    assert_eq!(reaching(&index, "p.Gate::shut"), [all, shuts]);
}

/// What is in a class file, and in a source, is all methods of it. A test that compares those
/// calls none, so nothing that it says has the name of one.
#[test]
fn a_method_in_a_file_that_is_read_for_its_class() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "Code",
            "public class Code {
  static byte[] bytesOf(Class<?> of) { return of.getResourceAsStream(of.getSimpleName() + \".class\").readAllBytes(); }
  static String textOf(Class<?> of) { return Files.readString(Path.of(\"src\", of.getName().replace('.', '/') + \".java\")); }
  static boolean isSource(Path path) { return path.toString().endsWith(\".java\"); }
}",
        ),
        java(
            "GateTest",
            "class GateTest {
  @Test void asm() { new ClassReader(Gate.class.getName()); }
  @Test void bytes() { Gate.class.getResourceAsStream(\"Gate.class\"); }
  @Test void byHelper() { Code.bytesOf(Gate.class); }
  @Test void named() { log(Gate.class, \"is no .class\", Code.isSource(null)); }
  @Test void opens() { new Gate().open(); }
  @Test void source() { Code.textOf(Gate.class); }
  @Test void none() { Code.textOf(Object.class); }
}",
        ),
    ]);
    let all =
        ["asm", "byHelper", "bytes", "opens", "source"].map(|name| format!("p.GateTest::{name}"));
    assert_eq!(reaching(&index, "p.Gate::open"), all);
}

/// Whoever gives a class with tests to JUnit runs those, and says no name of one.
#[test]
fn a_test_that_another_test_runs() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "RunsTest",
            "class RunsTest {
  static class Above {
    static final Logger LOG = getLogger(Above.class);
    @Test void turns() { new Gate().open(); }
    @Test void isBeside() { }
  }
  static class Below extends Above {
    @Test void isBelow() { }
  }
  static class Around {
    @Nested class Within {
      @Test void turns() { new Gate().open(); }
    }
  }
  @Test void above() { run(selectClass(Above.class)); }
  @Test void below() { run(selectClass(Below.class)); }
  @Test void around() { run(selectClass(Around.class)); }
  @Test void none() { run(null); }
  void run(Object what) { EngineTestKit.engine(\"junit-jupiter\").selectors(what).execute(); }
}",
        ),
        java(
            "SuiteTest",
            "class SuiteTest {
  @Test void all() { helper(); }
  @Test void none() { }
  void helper() { LauncherFactory.create().execute(selectClass(\"p.RunsTest$Above\")); }
}",
        ),
    ]);
    let all = [
        "RunsTest.Above::turns",
        "RunsTest.Around.Within::turns",
        "RunsTest::above",
        "RunsTest::around",
        "RunsTest::below",
        "SuiteTest::all",
    ];
    assert_eq!(
        reaching(&index, "p.Gate::open"),
        all.map(|name| format!("p.{name}"))
    );
}

/// Somebody who reads the properties of objects does not say what they are called.
#[test]
fn a_getter_is_found_where_something_reads_properties() {
    let gate =
        "public class Gate {\n  public int getTurns() { return 1; }\n  public void open() {}\n}";
    let test = "class GateTest {
  @Test void turns() { new Gate().getTurns(); }
  @Test void writes() { Out.write(new Gate()); }
}";
    let out = "public class Out {\n  static void write(Object it) { new ObjectMapper().valueToTree(it); }\n}";
    let with = format!("import com.fasterxml.jackson.databind.ObjectMapper;\n{out}");
    let (turns, writes) = ("p.GateTest::turns", "p.GateTest::writes");

    let index = tree(&[java("Gate", gate), java("Out", out), java("GateTest", test)]);
    assert_eq!(reaching(&index, "p.Gate::getTurns"), [turns]);
    let index = tree(&[
        java("Gate", gate),
        java("Out", &with),
        java("GateTest", test),
    ]);
    assert_eq!(reaching(&index, "p.Gate::getTurns"), [turns, writes]);
}

/// `open()` alone is a call on `Gates` where a static import says so, and only there.
#[test]
fn a_method_with_a_static_import() {
    let gates =
        "public class Gates {\n  public static void open() {}\n  public static void shut() {}\n}";
    let test = "class GatesTest {\n  @Test void opens() { open(); }\n  @Test void waits() { Thread.yield(); }\n}";
    let named = format!("import static p.Gates.open;\n{test}");
    let all = format!("import static p.Gates.*;\n{test}");
    for test in [named, all] {
        let index = tree(&[java("Gates", gates), java("GatesTest", &test)]);
        assert_eq!(reaching(&index, "p.Gates::open"), ["p.GatesTest::opens"]);
    }
}

/// A file of Spring makes a class and calls its methods, and no code says so.
#[test]
fn what_a_file_without_a_parser_names() {
    let (_, gate) = java("Gate", GATE);
    let (_, hall) = java(
        "Hall",
        "public class Hall {
  Object made() { return new Gate(); }
  void load(String file) { new ClassPathXmlApplicationContext(file); }
}",
    );
    let (_, test) = java(
        "GateTest",
        "class GateTest {
  @Test void loads() { new Hall().load(\"gate.xml\"); }
  @Test void makes() { new Hall().made(); }
  @Test void opens() { new Gate().open(); }
  @Test void shuts() { new Gate().shut(); }
}",
    );
    let tree = Tree::of(&[
        ("src/main/java/p/Gate.java", &gate),
        ("src/main/java/p/Hall.java", &hall),
        ("src/test/java/p/GateTest.java", &test),
        // This names the class that a program starts with, and calls nothing in a test.
        ("build.gradle.kts", "application { mainClass = \"p.Gate\" }"),
        ("src/main/resources/gate.xml", "<beans/>"),
    ]);
    let index = tree.scan();
    let of = |name: &str| format!("p.GateTest::{name}");
    assert_eq!(reaching(&index, "p.Gate::shut"), [of("shuts")]);
    let who_has_one = [of("makes"), of("opens"), of("shuts")];
    assert_eq!(reaching(&index, "p.Gate"), who_has_one);

    // It is read again when it is another one, although no file with a symbol has changed.
    tree.write(
        "src/main/resources/gate.xml",
        "<beans><bean id='g' class='p.Gate' init-method='shut'/></beans>",
    );
    let all = [of("loads"), of("makes"), of("opens"), of("shuts")];
    for name in ["p.Gate", "p.Gate::Gate", "p.Gate::shut"] {
        assert_eq!(reaching(&index, name), all, "{name}");
    }
    assert_eq!(reaching(&index, "p.Gate::open"), [of("opens")]);

    // What is in one that is not read nobody knows, so it can have any name in it.
    let key = format!("-----BEGIN PRIVATE KEY-----\n{}\n", "Ab1".repeat(20));
    for text in [key, " ".repeat(9 << 20)] {
        tree.write("src/main/resources/gate.xml", &text);
        assert_eq!(reaching(&index, "p.Gate::open"), all);
    }
}

/// `ServiceLoader` makes an object of a class and calls what the service has.
#[test]
fn a_constructor_that_a_service_is_made_by() {
    let index = tree(&[
        java("Door", "public interface Door {\n  void open();\n}"),
        java(
            "Iron",
            "public class Iron implements Door {
  public Iron() {}
  public void open() {}
  public void rust() {}
}",
        ),
        (
            "src/main/java/module-info.java".to_string(),
            "module p {\n  provides p.Door with p.Iron;\n}".to_string(),
        ),
        java(
            "DoorTest",
            "class DoorTest {
  @Test void opens() { ServiceLoader.load(Door.class).findFirst().get().open(); }
}",
        ),
        java(
            "IronTest",
            "class IronTest {
  @Test void rusts() { new Iron().rust(); }
}",
        ),
    ]);
    let (opens, rusts) = ("p.DoorTest::opens", "p.IronTest::rusts");
    assert_eq!(reaching(&index, "p.Iron::Iron"), [opens, rusts]);
    assert_eq!(reaching(&index, "p.Iron::open"), [opens]);
    assert_eq!(reaching(&index, "p.Iron::rust"), [rusts]);
}

/// The tests of a class above run under the name of the one below.
#[test]
fn a_test_that_is_inherited() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "GateContractTest",
            "abstract class GateContractTest {
  abstract Gate gate();
  @Test void opens() { gate().open(); }
}",
        ),
        java(
            "RealGateTest",
            "class RealGateTest extends GateContractTest {
  Gate gate() { return new Gate(); }
  @Test void shuts() { gate().shut(); }
}",
        ),
    ]);
    let found = reaching(&index, "p.Gate::open");
    assert!(found.contains(&"p.RealGateTest".to_string()), "{found:?}");
    let found = reaching(&index, "p.GateContractTest::opens");
    assert!(found.contains(&"p.RealGateTest".to_string()), "{found:?}");
}

/// Tests in an order, or with one object for all, can go on from what the one before left there.
#[test]
fn a_test_that_goes_on_from_another() {
    let tests = "class GateTest {
  Gate gate = new Gate();
  @Test void opens() { gate.open(); }
  @Test void shuts() { gate.shut(); }
}";
    let (opens, shuts) = ("p.GateTest::opens", "p.GateTest::shuts");
    let selects = |marks: &str| {
        let index = tree(&[
            java("Gate", GATE),
            java("GateTest", &format!("{marks}\n{tests}")),
        ]);
        reaching(&index, "p.GateTest::opens")
    };
    assert_eq!(selects(""), [opens]);
    let marks = [
        "@TestMethodOrder(OrderAnnotation.class)",
        "@TestInstance(TestInstance.Lifecycle.PER_CLASS)",
        "@FixMethodOrder(MethodSorters.NAME_ASCENDING)",
    ];
    for marks in marks {
        assert_eq!(selects(marks), [opens, shuts], "{marks}");
    }
}

/// An extension runs for who carries the annotation that brings it, and no test names it.
#[test]
fn what_an_annotation_brings() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "Checks",
            "import org.junit.jupiter.api.extension.*;
public class Checks implements BeforeEachCallback {
  public void beforeEach(ExtensionContext context) { new Gate().open(); }
}",
        ),
        java(
            "Checked",
            "import org.junit.jupiter.api.extension.ExtendWith;\n@ExtendWith(Checks.class)\npublic @interface Checked {}",
        ),
        java(
            "HallTest",
            "@Checked\nclass HallTest {\n  @Test void stands() {}\n}",
        ),
        java(
            "YardTest",
            "class YardTest {
  @Test void lies() {}
  @Test void checks() { new Checks().beforeEach(null); }
}",
        ),
    ]);
    for name in ["p.Checks::beforeEach", "p.Gate::open"] {
        let both = ["p.HallTest::stands", "p.YardTest::checks"];
        assert_eq!(reaching(&index, name), both, "{name}");
    }
}

/// That nobody is seen to call a method is no reason to run nothing.
#[test]
fn a_method_that_nobody_seems_to_call() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "Dead",
            "public class Dead {\n  void leave(Gate gate) { gate.shut(); }\n}",
        ),
        java(
            "Yard",
            "public class Yard {\n  Gate gate() { return new Gate(); }\n  void sit() {}\n}",
        ),
        java(
            "YardTest",
            "class YardTest {
  @Test void gets() { new Yard().gate(); }
  @Test void sits() { new Yard().sit(); }
}",
        ),
    ]);
    // One calls it that no test gets to, so it is for whoever gets to a gate.
    assert_eq!(reaching(&index, "p.Gate::shut"), ["p.YardTest::gets"]);
    // And nobody at all.
    assert_eq!(reaching(&index, "p.Gate::open"), ["p.YardTest::gets"]);
}

/// Kotlin calls a getter without its name, so there whoever has the class counts.
#[test]
fn a_user_in_another_language_of_the_jvm() {
    let gate =
        "public class Gate {\n  public int getTurns() { return 1; }\n  public void open() {}\n}";
    let kotlin = "package p\nimport org.junit.jupiter.api.Test\nclass TurnsTest {\n  @Test fun turns() { Gate().turns }\n}\n";
    let index = tree(&[
        java("Gate", gate),
        java(
            "GateTest",
            "class GateTest {\n  @Test void opens() { new Gate().open(); }\n}",
        ),
        (
            "src/test/kotlin/p/TurnsTest.kt".to_string(),
            kotlin.to_string(),
        ),
    ]);
    assert_eq!(reaching(&index, "p.Gate::getTurns"), ["p.TurnsTest::turns"]);
}

/// What is next to a method calls it without a word about the class, and that can be the class
/// itself: the constructor of a record without its parameters is a part of that.
#[test]
fn a_method_that_is_called_from_its_own_class() {
    let cases = [
        (
            "a record",
            "record Gate(int a) {\n  Gate {\n    check();\n  }\n  static void check() {}\n}",
            "new Gate(1)",
        ),
        (
            "a block",
            "class Gate {\n  static {\n    check();\n  }\n  static void check() {}\n}",
            "new Gate()",
        ),
        (
            "a field",
            "class Gate {\n  int a = check();\n  static int check() { return 1; }\n}",
            "new Gate()",
        ),
        (
            "a method",
            "class Gate {\n  void go() { check(); }\n  void check() {}\n}",
            "new Gate().go()",
        ),
        (
            "a class in it",
            "class Gate {\n  static class Key {\n    void turn() { check(); }\n  }\n  static void check() {}\n}",
            "new Gate.Key().turn()",
        ),
        (
            "a block of a class in it",
            "class Gate {\n  static class Key {\n    static {\n      check();\n    }\n  }\n  static void check() {}\n}",
            "new Gate.Key()",
        ),
        (
            "a class below it",
            "class Gate {\n  void check() {}\n}\nclass Door extends Gate {\n  void go() { check(); }\n}",
            "new Door().go()",
        ),
        (
            "a block of a class below it",
            "class Gate {\n  void check() {}\n}\nclass Door extends Gate {\n  {\n    check();\n  }\n}",
            "new Door()",
        ),
        (
            "a class in one below it",
            "class Gate {\n  void check() {}\n}\nclass Door extends Gate {\n  class Key {\n    void turn() { check(); }\n  }\n}",
            "new Door().new Key().turn()",
        ),
    ];
    let missed: Vec<&str> = cases
        .iter()
        .filter(|(_, code, uses)| {
            let test = format!("class GateTest {{\n  @Test void runs() {{ {uses}; }}\n}}");
            // Without somebody who does say it on a gate, a method is for whoever has one.
            let other = "class OtherTest {\n  @Test void asks(Gate gate) { gate.check(); }\n}";
            let files = [
                java("Gate", code),
                java("GateTest", &test),
                java("OtherTest", other),
            ];
            let found = reaching(&tree(&files), "p.Gate::check");
            found != ["p.GateTest::runs", "p.OtherTest::asks"]
        })
        .map(|(name, ..)| *name)
        .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

/// A type has what is above it, and what is below it can be called by what that has above.
#[test]
fn what_a_type_further_away_asks_for() {
    let index = tree(&[
        java(
            "Base",
            "public abstract class Base implements Runnable {\n}",
        ),
        java(
            "Job",
            "public class Job extends Base {\n  public void run() {}\n  public void stop() {}\n}",
        ),
        java(
            "Plain",
            "public class Plain {\n  public void run() {}\n  public void stop() {}\n}",
        ),
        java(
            "Task",
            "public class Task extends Plain implements Runnable {\n}",
        ),
        java(
            "JobTest",
            "class JobTest {
  @Test void runs() { new Job().run(); }
  @Test void starts() { new Thread(new Job()).start(); }
}",
        ),
        java(
            "TaskTest",
            "class TaskTest {
  @Test void runs() { new Plain().run(); }
  @Test void starts() { new Thread(new Task()).start(); }
}",
        ),
    ]);
    let job = ["p.JobTest::runs", "p.JobTest::starts"];
    assert_eq!(reaching(&index, "p.Job::run"), job);
    let task = ["p.TaskTest::runs", "p.TaskTest::starts"];
    assert_eq!(reaching(&index, "p.Plain::run"), task);
}

/// A framework hands a `Gate` to whoever asks for a `Door`, and no code of ours says `Gate`.
#[test]
fn a_type_that_is_handed_in() {
    let index = tree(&[
        java("Door", "public interface Door {\n  void open();\n}"),
        java(
            "Gate",
            "public class Gate implements Door {\n  public void open() {}\n}",
        ),
        java(
            "Hall",
            "import jakarta.inject.Inject;\npublic class Hall {\n  @Inject Door door;\n  void go() { door.open(); }\n}",
        ),
        java(
            "GateTest",
            "class GateTest {\n  @Test void opens() { new Gate().open(); }\n}",
        ),
        java(
            "HallTest",
            "class HallTest {\n  @Test void goes(Hall hall) { hall.go(); }\n}",
        ),
    ]);
    let both = ["p.GateTest::opens", "p.HallTest::goes"];
    for name in ["p.Gate", "p.Gate::open"] {
        assert_eq!(reaching(&index, name), both, "{name}");
    }
}

/// What a file says is kept, and read again when it says something else.
#[test]
fn a_file_that_says_something_else_now() {
    let (_, gate) = java("Gate", GATE);
    let (place, test) = java(
        "GateTest",
        "class GateTest {\n  @Test void one() { new Gate().open(); }\n  @Test void two() { new Gate().shut(); }\n}",
    );
    let tree = Tree::of(&[("src/main/java/p/Gate.java", &gate), (&place, &test)]);
    let index = tree.scan();
    assert_eq!(reaching(&index, "p.Gate::open"), ["p.GateTest::one"]);
    tree.write(&place, &test.replace("shut", "open"));
    for changed in index.drift().expect("known") {
        index.rescan(&changed).expect("scan again");
    }
    let both = ["p.GateTest::one", "p.GateTest::two"];
    assert_eq!(reaching(&index, "p.Gate::open"), both);
}

/// Code in C finds a method by a string, and whoever calls what is `native` gets there.
#[test]
fn a_method_that_native_code_calls() {
    let gate =
        "public class Gate {\n  native void open();\n  void opened() {}\n  void shut() {}\n}";
    let code = "void Java_p_Gate_open(JNIEnv *env, jobject gate) {
  jmethodID id = (*env)->GetMethodID(env, (*env)->GetObjectClass(env, gate), \"opened\", \"()V\");
  (*env)->CallVoidMethod(env, gate, id);
}";
    let index = tree(&[
        java("Gate", gate),
        ("src/main/c/gate.c".to_string(), code.to_string()),
        java(
            "GateTest",
            "class GateTest {
  @Test void hears() { new Gate().opened(); }
  @Test void opens() { new Gate().open(); }
  @Test void shuts() { new Gate().shut(); }
}",
        ),
    ]);
    let of = |name: &str| format!("p.GateTest::{name}");
    let all = [of("hears"), of("opens"), of("shuts")];
    assert_eq!(reaching(&index, "p.Gate::opened"), all);
    assert_eq!(reaching(&index, "p.Gate::shut"), [of("shuts")]);
    // Who calls one that is native says its name as well.
    assert_eq!(reaching(&index, "p.Gate::open"), [of("opens")]);
}

/// Something on the way that nobody is seen to call is for whoever has its class, whether another
/// way leads to a test or not.
#[test]
fn a_caller_that_nobody_seems_to_call() {
    let index = tree(&[
        java("Gate", GATE),
        java(
            "Hall",
            "public class Hall {\n  void leave(Gate gate) { gate.shut(); }\n  void sit() {}\n}",
        ),
        java(
            "HallTest",
            "class HallTest {\n  @Test void sits() { new Hall().sit(); }\n}",
        ),
        java(
            "GateTest",
            "class GateTest {\n  @Test void shuts() { new Gate().shut(); }\n}",
        ),
    ]);
    let both = ["p.GateTest::shuts", "p.HallTest::sits"];
    assert_eq!(reaching(&index, "p.Gate::shut"), both);
}

/// Of the methods in which a call gives too many types to keep, the first has all of them and the
/// others only point at that one.
#[test]
fn a_call_that_gives_too_many_types() {
    const MANY: usize = 1_200;
    let each = |line: &dyn Fn(usize) -> String| (0..MANY).map(line).collect::<Vec<_>>();
    let types = each(&|i| format!("T{i}")).join(", ");
    let index = tree(&[
        java(
            "All",
            &format!("class All {{\n  Map<{types}> all() {{}}\n}}"),
        ),
        java(
            "T",
            &each(&|i| format!("class T{i} {{\n  void open() {{}}\n}}")).join("\n"),
        ),
        java(
            "AllTest",
            "class AllTest {
  @Test void none() { new All().all(); }
  @Test void one() { new All().all().get().open(); }
  @Test void two() { new All().all().get().open(); }
}",
        ),
        java(
            "TTest",
            "class TTest {\n  @Test void opens() { new T7().open(); }\n}",
        ),
    ]);
    let two = index.get_symbol("p.AllTest::two").unwrap().dependencies;
    assert!(!two.contains(&"p.T7".to_string()), "it has them all itself");
    let all = ["p.AllTest::one", "p.AllTest::two", "p.TTest::opens"];
    assert_eq!(reaching(&index, "p.T7::open"), all);
}

/// What two lists in a file have in common is kept once, and not for each pair.
#[test]
fn two_long_lists_do_not_multiply() {
    const MANY: usize = 20_000;
    let each = |line: &dyn Fn(usize) -> String| (0..MANY).map(line).collect::<String>();
    let test = "class AllTest {\n  @Test void all() { new C0().m(); }\n}";
    let cases = [
        // All on one line, so that each of them would have the words of all.
        (
            "one line",
            each(&|i| format!("class C{i} {{ void m() {{ n{i}(); }} }} ")),
        ),
        // Each of these strings can be each of those methods.
        (
            "strings",
            each(&|i| {
                format!("class C{i} {{\n void m() {{}}\n String s() {{ return \"m\"; }}\n}}\n")
            }),
        ),
        // Each is above all that come after it.
        (
            "a chain",
            each(&|i| format!("class C{i} extends C{} {{\n void m() {{}}\n}}\n", i + 1)),
        ),
        // Each of these gives each of those methods a type.
        (
            "imports",
            each(&|i| format!("import static q.Q{i}.*;\n"))
                + "class C0 {\n"
                + &each(&|i| format!("void m{i}() {{}}\n"))
                + "void m() {}\n}",
        ),
    ];
    for (name, code) in cases {
        let index = tree(&[java("All", &code), java("AllTest", test)]);
        let started = std::time::Instant::now();
        let found = reaching(&index, "p.C0::m");
        let took = started.elapsed();
        assert_eq!(found, ["p.AllTest::all"], "{name}");
        // Each took 2 to 6 s on 2027-01-01, and up to 30 s while other builds were running.
        assert!(took.as_secs() < 90, "{name}: {took:?}");
    }
}
