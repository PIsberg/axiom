//! `axiom quick` leaves the build out, so each way in which it could say something else than the
//! build is a test here. The build is a program of Java that does what Maven does: it compiles a
//! module as a whole, copies its resources and starts a JVM with JUnit in it, a small one, since
//! the real one would have to come from the network. `.github/scripts/quick_check.py` asks the real
//! ones.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Builds the modules it is given, and notes that it did.
const BUILD: &str = r#"
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.stream.*;

public class Build {
    static final String BETWEEN = System.getProperty("path.separator");

    public static void main(String[] modules) throws Exception {
        Path log = Paths.get("builds.txt");
        Files.write(log, "built\n".getBytes(), StandardOpenOption.CREATE, StandardOpenOption.APPEND);
        String options = System.getenv("JAVA_TOOL_OPTIONS");
        if (Files.exists(Paths.get("old")) && options != null && options.contains("axiom-quick")) {
            System.out.println("java.lang.UnsupportedClassVersionError: axiom/quick/Watch");
            System.exit(1);
        }
        String before = "";
        boolean isGreen = true;
        for (String module : modules) {
            String classes = module + "/target/classes";
            String tests = module + "/target/test-classes";
            compile(module + "/src/main/java", classes, before);
            copy(module + "/src/main/resources", classes);
            if (Files.exists(Paths.get(module, "weave"))) {
                weave(Paths.get(classes));
            }
            if (Files.exists(Paths.get(module, "generate"))) {
                Path made = Files.createDirectories(Paths.get(module, "target/generated"));
                Files.write(made.resolve("Made.java"), "package shop; class Made { int cents = new Price(1).total(); }".getBytes());
                run("-m", "jdk.compiler/com.sun.tools.javac.Main", "--release", "11", "-g", "-d", classes, "-cp", classes, made.resolve("Made.java").toString());
            }
            compile(module + "/src/test/java", tests, classes + BETWEEN + before + "lib/junit.jar");
            String path = tests + BETWEEN + classes + BETWEEN + before + "lib/junit.jar";
            List<String> all = new ArrayList<>();
            try (Stream<Path> files = Files.walk(Paths.get(module, "src/test/java"))) {
                files.map(Path::toString).filter(file -> file.endsWith("Test.java")).sorted().forEach(all::add);
            }
            String from = Paths.get(module, "src/test/java").toString();
            List<String> names = all.stream()
                    .map(file -> file.substring(from.length() + 1, file.length() - 5).replace('\\', '.').replace('/', '.'))
                    .filter(name -> !Files.exists(Paths.get("hides")) || !name.endsWith("LabelTest"))
                    .collect(Collectors.toList());
            List<String> arguments = new ArrayList<>(Arrays.asList(
                    "-Dshop.mode=" + (Files.exists(Paths.get("closed")) ? "closed" : "open"),
                    "-Dshop." + (Files.exists(Paths.get("secret")) ? "password=hunter2" : "word=a"),
                    "-cp", path, "org.junit.runner.Forked", module + "/target/surefire-reports"));
            arguments.addAll(names);
            isGreen &= run(arguments.toArray(new String[0])) == 0;
            if (!isGreen && Files.exists(Paths.get("stops"))) {
                System.exit(1);
            }
            before = classes + BETWEEN + before;
        }
        System.exit(isGreen ? 0 : 1);
    }

    static void compile(String from, String to, String path) throws Exception {
        if (Files.exists(Paths.get(to))) {
            try (Stream<Path> files = Files.walk(Paths.get(to))) {
                for (Path file : files.sorted(Comparator.reverseOrder()).collect(Collectors.toList())) Files.delete(file);
            }
        }
        List<String> arguments = new ArrayList<>(Arrays.asList(
                "-m", "jdk.compiler/com.sun.tools.javac.Main", "--release", "11", "-g", "-d", to, "-cp", path));
        try (Stream<Path> files = Files.walk(Paths.get(from))) {
            files.map(Path::toString).filter(file -> file.endsWith(".java")).forEach(arguments::add);
        }
        if (run(arguments.toArray(new String[0])) != 0) {
            System.out.println("[ERROR] COMPILATION ERROR : " + from);
            System.exit(1);
        }
    }

