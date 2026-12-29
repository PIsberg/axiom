//! What runs without a call that names it: when a file is loaded, or because a framework
//! found it. No test leads to such code by the names in it, and the answer to what may be
//! left out said "no test" about a view, a controller and a hook.

mod common;

use axiom_ast::AstIndex;
use common::{Tree, indexed};

fn reaching(index: &AstIndex, symbol: &str) -> Vec<String> {
    index.tests_reaching([symbol]).into_iter().collect()
}

const NONE: [&str; 0] = [];

/// `fill()` at the end of a module is run by whoever imports that.
#[test]
fn what_a_python_file_calls_when_it_is_loaded() {
    let index = indexed(&[
        (
            "boot.py",
            "def fill(s):\n    s['a'] = step()\ndef step():\n    return 1\ndef later():\n    return 1\ndef lone():\n    return 1\ndef other():\n    return 1\nlimit = other\n",
        ),
        ("app/__init__.py", "from .state import STATE\n"),
        ("app/names.py", "from boot import fill as put\n"),
        (
            "app/late.py",
            "from .names import put\nlimit = dict\nput({})\nlimit()\n",
        ),
        (
            "app/state.py",
            "import os\nfrom boot import (\n    fill,\n    later,\n)\nSTATE = {}\nif os.environ.get('X'):\n    pass\nfill(STATE)\n\ndef use():\n    return later()\n",
        ),
        ("examples/show.py", "from boot import lone\nlone()\n"),
        ("other.py", "class Conf:\n    def get(self): pass\n"),
        (
            "tests/test_a.py",
            "import app\n\ndef test_a():\n    assert app\n",
        ),
        ("tests/test_b.py", "def test_b():\n    pass\n"),
        (
            "tests/test_c.py",
            "import app.late\n\ndef test_c():\n    pass\n",
        ),
    ]);
    // The third one runs it by a name that it was given on the way.
    let all = ["tests/test_a.py::test_a", "tests/test_c.py::test_c"];
    assert_eq!(reaching(&index, "boot.py::fill"), all);
    // Another file has a name of its own that is the same.
    assert_eq!(reaching(&index, "boot.py::other"), NONE);
    assert_eq!(reaching(&index, "boot.py::step"), all);
    // A function that is only defined runs nothing, and nobody loads the example.
    assert_eq!(reaching(&index, "boot.py::later"), NONE);
    assert_eq!(reaching(&index, "boot.py::lone"), NONE);
    // What is asked of something from outside the tree is not in it.
    assert_eq!(reaching(&index, "other.py::Conf::get"), NONE);
}

/// pytest loads each conftest.py for the tests below it and calls the hooks for all.
#[test]
fn what_pytest_runs_by_itself() {
    let index = indexed(&[
        (
            "boot.py",
            "def start():\n    return 1\ndef hook():\n    return 1\ndef level():\n    return 1\ndef db():\n    return 1\n",
        ),
        ("web/conftest.py", "from boot import start\n\nstart()\n"),
        (
            "cli/conftest.py",
            "import boot\n\npytest_plugins = ['more_fixtures']\n\ndef pytest_runtest_setup(item):\n    boot.hook()\n",
        ),
        (
            "plugin.py",
            "from boot import level\n\n@pytest.fixture(autouse=True)\ndef always():\n    level()\n    yield\n",
        ),
        ("more_fixtures.py", "import boot\nboot.db()\n"),
        ("web/test_web.py", "def test_web():\n    pass\n"),
        ("cli/test_cli.py", "def test_cli():\n    pass\n"),
    ]);
    let (web, cli) = ("web/test_web.py::test_web", "cli/test_cli.py::test_cli");
    assert_eq!(reaching(&index, "boot.py::start"), [web]);
    assert_eq!(reaching(&index, "boot.py::hook"), [cli, web]);
    assert_eq!(reaching(&index, "boot.py::level"), [cli, web]);
    assert_eq!(reaching(&index, "boot.py::db"), [cli]);
}

