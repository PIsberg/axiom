"""Ask `axiom quick` and Maven the same questions and fail where they answer differently.

The tests in Rust have a build of their own, with a JUnit of 60 lines. Here it is the real Maven,
Surefire, JUnit 6 and JUnit 4: what they call a test, how they start its JVM, what they tell it
about tags and parameters, and what their compiler plugin writes are theirs to change.

A project of two modules is built once. Then each change is made, and `axiom quick --check` runs
the tests without the build and with it. It has to answer without the build, or nothing was
compared, and it has to say what Maven says.
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

POM = """<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>shop</groupId>
  <artifactId>shop</artifactId>
  <version>1</version>
  <packaging>pom</packaging>
  <modules><module>core</module><module>app</module></modules>
  <properties>
    <maven.compiler.release>17</maven.compiler.release>
    <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
  </properties>
  <build><pluginManagement><plugins>
    <plugin><artifactId>maven-compiler-plugin</artifactId><version>3.16.0</version></plugin>
    <plugin><artifactId>maven-resources-plugin</artifactId><version>3.5.0</version></plugin>
    <plugin>
      <artifactId>maven-surefire-plugin</artifactId><version>3.7.0</version>
      <configuration>
        <argLine>-Xmx256m</argLine>
        <systemPropertyVariables><shop.mode>open</shop.mode></systemPropertyVariables>
      </configuration>
    </plugin>
  </plugins></pluginManagement></build>
</project>
"""


# One run of the tests without those with a tag, and one of its own for some of them.
RUNS = """<build><plugins><plugin><artifactId>maven-surefire-plugin</artifactId>
  <configuration><properties>
    <configurationParameters>shop.word = b c</configurationParameters>
  </properties></configuration>
  <executions>
    <execution><id>default-test</id><configuration>
      <excludedGroups>slow, alone</excludedGroups>
    </configuration></execution>
    <execution><id>alone</id><goals><goal>test</goal></goals><configuration>
      <groups>alone</groups>
      <reuseForks>false</reuseForks>
      <reportsDirectory>${project.build.directory}/alone-reports</reportsDirectory>
      <systemPropertyVariables><shop.alone>yes</shop.alone></systemPropertyVariables>
    </configuration></execution>
  </executions>
</plugin></plugins></build>"""


def module(name, dependencies, more=""):
    dependencies = "".join(
        f"<dependency><groupId>{group}</groupId><artifactId>{artifact}</artifactId>"
        f"<version>{version}</version><scope>{scope}</scope></dependency>"
        for group, artifact, version, scope in dependencies
    )
    return f"""<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <parent><groupId>shop</groupId><artifactId>shop</artifactId><version>1</version></parent>
  <artifactId>{name}</artifactId>
  <dependencies>{dependencies}</dependencies>
  {more}
</project>
"""


PRICE = """package shop;

public record Price(int cents) {
    public static final int TAX = 25;

    public int total() {
        return cents + cents * TAX / 100;
    }

    String currency() throws java.io.IOException {
        try (var in = Price.class.getResourceAsStream("currency.txt")) {
            return new String(in.readAllBytes()).trim();
        }
    }
}
"""

PRICE_TEST = """package shop;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.List;
import java.util.stream.Stream;
import org.junit.jupiter.api.Disabled;
import org.junit.jupiter.api.DynamicTest;
import org.junit.jupiter.api.Nested;
import org.junit.jupiter.api.Tag;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.TestFactory;
import org.junit.jupiter.api.extension.BeforeAllCallback;
import org.junit.jupiter.api.extension.RegisterExtension;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;

class PriceTest {
    @Test
    void isOpen() {
        assertEquals("open", System.getProperty("shop.mode"));
    }

    @Test
    void readsTheCurrency() throws Exception {
        assertEquals("kr", new Price(1).currency());
    }

    @ParameterizedTest
    @CsvSource({"100, 125", "200, 250", "0, 0"})
    void adds(int cents, int total) {
        assertEquals(total, new Price(cents).total());
    }

    @TestFactory
    Stream<DynamicTest> many() {
        return List.of(4, 8).stream()
                .map(n -> DynamicTest.dynamicTest("of " + n, () -> assertEquals(n * 5 / 4, new Price(n).total())));
    }

    private static String word;

    @RegisterExtension
    static final BeforeAllCallback ASKS =
            context -> word = context.getConfigurationParameter("shop.word").orElse("none");

    @Test
    void isTold() {
        assertEquals("b c", word);
    }

    @Tag("slow")
    @Test
    void isNotRun() {
        throw new AssertionError("it has a tag that is left out");
    }

    @Tag("alone")
    @Test
    void runsAlone() {
        assertEquals("yes", System.getProperty("shop.alone"));
        assertEquals(5, new Price(4).total());
    }

    @Disabled("not yet")
    @Test
    void waits() {}

    @Nested
    class OfNothing {
        @Test
        void isNothing() {
            assertEquals(0, new Price(0).total());
        }
    }
}
"""

CART = """package app;

import shop.Price;

public class Cart {
    public int sum() {
        int all = new Price(100).total();
        return all + new Price(200).total();
    }

    public int tax() {
        return Price.TAX;
    }
}
"""

CART_TEST = """package app;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class CartTest {
    @Test
    public void sums() {
        assertEquals(375, new Cart().sum());
    }

    @Test
    public void taxes() {
        assertEquals(25, new Cart().tax());
    }
}
"""

OTHER_TEST = """package shop;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

class OtherTest {
    @Test
    void isCheap() {
        assertEquals(1, new Price(1).total());
    }
}
"""

SLOW_TEST = """package shop;