    static void copy(String from, String to) throws Exception {
        if (!Files.exists(Paths.get(from))) return;
        try (Stream<Path> files = Files.walk(Paths.get(from))) {
            for (Path file : files.filter(Files::isRegularFile).collect(Collectors.toList())) {
                Path target = Paths.get(to).resolve(Paths.get(from).relativize(file));
                Files.createDirectories(target.getParent());
                Files.copy(file, target, StandardCopyOption.REPLACE_EXISTING);
            }
        }
    }

    /** Changes a text in a class, as a tool that goes over them after the compiler can. */
    static void weave(Path classes) throws Exception {
        Path file = classes.resolve("shop/Label.class");
        String text = new String(Files.readAllBytes(file), StandardCharsets.ISO_8859_1);
        Files.write(file, text.replace("price", "PRICE").getBytes(StandardCharsets.ISO_8859_1));
    }

    static int run(String... arguments) throws Exception {
        List<String> command = new ArrayList<>();
        command.add(System.getProperty("java.home") + "/bin/java");
        command.addAll(Arrays.asList(arguments));
        return new ProcessBuilder(command).inheritIO().start().waitFor();
    }
}
"#;

/// As much of JUnit 4 as it takes to run a test.
const JUNIT: [(&str, &str); 6] = [
    (
        "org/junit/Test.java",
        "package org.junit;
@java.lang.annotation.Retention(java.lang.annotation.RetentionPolicy.RUNTIME)
public @interface Test {}",
    ),
    (
        "org/junit/runner/Request.java",
        "package org.junit.runner;
public class Request {
    final Class<?> type;
    final String method;
    Request(Class<?> type, String method) { this.type = type; this.method = method; }
    public static Request aClass(Class<?> type) { return new Request(type, null); }
    public static Request method(Class<?> type, String method) { return new Request(type, method); }
}",
    ),
    (
        "org/junit/runner/Result.java",
        "package org.junit.runner;
import java.util.*;
public class Result {
    int ran;
    List<org.junit.runner.notification.Failure> failures = new ArrayList<>();
    public int getRunCount() { return ran; }
    public int getIgnoreCount() { return 0; }
    public List<org.junit.runner.notification.Failure> getFailures() { return failures; }
}",
    ),
    (
        "org/junit/runner/notification/Failure.java",
        "package org.junit.runner.notification;
public class Failure {
    final String header;
    final Throwable why;
    public Failure(String header, Throwable why) { this.header = header; this.why = why; }
    public String getTestHeader() { return header; }
    public String getTrace() {
        var text = new java.io.StringWriter();
        why.printStackTrace(new java.io.PrintWriter(text));
        return text.toString();
    }
}",
    ),
    (
        "org/junit/runner/JUnitCore.java",
        "package org.junit.runner;
public class JUnitCore {
    public Result run(Request request) throws Exception {
        Result result = new Result();
        for (var method : request.type.getDeclaredMethods()) {
            if (!method.isAnnotationPresent(org.junit.Test.class)) continue;
            if (request.method != null && !request.method.equals(method.getName())) continue;
            result.ran++;
            try {
                method.invoke(request.type.getDeclaredConstructor().newInstance());
            } catch (java.lang.reflect.InvocationTargetException e) {
                String header = method.getName() + \"(\" + request.type.getName() + \")\";
                result.failures.add(new org.junit.runner.notification.Failure(header, e.getCause()));
            }
        }
        return result;
    }
}",
    ),
    (
        "org/junit/runner/Forked.java",
        "package org.junit.runner;
import java.nio.file.*;
public class Forked {
    public static void main(String[] args) throws Exception {
        boolean isGreen = true;
        Files.createDirectories(Paths.get(args[0]));
        for (int n = 1; n < args.length; n++) {
            Result result = new JUnitCore().run(Request.aClass(Class.forName(args[n])));
            var text = new StringBuilder(\"<testsuite>\");
            for (int ran = result.failures.size(); ran < result.ran; ran++) {
                text.append(\"<testcase name='a' classname='\" + args[n] + \"'/>\");
            }
            for (var failure : result.failures) {
                isGreen = false;
                text.append(\"<testcase name='a' classname='\" + args[n] + \"'><failure/></testcase>\");
            }
            Files.writeString(Paths.get(args[0], \"TEST-\" + args[n] + \".xml\"), text + \"</testsuite>\");
        }
        System.exit(isGreen ? 0 : 1);
    }
}",
    ),
];

const PRICE: &str = "package shop;

public class Price {
    public static final int TAX = 25;
    private final int cents;

    public Price(int cents) {
        this.cents = cents;
    }

    public int total() {
        return cents + cents * TAX / 100;
    }
}
";

const LABEL: &str = "package shop;

public class Label {
    public String text() {
        return \"price\" + getClass().getResource(\"currency.txt\");
    }

    public String currency() throws java.io.IOException {
        try (var in = getClass().getResourceAsStream(\"currency.txt\")) {
            return new String(in.readAllBytes()).trim();
        }
    }
}
";

const CART: &str = "package app;

public class Cart {
    public int sum() {
        int all = new shop.Price(100).total();
        return all + new shop.Price(200).total();
    }

    public int tax() {
        return shop.Price.TAX;
    }
}
";

fn class_with(package: &str, name: &str, tests: &[(&str, &str)]) -> String {
    let tests: String = tests
        .iter()
        .map(|(name, body)| format!("\n    @Test\n    public void {name}() throws Exception {{\n        {body}\n    }}\n"))
        .collect();
    format!("package {package};\n\nimport org.junit.Test;\n\npublic class {name} {{{tests}}}\n")
}

fn is(what: &str, value: &str) -> String {
    format!("if (!java.util.Objects.equals({what}, {value})) throw new AssertionError({what});")
}

fn java() -> PathBuf {
    let name = if cfg!(windows) { "java.exe" } else { "java" };
    match std::env::var_os("JAVA_HOME") {
        Some(home) => Path::new(&home).join("bin").join(name),
        None => PathBuf::from(name),
    }
}

impl Project {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        // With a space, as in the home directory of many.
        let root = std::env::temp_dir().join(format!("axiom quick {} {n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = Self(root);
        let write = |name: &str, text: &str| project.write(name, text);
        write(
            "pom.xml",
            "<project><modules><module>core</module><module>app</module></modules><!-- -Werror -->
<arg>-Xplugin:Strict -Xep:A</arg></project>",
        );
        write("core/pom.xml", "<project/>");
        write("app/pom.xml", "<project/>");
        write("tools/Build.java", BUILD);
        write("core/src/main/java/shop/Price.java", PRICE);
        write("core/src/main/java/shop/Label.java", LABEL);
        write("core/src/main/resources/shop/currency.txt", "kr\n");
        write("app/src/main/java/app/Cart.java", CART);
        write(
            "app/src/main/java/app/Shelf.java",
            "package app;\n\nclass Shelf {\n}\n",
        );
        let prices = [
            ("adds", is("new Price(100).total()", "125")),
            (
                "isOpen",
                is("System.getProperty(\"shop.mode\")", "\"open\""),
            ),
        ];
        let prices = prices.each_ref().map(|(name, body)| (*name, body.as_str()));
        write(
            "core/src/test/java/shop/PriceTest.java",
            &class_with("shop", "PriceTest", &prices),
        );
        let label = is("new Label().currency()", "\"kr\"");
        write(
            "core/src/test/java/shop/LabelTest.java",
            &class_with("shop", "LabelTest", &[("reads", &label)]),
        );
        let cart = [
            ("sums", is("new Cart().sum()", "375")),
            ("taxes", is("new Cart().tax()", "25")),
        ];
        let cart = cart.each_ref().map(|(name, body)| (*name, body.as_str()));
        write(
            "app/src/test/java/app/CartTest.java",
            &class_with("app", "CartTest", &cart),
        );
        write(".gitignore", "target/\nlib/\nbuilds.txt\n");

        for (name, text) in JUNIT {
            write(&format!("lib/from/{name}"), text);
        }
        let names = JUNIT.map(|(name, _)| format!("lib/from/{name}"));
        let compile = [
            "-m",
            "jdk.compiler/com.sun.tools.javac.Main",
            "--release",
            "11",
            "-d",
            "lib/to",
        ];
        project.java(compile.into_iter().chain(names.iter().map(String::as_str)));
        project.java("-m jdk.jartool/sun.tools.jar.Main cf lib/junit.jar -C lib/to .".split(' '));
        project.git(&["init", "-q", "-b", "main"]);
        project.git(&["add", "-A"]);
        project.git(&["commit", "-q", "--no-verify", "-m", "a"]);
        project
    }

    fn java<'a>(&self, arguments: impl IntoIterator<Item = &'a str>) {
        let out = Command::new(java())
            .args(arguments)
            .current_dir(&self.0)
            .output()
            .expect("a JDK is installed");
        assert!(out.status.success(), "{out:?}");
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.0.join(name)).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut git = Command::new("git");
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            git.env_remove(name);
        }
        for one in [
            "user.name=a",
            "user.email=a@example.com",
            "commit.gpgsign=false",
            "core.autocrlf=false",
        ] {
            git.args(["-c", one]);
        }
        let out = git
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("git starts");
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    /// How often the build ran.
    fn builds(&self) -> usize {
        let log = std::fs::read_to_string(self.0.join("builds.txt")).unwrap_or_default();
        log.lines().count()
    }

    fn axiom(&self, modules: &str, arguments: &[&str]) -> (bool, String) {
        let build = format!("\"{}\" tools/Build.java {modules}", java().display());
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["quick", "--format", "json", "--test-command", &build])
            .args(arguments)
            .env("AXIOM_TEST_TIMEOUT_SECS", "300")
            .current_dir(&self.0)
            .output()
            .expect("axiom starts");
        let said = match out.stdout.is_empty() {
            true => String::from_utf8_lossy(&out.stderr).into_owned(),
            false => String::from_utf8_lossy(&out.stdout).into_owned(),
        };
        (out.status.success(), said)
    }

    /// The answer about these tests, which is a success exactly when it is green.
    fn quick(&self, tests: &str) -> Value {
        let (is_green, said) = self.axiom("core app", &["--tests", tests]);
        let answer: Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
        assert_eq!(is_green, answer["signal"] == "GREEN_SO_FAR", "{answer}");
        answer
    }

    /// The answer without the build. With it, it would be right for the wrong reason.
    fn alone(&self, tests: &str) -> Value {
        let before = self.builds();
        let answer = self.quick(tests);
        assert_eq!(answer["runs"][0]["ran_by"], "axiom", "{answer}");
        assert_eq!(self.builds(), before, "{answer}");
        answer
    }

    /// Why the build was asked.
    fn build(&self, tests: &str) -> String {
        let before = self.builds();
        let answer = self.quick(tests);
        assert_eq!(self.builds(), before + 1, "{answer}");
        answer["runs"][0]["why_the_build"]
            .as_str()
            .expect("a reason")
            .to_string()
    }
}

fn compiled(answer: &Value) -> Vec<&str> {
    let all = answer["runs"][0]["compiled"].as_array();
    let names = all.into_iter().flatten().filter_map(Value::as_str);
    names.map(|name| name.rsplit('/').next().unwrap()).collect()
}

const ALL: &str = "PriceTest,LabelTest,CartTest";

#[test]
fn what_changed_is_compiled_and_nothing_else() {
    let project = Project::new();
    assert_eq!(project.build(ALL), "no build was kept yet");
    let answer = project.alone(ALL);
    assert_eq!(answer["signal"], "GREEN_SO_FAR", "{answer}");
    assert_eq!(answer["tests_passed"], 5, "{answer}");
    assert_eq!(compiled(&answer), Vec::<&str>::new());

    // Only what a method does.
    let price = |from: &str, to: &str| {
        assert!(PRICE.contains(from));
        project.write(
            "core/src/main/java/shop/Price.java",
            &PRICE.replace(from, to),
        );
    };
    price("cents + cents", "cents - cents");
    let answer = project.alone(ALL);
    assert_eq!(answer["signal"], "RED", "{answer}");
    assert_eq!(compiled(&answer), ["Price.java"]);
    let failed = answer["failures"].as_array().unwrap().iter();
    let failed: Vec<&str> = failed.map(|one| one["test"].as_str().unwrap()).collect();
    assert_eq!(
        failed,
        [
            "app.CartTest::sums(app.CartTest)",
            "shop.PriceTest::adds(shop.PriceTest)"
        ]
    );
    let why = answer["failures"][1]["why"].as_str().unwrap();
    assert!(why.contains("AssertionError: 75"), "{why}");

    // The compiler copies a constant, so whoever has it has the old one.
    price("TAX = 25", "TAX = 30");
    let answer = project.alone(ALL);
    assert_eq!(compiled(&answer), ["Cart.java", "Price.java"]);
    assert_eq!(answer["tests_failed"], 3, "{answer}");

    // Somebody else does not compile any more, and that is red as well.
    price("int total() {", "long total() {");
    let answer = project.alone(ALL);
    assert_eq!(answer["signal"], "RED", "{answer}");
    let wrong = &answer["does_not_compile"]["app/target/classes"];
    let first = wrong[0].as_str().unwrap();
    assert!(
        first.starts_with("app/src/main/java/app/Cart.java:5: error:"),
        "{answer}"
    );
    assert_eq!(
        answer["not_run"],
        json!({ "app.CartTest": "it does not compile" })
    );

    // With that one right it goes on from there.
    project.write(
        "app/src/main/java/app/Cart.java",
        &CART.replace("int ", "long "),
    );
    let answer = project.alone(ALL);
    assert_eq!(
        compiled(&answer),
        ["Cart.java", "CartTest.java"],
        "{answer}"
    );
    assert_eq!(
        answer["tests_failed"], 3,
        "none of these is an int: {answer}"
    );

    // And all is as it was when everything is put back.
    project.write("core/src/main/java/shop/Price.java", PRICE);
    project.write("app/src/main/java/app/Cart.java", CART);
    let answer = project.alone(ALL);
    assert_eq!(
        (&answer["signal"], &answer["tests_passed"]),
        (&json!("GREEN_SO_FAR"), &json!(5))
    );
    assert!(
        !project
            .0
            .join("core/target/classes/shop/Price.class.hidden")
            .exists()
    );
}

#[test]
fn files_that_come_and_go() {
    let project = Project::new();
    project.build(ALL);
    let first = is("new Price(4).total()", "5");
    let new = "core/src/test/java/shop/NewTest.java";
    project.write(
        new,
        &class_with("shop", "NewTest", &[("first", &first), ("second", &first)]),
    );
    let answer = project.alone("NewTest,CartTest");
    assert_eq!(
        (&answer["tests_passed"], compiled(&answer)),
        (&json!(4), vec!["NewTest.java"])
    );
    let answer = project.alone("NewTest#first");
    assert_eq!(answer["tests_passed"], 1, "{answer}");

    // Whoever used what is gone does not compile, and says so.
    project.remove("core/src/main/java/shop/Price.java");
    let answer = project.alone("NewTest");
    assert_eq!(answer["signal"], "RED", "{answer}");
    assert!(
        answer["does_not_compile"]["core/target/test-classes"].is_array(),
        "{answer}"
    );
    project.write("core/src/main/java/shop/Price.java", PRICE);
    assert_eq!(project.alone("NewTest,CartTest")["signal"], "GREEN_SO_FAR");
    project.remove(new);
    let (ok, said) = project.axiom("core app", &["--tests", "NewTest"]);
    assert!(
        !ok && said.contains("No file has a test class that NewTest names"),
        "{said}"
    );

    // A plain copy is copied.
    let currency = "core/src/main/resources/shop/currency.txt";
    project.write(currency, "eur\n");
    let answer = project.alone(ALL);
    assert_eq!(
        answer["failures"][0]["test"], "shop.LabelTest::reads(shop.LabelTest)",
        "{answer}"
    );
    project.write(currency, "kr\n");
    project.write("core/src/main/resources/shop/other.txt", "a\n");
    assert_eq!(project.alone(ALL)["signal"], "GREEN_SO_FAR");

    // What the build would do with this, nobody knows.
    project.write("core/src/main/webapp/index.html", "a\n");
    let why = project.build(ALL);
    assert!(why.contains("webapp/index.html changed"), "{why}");
}

#[test]
fn the_build_is_asked_where_this_cannot_know() {
    let project = Project::new();
    project.build(ALL);
    project.write("app/pom.xml", "<project><a/></project>");
    let why = project.build(ALL);
    assert!(why.starts_with("app/pom.xml is another one"), "{why}");

    // A processor can read any annotation, and here is none yet that has this one.
    let price = "core/src/main/java/shop/Price.java";
    project.write(
        "core/src/main/java/shop/Mark.java",
        "package shop;\n\n@interface Mark {}\n",
    );
    assert_eq!(project.alone(ALL)["signal"], "GREEN_SO_FAR");
    let marked = PRICE.replace("public int total", "@Mark public int total");
    project.write(price, &marked);
    let why = project.build("PriceTest");
    assert!(why.contains("Price.java is the first with @Mark"), "{why}");
    project.write(price, &marked.replace("TAX = 25", "TAX = 50"));
    assert_eq!(project.alone(ALL)["tests_failed"], 3);
    project.write(price, PRICE);
    project.alone(ALL);

    // A class that somebody made of this one is not made again here.
    project.write("core/generate", "");
    project.write("core/pom.xml", "<project><b/></project>");
    project.build(ALL);
    project.write(price, &PRICE.replace("cents + cents", "cents - cents"));
    assert_eq!(project.alone(ALL)["tests_failed"], 2);
    project.write(price, &PRICE.replace("int total()", "long total()"));
    let why = project.build("PriceTest");
    assert!(
        why.contains("used in core/target/classes by what a tool made"),
        "{why}"
    );
    project.write(price, PRICE);

    // Nor does a compiler make what another tool changed after it.
    project.write("core/weave", "");
    project.write("core/pom.xml", "<project><c/></project>");
    project.build(ALL);
    project.write(
        "core/src/main/java/shop/Label.java",
        &LABEL.replace("\"price\"", "\"price:\""),
    );
    let why = project.build(ALL);
    assert!(
        why.contains("the build makes another shop/Label.class"),
        "{why}"
    );
}

#[test]
fn what_only_the_build_knows_is_asked_or_said() {
    let project = Project::new();
    project.build(ALL);
    let run = project.alone(ALL)["runs"][0].clone();
    assert_eq!(run["not_checked"], json!(["-Xplugin:Strict"]), "{run}");

    // The tests have JUnit on their class path, and the compiler of this one does not.
    let cart = "app/src/main/java/app/Cart.java";
    let imports = CART.replace("public class", "import org.junit.Test;\n\npublic class");
    project.write(cart, &imports);
    let why = project.build("CartTest");
    let first = "Cart.java is the first in app/target/classes with something of org.junit";
    assert!(why.contains(first), "{why}");
    project.write(cart, CART);

    project.write("secret", "");
    project.write("app/pom.xml", "<project><a/></project>");
    let answer = project.quick(ALL);
    let why = answer["runs"][0]["next_time_the_build_again"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("shop.password, which may be a secret"),
        "{why}"
    );
    let kept = project.0.join(".axiom/quick");
    let states = std::fs::read_dir(kept).unwrap();
    let states = states.map(|one| one.unwrap().path().join("kept.json"));
    for state in states.filter(|state| state.is_file()) {
        let text = std::fs::read_to_string(state).unwrap();
        assert!(!text.contains("hunter2"));
    }
}

/// The command is run by a shell, and who sends a change names its files.
#[test]
fn a_file_name_is_no_part_of_a_command() {
    let project = Project::new();
    let name = "$(touch hit)Test";
    project.write(
        &format!("core/src/test/java/shop/{name}.java"),
        &class_with("shop", "HitTest", &[("runs", "")]),
    );
    // In Kotlin the class can have such a name in a file with another one.
    let class = "$(touch hat)Test";
    let text = [
        "package shop",
        "import org.junit.Test",
        &format!("class `{class}` {{"),
        "    @Test",
        "    fun runs() {",
        "        Price(1)",
        "    }",
        "}",
        "",
    ];
    project.write("core/src/test/java/shop/PlainTest.kt", &text.join("\n"));
    // By the files the one in Java is named, and by the change the one in Kotlin.
    for (asked, left) in [(&["--tests", "*Test"][..], name), (&[], class)] {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["quick", "--plan", "--format", "json"])
            .args(asked)
            .current_dir(&project.0)
            .output()
            .unwrap();
        let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
        let why = "its name cannot stand in a command";
        assert_eq!(plan["not_run"][format!("shop.{left}")], why, "{plan}");
        assert!(!plan["plan"].to_string().contains("touch"), "{plan}");
    }
}

/// A build of one module leaves the others as they are, and what they have of it is old then.
#[test]
fn a_module_that_was_not_built_is_compiled_again() {
    let project = Project::new();
    project.build(ALL);
    only_the_core_is_built(&project);
    // What Cart was compiled with is gone, so nothing shows that the build does it like this.
    let why = project.build("CartTest");
    assert!(
        why.contains("Cart.java was compiled with classes that are not there"),
        "{why}"
    );

    let project = Project::new();
    project.build(ALL);
    let cart = "app/src/main/java/app/Cart.java";
    project.write(
        cart,
        &CART.replace("375", "0").replace("sum()", "sum() /* a */"),
    );
    assert_eq!(project.alone("CartTest")["tests_failed"], 0);
    only_the_core_is_built(&project);
    let answer = project.alone("CartTest");
    assert_eq!(compiled(&answer), ["Cart.java"]);
    assert_eq!(answer["tests_failed"], 2, "{answer}");
}

#[test]
fn a_change_can_be_made_in_steps() {
    let project = Project::new();
    project.build(ALL);
    let price = "core/src/main/java/shop/Price.java";
    let (cart, test) = (
        "app/src/main/java/app/Cart.java",
        "core/src/test/java/shop/PriceTest.java",
    );
    project.write(price, &PRICE.replace("total()", "inAll()"));
    let text = std::fs::read_to_string(project.0.join(test)).unwrap();
    project.write(test, &text.replace("total()", "inAll()"));
    let answer = project.alone(ALL);
    assert_eq!(answer["signal"], "RED", "{answer}");
    assert!(
        answer["does_not_compile"]["app/target/classes"].is_array(),
        "{answer}"
    );
    project.write(cart, &CART.replace("total()", "inAll()"));
    assert_eq!(project.alone(ALL)["signal"], "GREEN_SO_FAR");
}

/// With a change to what the other module was compiled with.
fn only_the_core_is_built(project: &Project) {
    let price = PRICE.replace("TAX = 25", "TAX = 50");
    project.write(
        "core/src/main/java/shop/Mark.java",
        "package shop;\n\n@interface Mark {}\n",
    );
    project.write(
        "core/src/main/java/shop/Price.java",
        &price.replace("public int", "@Mark public int"),
    );
    let (_, said) = project.axiom("core", &["--tests", "PriceTest"]);
    assert!(said.contains("is the first with @Mark"), "{said}");
}

#[test]
fn a_build_that_cannot_be_watched_is_run_all_the_same() {
    let project = Project::new();
    // As Java 8 says it to an agent that was compiled for 11.
    project.write("old", "");
    let answer = project.quick(ALL);
    assert_eq!(answer["signal"], "GREEN_SO_FAR", "{answer}");
    let why = answer["runs"][0]["next_time_the_build_again"]
        .as_str()
        .unwrap();
    assert!(why.contains("Java 11"), "{why}");
}

#[test]
fn nothing_is_green_that_did_not_run() {
    let project = Project::new();
    project.build(ALL);
    let empty = "core/src/test/java/shop/EmptyTest.java";
    project.write(empty, "package shop;\n\npublic class EmptyTest {\n}\n");
    let answer = project.alone("EmptyTest,PriceTest");
    assert_eq!(answer["signal"], "NOT_ESTABLISHED", "{answer}");
    assert_eq!(
        answer["not_run"]["shop.EmptyTest"], "no test of it was seen",
        "{answer}"
    );

    // What is in target is the build's, and not what was compiled here.
    let reads = "new java.io.File(\"target/classes\").list();";
    project.write(empty, &class_with("shop", "EmptyTest", &[("reads", reads)]));
    let answer = project.alone("EmptyTest,PriceTest");
    assert_eq!(answer["signal"], "NOT_ESTABLISHED", "{answer}");
    assert!(
        answer["not_run"]["shop.EmptyTest"]
            .as_str()
            .unwrap()
            .contains("can read target")
    );

    // The JVM is gone before the others could run, and the build says what it says to that.
    project.write(
        empty,
        &class_with(
            "shop",
            "EmptyTest",
            &[("ends", "Runtime.getRuntime().halt(0);")],
        ),
    );
    let why = project.build("EmptyTest,PriceTest");
    assert!(why.contains("ended before they did"), "{why}");
    project.remove(empty);

    for (name, says) in [
        ("Nobody", "No file has a test class"),
        ("Price Test", "is no name of a test class"),
        ("$(a)", "is no name of a test class"),
        ("Price*", ""),
    ] {
        let (ok, said) = project.axiom("core app", &["--tests", name]);
        assert_eq!(ok, says.is_empty(), "{said}");
        assert!(said.contains(says), "{said}");
    }
}

#[test]
fn a_difference_from_the_build_is_an_error() {
    let project = Project::new();
    project.build(ALL);
    let check = ["--tests", ALL, "--check"];
    let (ok, said) = project.axiom("core app", &check);
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert!(ok, "{answer}");
    assert_eq!(
        answer["compared_with_the_build"][0]["differences"],
        json!([])
    );

    // Nobody can see this from here, which is what the question is there for.
    project.write("closed", "");
    let (ok, said) = project.axiom("core app", &check);
    let answer: Value = serde_json::from_str(&said).unwrap();
    let differences = answer["compared_with_the_build"][0]["differences"]
        .as_array()
        .unwrap();
    assert!(!ok && answer["signal"] == "GREEN_SO_FAR", "{answer}");
    assert_eq!(differences.len(), 2, "{answer}");
    assert_eq!(differences[0], "quick is green, and the build is red");
    // It learns from that.
    assert_eq!(project.alone(ALL)["tests_failed"], 1);

    // Maven does not go on to the next module after a red test. Nobody is wrong then.
    project.write("stops", "");
    let (_, said) = project.axiom("core app", &check);
    let answer: Value = serde_json::from_str(&said).unwrap();
    let compared = &answer["compared_with_the_build"][0];
    assert_eq!(compared["differences"], json!([]), "{answer}");
    assert_eq!(
        compared["the_build_ended_before"],
        json!(["app.CartTest"]),
        "{answer}"
    );
}

/// Surefire passes over a class for its name, and nothing else here would know that. To ask the build
/// each time would take its time each time.
#[test]
fn what_the_build_does_not_run_is_asked_once() {
    let project = Project::new();
    project.write("hides", "");
    project.build(ALL);
    let answer = project.alone(ALL);
    assert_eq!(answer["signal"], "NOT_ESTABLISHED", "{answer}");
    let why = "the build that was kept did not run it either";
    assert_eq!(answer["not_run"], json!({ "shop.LabelTest": why }));
    assert_eq!(answer["tests_passed"], 4, "{answer}");

    // By itself there is no JVM of tests to learn from, and it is still known.
    assert_eq!(project.alone("LabelTest")["not_run"]["shop.LabelTest"], why);

    // It can have been for something in the class, such as a tag.
    project.remove("hides");
    let test = "core/src/test/java/shop/LabelTest.java";
    let text = std::fs::read_to_string(project.0.join(test)).unwrap();
    project.write(test, &format!("{text}// a"));
    let asked = project.build("LabelTest");
    assert!(asked.contains("LabelTest.java was not run by"), "{asked}");
    assert_eq!(project.alone("LabelTest")["signal"], "GREEN_SO_FAR");
}

#[test]
fn a_plan_runs_nothing() {
    let project = Project::new();
    let plan = || {
        let (ok, said) = project.axiom("core app", &["--tests", "PriceTest", "--plan"]);
        assert!(ok, "{said}");
        let plan: Value = serde_json::from_str(&said).unwrap();
        plan["plan"][0].clone()
    };
    let first = plan();
    assert_eq!(first["full_build_required"], true, "{first}");
    assert_eq!(first["reason"], "no build was kept yet");
    assert_eq!(project.builds(), 0);
    project.build("PriceTest");
    project.write(
        "core/src/main/java/shop/Price.java",
        &PRICE.replace("100", "10"),
    );
    let second = plan();
    assert_eq!(second["full_build_required"], false, "{second}");
    assert_eq!(
        second["units_to_compile"],
        json!(["core/src/main/java/shop/Price.java"])
    );
    assert_eq!(
        second["units_to_test"],
        json!({ "core": ["shop.PriceTest"] })
    );
    assert_eq!(second, plan(), "and nothing is compiled");
}

/// Without a name it is the tests that the change can break.
#[test]
fn the_tests_of_a_change_are_found() {
    let project = Project::new();
    let (ok, said) = project.axiom("core app", &[]);
    assert!(!ok && said.contains("Nothing changed since HEAD"), "{said}");
    project.write(
        "core/src/main/java/shop/Price.java",
        &PRICE.replace("/ 100", "/ 100 + 0"),
    );
    let (ok, said) = project.axiom("core app", &[]);
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert!(
        ok && answer["tests_passed"] == 5,
        "the build runs all: {answer}"
    );
    let (ok, said) = project.axiom("core app", &[]);
    let answer: Value = serde_json::from_str(&said).unwrap();
    assert!(
        ok && answer["tests_passed"] == 4,
        "without those of Label: {answer}"
    );
}

/// It says which program is started, so whoever sends a change must not have written it.
#[test]
fn what_came_with_the_code_is_not_gone_by() {
    let project = Project::new();
    project.build(ALL);
    project.git(&["add", "-f", ".axiom/quick"]);
    let (ok, said) = project.axiom("core app", &["--tests", ALL]);
    assert!(!ok && said.contains(".axiom/quick is in git"), "{said}");
    assert_eq!(project.builds(), 1);
}