/// A view is called by the framework that it was handed to.
#[test]
fn a_python_function_that_was_handed_over() {
    let index = indexed(&[
        (
            "app/__init__.py",
            "from flask import Flask\n\napp = Flask(__name__)\n\nfrom app import views\n",
        ),
        ("app/auth.py", "def needs_login(f):\n    return f\n"),
        ("app/marks.py", "def marked(f):\n    return f\n"),
        (
            "app/views.py",
            "import functools\nimport app.marks as marks, app.auth\nfrom app import app, auth as a\nfrom app.auth import needs_login\n\n@app.route('/')\n@needs_login\ndef index():\n    return text()\n\ndef text():\n    return 'hello'\n\n@functools.lru_cache()\ndef unused():\n    return 1\n\n@marks.marked\n@a.needs_login\ndef plain():\n    return 1\n",
        ),
        (
            "tests/test_web.py",
            "from app import app\n\ndef test_index():\n    app.test_client().get('/')\n",
        ),
        ("tests/test_other.py", "def test_other():\n    pass\n"),
    ]);
    let test = ["tests/test_web.py::test_index"];
    assert_eq!(reaching(&index, "app/views.py::index"), test);
    assert_eq!(reaching(&index, "app/views.py::text"), test);
    assert_eq!(reaching(&index, "app/auth.py::needs_login"), test);
    // A function of a module only looks at what it decorates, as far as anybody can tell.
    assert_eq!(reaching(&index, "app/marks.py::marked"), test);
    assert_eq!(reaching(&index, "app/views.py::plain"), NONE);
    assert_eq!(reaching(&index, "app/views.py::unused"), NONE);
}

/// Django is told its modules by their names in strings, and so is a program that a test
/// starts.
#[test]
fn a_python_module_that_is_named_in_a_string() {
    let index = indexed(&[
        (
            "manage.py",
            "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'site_a.settings')\n",
        ),
        (
            "site_a/settings.py",
            "INSTALLED_APPS = ['django.contrib.admin', 'shop']\nROOT_URLCONF = 'site_a.urls'\n",
        ),
        (
            "site_a/urls.py",
            "from django.urls import path\nfrom shop import views\n\nurlpatterns = [path('', views.index)]\n",
        ),
        ("shop/__init__.py", ""),
        (
            "shop/apps.py",
            "from django.apps import AppConfig\n\nclass Shop(AppConfig):\n    def ready(self):\n        from shop import signals\n",
        ),
        ("shop/signals.py", "from hooks import connect\nconnect(1)\n"),
        ("hooks.py", "def connect(x):\n    return 1\n"),
        ("shop/views.py", "def index(request):\n    return 1\n"),
        (
            "shop/tests.py",
            "from django.test import TestCase\n\nclass T(TestCase):\n    def test_index(self):\n        self.client.get('/')\n",
        ),
        (
            "tool.py",
            "def helper():\n    return 1\n\ndef main():\n    helper()\n\nif __name__ == '__main__':\n    main()\n",
        ),
        (
            "tests/test_tool.py",
            "import subprocess\n\ndef test_tool():\n    subprocess.run(['python', 'tool.py'])\n",
        ),
        (
            "tests/test_name.py",
            "import tool\n\ndef test_name():\n    assert tool.__name__\n",
        ),
    ]);
    let all = [
        "shop/tests.py::T::test_index",
        "tests/test_name.py::test_name",
        "tests/test_tool.py::test_tool",
    ];
    assert_eq!(reaching(&index, "shop/views.py::index"), all);
    assert_eq!(reaching(&index, "hooks.py::connect"), all);
    // What is run as a program only is not run by an import.
    assert_eq!(reaching(&index, "tool.py::helper"), all[2..]);
}

