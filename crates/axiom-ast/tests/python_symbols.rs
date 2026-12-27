//! What a Python file declares, and what runs for a test in it.
//!
//! The parser went line by line and kept one class name. `testOpens` in a
//! `unittest.TestCase` was a function that nobody runs, a class or function inside
//! another lost its owner, and a pytest fixture was a function that nothing calls.

mod common;

use common::{Tree, indexed, kind, selected};

fn keys(file: &str, text: &str) -> Vec<String> {
    indexed(&[(file, text)]).symbol_paths()
}

#[test]
fn a_symbol_is_keyed_by_what_it_is_in() {
    let text = "import os

LIMIT: int = 5
app = make(
    1,
)
a, (b, c) = 1, (2, 3)
__all__ = ['Gate']
if os.name == 'nt': d, SHORT = {'x': 1}, 2; e = 3
else: SHORT = lambda x: x == 4
for i in range(3): app[i] = i


class Gate(
    Base,
    metaclass=Meta,
):
    depth = 1

    class Lock:
        def open(self): pass

    if os.name == 'nt':
        def open(self):
            def inner():
                pass
            return inner

    async   def close(
        self,
        why='''
def not_this():
    ''',
    ):
        x = 1
        return x


def pick[T](of: T) -> T:
    class Local:
        def run(self): ...
    return of
async def last(): return 1
";
    assert_eq!(
        keys("src/gate.py", text),
        [
            "src/gate.py::Gate",
            "src/gate.py::Gate::Lock",
            "src/gate.py::Gate::Lock::open",
            "src/gate.py::Gate::close",
            "src/gate.py::Gate::open",
            "src/gate.py::Gate::open::inner",
            "src/gate.py::LIMIT",
            "src/gate.py::SHORT",
            "src/gate.py::a",
            "src/gate.py::app",
            "src/gate.py::b",
            "src/gate.py::c",
            "src/gate.py::d",
            "src/gate.py::e",
            "src/gate.py::last",
            "src/gate.py::pick",
            "src/gate.py::pick::Local",
            "src/gate.py::pick::Local::run",
        ]
    );
    let index = indexed(&[("src/gate.py", text)]);
    let close = index.get_symbol("src/gate.py::Gate::close").unwrap();
    assert_eq!(close.source_range, (29, 34));
    assert!(
        close
            .signature
            .unwrap()
            .starts_with("async def close( self, why='''")
    );
}

/// A bracket that does not close ends where the next declaration starts.
#[test]
fn a_missing_bracket_hides_no_declaration() {
    let text = "x = (1,\n\ndef first():\n    return [1, 2\n\n@mark\ndef second():\n    pass\n\nclass Third:\n    pass\n";
    assert_eq!(
        keys("a.py", text),
        ["a.py::Third", "a.py::first", "a.py::second", "a.py::x"]
    );
}

/// As pytest and unittest collect them. `More` runs what it inherits under its own name.
#[test]
fn a_test_is_what_the_runners_run() {
    let text = "import unittest
from base import GateContract


class GateCase(unittest.TestCase):
    def testOpens(self): pass
    def test_closes(self): pass
    def tester(self): pass
    def helper(self): pass
    def setUp(self): pass


class More(GateCase):
    def testMore(self): pass


class TestPlain:
    def test_it(self):
        def test_inside(): pass
    def testing(self): pass


class FakeGate:
    def test_mode(self): pass


class TestIron(GateContract):
    def make(self): return 1


class TestData:
    pass


def testable(): pass


@pytest.fixture
def test_client(): pass


async def test_async(): pass
";
    let tests = |file: &str| {
        let index = indexed(&[(file, text)]);
        let of_file = |key: String| key.split_once("::").unwrap().1.to_string();
        let all = index.test_symbol_paths().into_iter().map(of_file);
        all.collect::<Vec<_>>()
    };
    let everywhere = [
        "GateCase::testOpens",
        "GateCase::test_closes",
        "GateCase::tester",
        "More",
        "More::testMore",
        "TestIron",
        "TestPlain::test_it",
        "test_async",
    ];
    assert_eq!(tests("src/gate.py"), everywhere);
    let mut in_a_test_file = everywhere.to_vec();
    in_a_test_file.extend(["TestPlain::testing", "testable"]);
    in_a_test_file.sort_unstable();
    assert_eq!(tests("tests/test_gate.py"), in_a_test_file);
}