import org.junit.jupiter.api.Tag;
import org.junit.jupiter.api.Test;

@Tag("slow")
class SlowTest {
    @Test
    void waits() {}
}
"""

PRICE_AT = "core/src/main/java/shop/Price.java"
TEST_AT = "core/src/test/java/shop/PriceTest.java"
OTHER_TEST_AT = "core/src/test/java/shop/OtherTest.java"
SLOW_TEST_AT = "core/src/test/java/shop/SlowTest.java"
CART_AT = "app/src/main/java/app/Cart.java"
FILES = {
    "pom.xml": POM,
    "core/pom.xml": module("core", [("org.junit.jupiter", "junit-jupiter", "6.1.3", "test")], RUNS),
    "app/pom.xml": module("app", [("shop", "core", "1", "compile"), ("junit", "junit", "4.13.2", "test")]),
    PRICE_AT: PRICE,
    "core/src/main/resources/shop/currency.txt": "kr\n",
    TEST_AT: PRICE_TEST,
    OTHER_TEST_AT: OTHER_TEST,
    CART_AT: CART,
    "app/src/test/java/app/CartTest.java": CART_TEST,
    ".gitignore": "target/\n",
}

# What is changed, and what both have to say to it.
CHANGES = [
    ("nothing", {}, "GREEN_SO_FAR"),
    ("a body", {PRICE_AT: PRICE.replace("cents + cents", "cents - cents")}, "RED"),
    ("a constant", {PRICE_AT: PRICE.replace("TAX = 25", "TAX = 50")}, "RED"),
    ("a declaration", {PRICE_AT: PRICE.replace("int total()", "long total()")}, "RED"),
    ("a declaration and who uses it", {
        PRICE_AT: PRICE.replace("total()", "inAll()"),
        CART_AT: CART.replace("total()", "inAll()"),
        TEST_AT: PRICE_TEST.replace("total()", "inAll()"),
        OTHER_TEST_AT: OTHER_TEST.replace("total()", "inAll()"),
    }, "GREEN_SO_FAR"),
    ("a resource", {"core/src/main/resources/shop/currency.txt": "eur\n"}, "RED"),
    ("a test", {TEST_AT: PRICE_TEST.replace("0, 0", "1, 2")}, "RED"),
    ("a new type", {
        "core/src/main/java/shop/Free.java": "package shop;\n\npublic interface Free {\n    int NOTHING = 0;\n}\n",
        CART_AT: CART.replace("return all", "return shop.Free.NOTHING + all"),
    }, "GREEN_SO_FAR"),
]


def main():
    axiom = str(Path(sys.argv[1]).resolve())
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
        root = Path(directory) / "a shop"
        for name, text in FILES.items():
            write(root, name, text)
        for args in (["init", "-q"], ["add", "-A"]):
            subprocess.run(["git", *args], cwd=root, check=True, stdin=subprocess.DEVNULL)

        # Nobody here has the tag of the second run, so Surefire does not start a JVM for it, and
        # the tests with the tag would not be missed.
        for tests, why in (("OtherTest,CartTest", "no build was kept"), ("PriceTest", "has a tag")):
            answer = quick(axiom, root, tests=tests)
            [run] = answer["runs"]
            if (
                answer["signal"] != "GREEN_SO_FAR"
                or "next_time_the_build_again" in run
                or why not in run.get("why_the_build", "")
            ):
                sys.exit(f"{tests} should have been built because {why}: {json.dumps(answer, indent=1)}")
            print(f"the build took {run['seconds']} s: {run['why_the_build']}")
        wrong = 0
        for name, files, signal in CHANGES:
            for file, text in files.items():
                write(root, file, text)
            answer = quick(axiom, root, "--check")
            for file in files:
                if file in FILES:
                    write(root, file, FILES[file])
                else:
                    (root / file).unlink()
            [run] = answer["runs"]
            compared = answer.get("compared_with_the_build", [])
            is_right = (
                answer["signal"] == signal
                and run["ran_by"] == "axiom"
                and len(compared) == 1
                and not compared[0]["differences"]
            )
            if is_right:
                [one] = compared
                print(f"ok: {name}, {signal}, in {one['quick_seconds']} s, and in {one['build_seconds']} s by Maven")
            else:
                wrong += 1
                print(f"WRONG: {name}, expected {signal}: {json.dumps(answer, indent=1)}")
        # Surefire passes over a class when none of its tests has the right tags. The build is asked
        # once, and that takes JVMs that come to their end, which a hook of ours sees.
        write(root, SLOW_TEST_AT, SLOW_TEST)
        quick(axiom, root, "--check", tests="SlowTest,OtherTest")
        answer = quick(axiom, root, tests="SlowTest,OtherTest")
        [run] = answer["runs"]
        why = answer.get("not_run", {}).get("shop.SlowTest", "")
        if run["ran_by"] != "axiom" or "did not run it either" not in why or answer["tests_passed"] != 1:
            sys.exit(f"SlowTest should be known as one that no build runs: {json.dumps(answer, indent=1)}")
        print("ok: a class that no build runs is named")
    if wrong:
        sys.exit(f"{wrong} of {len(CHANGES)} were not answered as Maven does")


def write(root, name, text):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def quick(axiom, root, *args, tests="*Test"):
    command = [axiom, "quick", "--tests", tests, "--format", "json", *args]
    run = subprocess.run(command, cwd=root, capture_output=True, text=True, encoding="utf-8", errors="replace")
    try:
        return json.loads(run.stdout)
    except ValueError:
        sys.exit(f"{command} exited with {run.returncode}: {run.stdout}{run.stderr}")


if __name__ == "__main__":
    main()