/// A module of JavaScript runs from top to bottom for whoever imports it, and the set-up
/// files of a runner do for every test.
#[test]
fn what_a_script_calls_when_it_is_loaded() {
    let tree = Tree::of(&[
        (
            "src/boot.ts",
            "export function fill() {\n  return step();\n}\nfunction step() {\n  return 1;\n}\nexport function later() {\n  return 1;\n}\nexport const lazy = () => later();\n",
        ),
        (
            "src/lib/index.ts",
            "import { fill, later } from '../boot';\n\nfill();\n\nexport function use() {\n  return later();\n}\n\nexport class Door {\n  open(): number {\n    return later();\n  }\n}\n",
        ),
        ("src/log.ts", "export function log() {\n  return 1;\n}\n"),
        (
            "src/start.ts",
            "export default function begin() {\n  return 1;\n}\n",
        ),
        (
            "src/ready.js",
            "module.exports = function ready() {\n  return 1;\n};\n",
        ),
        (
            "src/go.ts",
            "function go() {\n  return 1;\n}\nexport { go as run };\n",
        ),
        (
            "src/all.ts",
            "export { default as start } from './start';\n",
        ),
        (
            "test/c.test.ts",
            "import { start } from '../src/all';\nimport { run } from '../src/go';\nconst isReady = require('../src/ready');\nstart();\nconst ran = [run(), isReady()];\ntest('c', () => {\n  expect(1).toBe(1);\n});\n",
        ),
        (
            "test/setup.ts",
            "import { log } from '../src/log';\nlog();\n",
        ),
        (
            "vitest.config.ts",
            "export default {\n  resolve: { alias: { '@': './src/lib' } },\n  test: { setupFiles: ['./test/setup.ts'] },\n};\n",
        ),
        (
            "test/a.test.ts",
            "import '../src/lib';\ntest('a', () => {\n  expect(1).toBe(1);\n});\n",
        ),
        (
            "test/b.test.ts",
            "test('b', () => {\n  expect(1).toBe(1);\n});\n",
        ),
    ]);
    let index = tree.scan();
    let (a, b) = ("test/a.test.ts::a", "test/b.test.ts::b");
    let c = "test/c.test.ts::c";
    assert_eq!(reaching(&index, "src/start.ts::begin"), [c]);
    assert_eq!(reaching(&index, "src/ready.js::ready"), [c]);
    assert_eq!(reaching(&index, "src/go.ts::go"), [c]);
    assert_eq!(reaching(&index, "src/boot.ts::fill"), [a]);
    assert_eq!(reaching(&index, "src/boot.ts::step"), [a]);
    assert_eq!(reaching(&index, "src/boot.ts::later"), NONE);
    assert_eq!(reaching(&index, "src/log.ts::log"), [a, b, c]);
}

/// An `init` runs for whoever imports the package, at any distance.
#[test]
fn what_a_go_package_does_when_it_is_loaded() {
    let tree = Tree::of(&[
        ("go.mod", "module example.com/m\n\ngo 1.22\n"),
        (
            "store/store.go",
            "package store\n\nvar m = map[string]int{}\n\nfunc init() {\n\tfill()\n}\n\nfunc fill() {\n\tm[\"a\"] = 1\n}\n\nfunc lone() {}\n",
        ),
        (
            "mid/mid.go",
            "package mid\n\nimport _ \"example.com/m/store\"\n\nfunc Val() int { return 1 }\n",
        ),
        (
            "top/top_test.go",
            "package top\n\nimport (\n\t\"testing\"\n\n\t\"example.com/m/mid\"\n)\n\nfunc TestVal(t *testing.T) {\n\tmid.Val()\n}\n",
        ),
        (
            "other/other_test.go",
            "package other\n\nimport \"testing\"\n\nfunc TestOther(t *testing.T) {}\n",
        ),
    ]);
    let index = tree.scan();
    let test = ["top/top_test.go::TestVal"];
    assert_eq!(reaching(&index, "store/store.go::fill"), test);
    assert_eq!(reaching(&index, "store/store.go::lone"), NONE);
}