const GATE: (&str, &str) = (
    "src/gate.py",
    "class Gate:
    def __init__(self):
        self.depth = 0

    def __enter__(self):
        return self

    @property
    def level(self):
        return self.depth


def other():
    return 1
",
);

/// Which of the tests `it` and `other` in a file a change to `Gate` selects.
fn reached(body: &str) -> (bool, bool) {
    let index = indexed(&[GATE, ("tests/test_gate.py", body)]);
    let tests = selected(&index, "Gate", 1);
    let has = |name: &str| tests.iter().any(|t| t.ends_with(&format!("::{name}")));
    (has("test_it"), has("test_other"))
}

#[test]
fn a_test_has_what_runs_for_it() {
    let only_it = [
        (
            "its own code",
            "def test_it():\n    Gate()\n\ndef test_other():\n    pass\n",
        ),
        (
            "a fixture",
            "import pytest\n\n@pytest.fixture\ndef gate():\n    return Gate()\n\ndef test_it(gate):\n    pass\n\ndef test_other(tmp_path):\n    pass\n",
        ),
        (
            "a fixture of a fixture, by another name",
            "import pytest\n\n@pytest.fixture(name='opened')\ndef _gate():\n    return Gate()\n\n@pytest.fixture\ndef house(opened):\n    return 1\n\ndef test_it(house: int, other=1, *rest):\n    pass\n\ndef test_other(_gate, house=1):\n    pass\n",
        ),
        (
            "a fixture it names in a string",
            "import pytest\n\n@pytest.fixture\ndef gate():\n    return Gate()\n\n@pytest.mark.usefixtures('gate')\ndef test_it():\n    pass\n\ndef test_other():\n    'gate'\n",
        ),
        (
            "its decorator",
            "@parametrize('x', [Gate(), 1])\ndef test_it(x):\n    pass\n\ndef test_other():\n    pass\n",
        ),
        (
            "the set-up of its class",
            "class A(TestCase):\n    def setUp(self):\n        self.gate = Gate()\n\n    def test_it(self):\n        pass\n\nclass B(TestCase):\n    def test_other(self):\n        pass\n",
        ),
        (
            "what its class says",
            "class A(TestCase):\n    gate = Gate()\n\n    def test_it(self):\n        pass\n\ndef test_other():\n    pass\n",
        ),
        (
            "an automatic fixture of its class",
            "class TestA:\n    @pytest.fixture(autouse=True)\n    def gate(self):\n        Gate()\n\n    def test_it(self):\n        pass\n\ndef test_other():\n    pass\n",
        ),
    ];
    for (how, body) in only_it {
        assert_eq!(reached(body), (true, false), "{how}");
    }
    let every_test = [
        (
            "the top of the file",
            "GATE = Gate()\n\ndef test_it():\n    pass\n\ndef test_other():\n    pass\n",
        ),
        (
            "set-up of the module",
            "def setup_module():\n    Gate()\n\ndef test_it():\n    pass\n\ndef test_other():\n    pass\n",
        ),
        (
            "an automatic fixture",
            "def test_it():\n    pass\n\n@pytest.fixture(\n    autouse=True,\n)\ndef gate():\n    with Gate():\n        yield\n\ndef test_other():\n    pass\n",
        ),
    ];
    for (how, body) in every_test {
        assert_eq!(reached(body), (true, true), "{how}");
    }
    let import = "from gate import Gate\n\ndef test_it():\n    pass\n";
    assert_eq!(reached(import), (false, false));
}

/// A fixture is looked for in the file, and then in each conftest.py above it.
#[test]
fn a_fixture_comes_from_the_nearest_conftest() {
    let index = indexed(&[
        GATE,
        (
            "tests/conftest.py",
            "@fixture\ndef door():\n    return Gate()\n",
        ),
        (
            "tests/iron/conftest.py",
            "@fixture\ndef door():\n    return other()\n\n@fixture(autouse=True)\ndef always():\n    Gate()\n",
        ),
        ("tests/test_a.py", "def test_a(door):\n    pass\n"),
        ("tests/iron/test_b.py", "def test_b():\n    pass\n"),
        (
            "elsewhere/test_c.py",
            "def test_c(door):\n    pass\n\ndef test_d(): pass\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "Gate", 1),
        [
            "elsewhere/test_c.py::test_c",
            "tests/iron/test_b.py::test_b",
            "tests/test_a.py::test_a"
        ]
    );
}

/// Set-up that a class inherits runs for its tests, wherever it is written.
#[test]
fn a_test_has_the_set_up_its_class_inherits() {
    let index = indexed(&[
        GATE,
        (
            "tests/base.py",
            "class Base(TestCase):\n    def setUp(self):\n        self.gate = Gate()\n\nclass Middle(Base):\n    pass\n",
        ),
        (
            "tests/test_a.py",
            "from base import Middle as M\nimport base\n\nclass A(M):\n    def test_a(self):\n        pass\n\nclass B(base.Middle):\n    def testB(self):\n        pass\n\nclass C(TestCase):\n    def test_c(self):\n        pass\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "Gate", 1),
        ["tests/test_a.py::A::test_a", "tests/test_a.py::B::testB"]
    );
}

/// Nobody writes `__enter__`, and reading a property is no call.
#[test]
fn a_method_that_is_run_by_other_means_is_reached() {
    let index = indexed(&[
        GATE,
        (
            "tests/test_gate.py",
            "def test_level():\n    assert Gate().level == 0\n\ndef test_other():\n    other()\n",
        ),
    ]);
    let test = ["tests/test_gate.py::test_level"];
    for name in ["Gate::__init__", "Gate::__enter__"] {
        assert_eq!(selected(&index, name, 1), test, "{name}");
    }
    assert_eq!(selected(&index, "Gate::level", 2), test);
}

/// A property is read off anything, as a method is called on anything.
#[test]
fn a_property_is_reached_by_its_name() {
    let index = indexed(&[
        GATE,
        (
            "tests/test_gate.py",
            "import pkg\n\ndef test_level(house):\n    assert house.gate().level\n    house.other = 1\n\ndef test_other(house):\n    assert house.depth and pkg.a.b.other\n",
        ),
    ]);
    assert_eq!(
        selected(&index, "Gate::level", 1),
        ["tests/test_gate.py::test_level"]
    );
    assert_eq!(
        selected(&index, "other", 1),
        ["tests/test_gate.py::test_other"]
    );
}

/// A function can be handed on, renamed or wrapped, and none of that is a call of it.
#[test]
fn a_name_is_used_without_being_called() {
    let index = indexed(&[
        (
            "src/shop.py",
            "def open_shop(): pass\ndef close_shop(): pass\ndef paid(f): return f\n\nlimit = 3\napp = object()\napp.add(open_shop)\n\n@paid\ndef buy(): return limit\n\ndef idle(limit=1): run(limit=2)\n",
        ),
        (
            "tests/test_shop.py",
            "import shop\nfrom shop import (open_shop as start, close_shop)\nfrom shop import app\n\ndef test_start():\n    run(start)\n\ndef test_close():\n    map(close_shop, [1])\n\ndef test_app():\n    with app: pass\n\ndef test_limit():\n    assert shop.limit < app.limit\n\ndef test_own(limit):\n    return limit\n",
        ),
    ]);
    let users = |name: &str| {
        let mut users: Vec<String> = Vec::new();
        for key in index.symbol_paths() {
            let node = index.get_symbol(&key).unwrap();
            let short = |dep: &String| dep == name || dep.ends_with(&format!("::{name}"));
            if node.dependencies.iter().any(short) {
                users.push(key.rsplit("::").next().unwrap().to_string());
            }
        }
        users
    };
    assert_eq!(users("open_shop"), ["app", "test_start"]);
    assert_eq!(users("close_shop"), ["test_close"]);
    assert_eq!(users("paid"), ["buy"]);
    assert_eq!(users("limit"), ["buy", "test_limit"]);
    assert_eq!(users("app"), ["test_app", "test_limit"]);
}

/// A class whose tests are in the index does not stand for them, unless it has more.
#[test]
fn a_class_is_a_test_when_it_inherits_some() {
    let index = indexed(&[
        (
            "tests/contract.py",
            "class Contract:\n    def test_opens(self):\n        self.make()\n",
        ),
        (
            "tests/test_iron.py",
            "class TestIron(Contract):\n    def make(self):\n        return Iron()\n\n    def test_shines(self):\n        pass\n\nclass TestOwn(TestCase):\n    def test_own(self):\n        pass\n",
        ),
        ("src/iron.py", "class Iron:\n    pass\n"),
    ]);
    assert_eq!(
        kind(&index, "tests/test_iron.py::TestIron").as_deref(),
        Some("test")
    );
    assert_eq!(
        kind(&index, "tests/test_iron.py::TestOwn").as_deref(),
        Some("class")
    );
    assert_eq!(
        selected(&index, "Iron", 2),
        ["tests/test_iron.py::TestIron"]
    );
}

/// The hash of a function covers what is written on it, and an edit elsewhere is not one.
#[test]
fn a_hash_covers_the_decorators_and_the_whole_body() {
    let tree = Tree::of(&[]);
    let hash = |text: &str| {
        tree.write("a.py", text);
        tree.scan().get_symbol("a.py::f").unwrap().hash
    };
    let first = hash(
        "@mark(1)\ndef f(\n    a,\n):\n    x = '''\nat the margin\n'''\n    return 1\n\n\nb = 1\n",
    );
    assert_ne!(
        first,
        hash(
            "@mark(2)\ndef f(\n    a,\n):\n    x = '''\nat the margin\n'''\n    return 1\n\n\nb = 1\n"
        )
    );
    assert_ne!(
        first,
        hash(
            "@mark(1)\ndef f(\n    a,\n):\n    x = '''\nat the margin\n'''\n    return 2\n\n\nb = 1\n"
        )
    );
    assert_eq!(
        first,
        hash(
            "@mark(1)\ndef f(\n    a,\n):\n    x = '''\nat the margin\n'''\n    return 1\n\n\nb = 2\n"
        )
    );
}

/// One statement can make several things, and each of them is made by all of it.
#[test]
fn everything_a_statement_makes_depends_on_what_it_uses() {
    let gate = "def make(): pass
def other(): pass

first, (second, *third) = make()
fourth = fifth = other()
";
    let tests = "from gate import first, second, third, fourth, fifth


def test_first(): first.run()
def test_second(): second.run()
def test_third(): third.run()
def test_fourth(): fourth.run()
def test_fifth(): fifth.run()
";
    let index = indexed(&[("gate.py", gate), ("test_gate.py", tests)]);
    let named = |names: &[&str]| -> Vec<String> {
        let test = |name: &&str| format!("test_gate.py::test_{name}");
        names.iter().map(test).collect()
    };
    assert_eq!(
        selected(&index, "make", 2),
        named(&["first", "second", "third"])
    );
    assert_eq!(selected(&index, "other", 2), named(&["fifth", "fourth"]));
}

/// `__call__ = _run` in a class hands out a method, and nothing led from `_run` to whoever
/// uses the class. In networkx 2,354 tests ran one such method and none was selected for it.
#[test]
fn a_class_uses_the_members_that_its_body_names() {
    let shape = "def helper(): pass
class Shape:
    def _run(self): pass
    def _other(self): pass
    def _get(self, run=None): return _unknown
    __call__ = (
        _run if helper() else _other
    )
    area = property(_get)
    def _loose(self): pass
    def late(self):
        return _loose
";
    let tests = "from shape import Shape

def test_shape(): Shape()(1)
def test_nothing(): pass
";
    let index = indexed(&[("shape.py", shape), ("test_shape.py", tests)]);
    for name in ["_run", "_other", "_get", "helper"] {
        assert_eq!(
            selected(&index, name, 2),
            ["test_shape.py::test_shape"],
            "{name}"
        );
    }
    // In a method a bare name is never a member.
    assert_eq!(selected(&index, "_loose", 2), [""; 0]);
}

/// A method can be handed on as `self.step`, and a class can be made in a function.
#[test]
fn what_is_handed_on_without_a_call_is_used() {
    let walk = "class Walk:
    def step(self): pass
    def leap(self): pass
    def go(self, how):
        move = self.step
        self.leap = how
        return move()
def make():
    class plain(dict):
        def size(self): pass
    class Kept:
        kind = plain
    return Kept()
";
    let tests = "def test_go(walk): walk.go(1)
def test_make(): make()
def test_nothing(): pass
";
    let index = indexed(&[("walk.py", walk), ("test_walk.py", tests)]);
    assert_eq!(selected(&index, "step", 3), ["test_walk.py::test_go"]);
    assert_eq!(selected(&index, "leap", 3), [""; 0]);
    assert_eq!(selected(&index, "plain", 3), ["test_walk.py::test_make"]);
}