/// A container finds what is annotated, and a test that starts one can reach all of it.
#[test]
fn what_a_container_finds() {
    let index = indexed(&[
        (
            "src/main/java/p/HelloController.java",
            "package p;\n\n@RestController\nclass HelloController {\n    @GetMapping(\"/\")\n    String hello() {\n        return new Words().hello();\n    }\n}\n",
        ),
        (
            "src/main/java/p/Words.java",
            "package p;\n\nclass Words {\n    String hello() {\n        return \"hello\";\n    }\n}\n",
        ),
        (
            "src/main/java/p/Plain.java",
            "package p;\n\n@SuppressWarnings(\"unused\")\nclass Plain {\n    int one() {\n        return 1;\n    }\n}\n",
        ),
        (
            "src/test/java/p/WebTest.java",
            "package p;\n\nimport org.springframework.boot.test.context.SpringBootTest;\n\n@SpringBootTest\nabstract class WebBase {\n}\n\nclass WebTest extends WebBase {\n    @Test\n    void hello() {\n        mvc.perform(get(\"/\"));\n    }\n}\n",
        ),
        (
            "src/test/java/p/FarTest.java",
            "package p;\n\nclass FarTest extends WebBase {\n    @Test\n    void far() {\n    }\n}\n",
        ),
        (
            "src/test/java/p/ByHandTest.java",
            "package p;\n\nclass ByHandTest {\n    @Test\n    void byHand() {\n        App.start();\n    }\n}\n",
        ),
        (
            "src/test/java/p/App.java",
            "package p;\n\nclass App {\n    static void start() {\n        new AnnotationConfigApplicationContext(\"p\");\n    }\n}\n\nclass Slot {\n    int get() {\n        return 1;\n    }\n}\n",
        ),
        (
            "src/test/java/p/Fakes.java",
            "package p;\n\n@TestConfiguration\nclass Fakes {\n    Object clock() {\n        return null;\n    }\n}\n",
        ),
        (
            "src/test/java/q/SlotTest.java",
            "package q;\n\n/** Not a SpringBootTest. */\nclass SlotTest {\n    @Test\n    void slot() {\n        new Slot().get();\n    }\n}\n",
        ),
        (
            "src/test/java/q/Slot.java",
            "package q;\n\nclass Slot {\n    int get() {\n        return 2;\n    }\n}\n",
        ),
        (
            "src/test/java/p/NamedTest.java",
            "package p;\n\n@DisplayName(\"a name\")\nclass NamedTest {\n    @Test\n    void named() {\n        word();\n    }\n\n    static String word() {\n        return \"a\";\n    }\n}\n",
        ),
        (
            "src/test/java/p/PlainTest.java",
            "package p;\n\nclass PlainTest {\n    @Test\n    void one() {\n    }\n}\n",
        ),
    ]);
    let test = ["p.ByHandTest::byHand", "p.FarTest::far", "p.WebTest::hello"];
    // What only has the name of something in the file of such a test is not reached by it.
    assert_eq!(reaching(&index, "p.HelloController::hello"), test);
    assert_eq!(reaching(&index, "p.Words::hello"), test);
    assert_eq!(reaching(&index, "p.Fakes::clock"), test);
    // Java's own annotations are for the compiler, and nobody looks for a test class.
    assert_eq!(reaching(&index, "p.Plain::one"), NONE);
    assert_eq!(
        reaching(&index, "p.NamedTest::word"),
        ["p.NamedTest::named"]
    );
}

/// A `ServiceLoader` finds it by the name of what it provides.
#[test]
fn what_is_provided_for_a_service() {
    let tree = Tree::of(&[
        (
            "src/main/java/p/Door.java",
            "package p;\n\npublic interface Door {\n    int level();\n}\n",
        ),
        (
            "src/main/java/p/Iron.java",
            "package p;\n\npublic class Iron implements Door {\n    public int level() {\n        return 1;\n    }\n}\n",
        ),
        (
            "src/main/java/p/Wood.java",
            "package p;\n\npublic class Wood implements Door, Plugin {\n    public int level() {\n        return 2;\n    }\n}\n",
        ),
        (
            "src/main/java/module-info.java",
            "module p {\n    provides p.Door with\n        p.Iron, p.Wood;\n}\n",
        ),
        (
            "src/test/java/p/DoorTest.java",
            "package p;\n\nclass DoorTest {\n    @Test\n    void level() {\n        ServiceLoader.load(Door.class);\n    }\n}\n",
        ),
        (
            "src/test/java/p/OtherTest.java",
            "package p;\n\nclass OtherTest {\n    @Test\n    void other() {\n    }\n}\n",
        ),
    ]);
    let index = tree.scan();
    let test = ["p.DoorTest::level"];
    assert_eq!(reaching(&index, "p.Iron::level"), test);
    assert_eq!(reaching(&index, "p.Wood::level"), test);
    // Who asks for a service that is not of this tree is not known.
    index.provides("org.junit.Extension", ["p.Wood"]);
    assert_eq!(
        reaching(&index, "p.Wood::level"),
        ["p.DoorTest::level", "p.OtherTest::other"]
    );
}

/// A package that offers what its modules have, by a function that puts it all into a table and
/// one that wraps it. Both run while it is loaded, and what they are given does not.
#[test]
fn a_function_that_is_only_kept_does_not_run_on_load() {
    let offers = |table: &str, wrap: &str| {
        let package = format!(
            "from . import tool

def _offer():
{table}

def _wrap(f):
    def inner(*args):
        _offer()
        return f(*args)
{wrap}

_offer()
work = _wrap(tool.work)
"
        );
        let index = indexed(&[
            ("shop/__init__.py", package.as_str()),
            ("shop/tool.py", "def work():\n    return 1\n"),
            (
                "tests/test_work.py",
                "import shop\n\ndef test_work():\n    shop.work()\n",
            ),
            (
                "tests/test_name.py",
                "import shop\n\ndef test_name():\n    assert shop.__name__\n",
            ),
        ]);
        reaching(&index, "shop/tool.py::work")
    };
    let work = "tests/test_work.py::test_work";
    let all = ["tests/test_name.py::test_name", work];
    let kept = "    table = {'work': tool.work}\n    globals().update(table)";
    assert_eq!(offers(kept, "    return inner"), [work]);
    // It runs when the table is gone through, when it is given away and when it is called.
    let runs = [
        "    table = {'work': tool.work}\n    for one in table.values():\n        one()",
        "    table = {'work': tool.work}\n    tool.start(table)",
        "    table = [tool.work]\n    table[0]()",
        "    tool.work()",
        "    print(f'{tool.work()}')",
    ];
    for table in runs {
        assert_eq!(offers(table, "    return inner"), all, "{table}");
    }
    assert_eq!(offers(kept, "    f()\n    return inner"), all);
    assert_eq!(offers(kept, "    inner()\n    return inner"), all);
}

/// Python asks a module for what it does not have, and so does each tool that looks at it.
#[test]
fn a_module_that_answers_for_any_name() {
    let text = "def __getattr__(name):\n    raise AttributeError(name)\n";
    let index = indexed(&[
        ("shop/__init__.py", text),
        (
            "tests/test_a.py",
            "import shop\n\ndef test_a():\n    assert shop\n",
        ),
        ("tests/test_b.py", "def test_b():\n    pass\n"),
    ]);
    let symbol = "shop/__init__.py::__getattr__";
    assert_eq!(reaching(&index, symbol), ["tests/test_a.py::test_a"]);
}

/// A function on one line does what stands behind its header.
#[test]
fn a_function_on_one_line_runs_on_load_as_well() {
    let index = indexed(&[
        (
            "shop/__init__.py",
            "from . import tool

def _call(f, *more): return f()

def _offer(): tool.other()

_call(tool.work)
_offer()
",
        ),
        (
            "shop/tool.py",
            "def work():\n    return 1\n\ndef other():\n    return 1\n",
        ),
        (
            "tests/test_a.py",
            "import shop\n\ndef test_a():\n    assert shop\n",
        ),
    ]);
    for symbol in ["work", "other"] {
        let tests = reaching(&index, &format!("shop/tool.py::{symbol}"));
        assert_eq!(tests, ["tests/test_a.py::test_a"], "{symbol}");
    }
}
