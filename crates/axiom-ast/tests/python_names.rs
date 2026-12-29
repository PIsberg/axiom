//! What a name in a Python file stands for: what its imports and its declarations say, and all
//! that is called so where they do not.

mod common;

use common::{indexed, selected};

/// The tests that reach `symbol`, by their names alone.
fn reaching(files: &[(&str, &str)], symbol: &str) -> Vec<String> {
    let index = indexed(files);
    let tests = index.tests_reaching([symbol]).into_iter();
    let names = tests.map(|key| key.rsplit("::").next().unwrap().to_string());
    names.collect()
}

/// A table of modules in `shop/__init__.py` had `main` in it, and each program of the project
/// has a `main()`. So whoever loaded the package was led to by every one of them.
#[test]
fn a_module_is_not_the_function_of_the_same_name() {
    let files = [
        (
            "shop/__init__.py",
            "from . import main, clear\nTABLE = (main, clear)\ndef table(): return TABLE\n",
        ),
        (
            "shop/main.py",
            "def main(): return run()\ndef run(): pass\n",
        ),
        ("shop/clear.py", "def clear(): pass\n"),
        (
            "tools/report.py",
            "def main(): return clear()\ndef clear(): pass\n",
        ),
        (
            "test_shop.py",
            "import shop
from shop import main
from shop.main import main as start
from tools import report
def test_table(): shop.table()
def test_module(): main.run()
def test_start(): start()
def test_report(): report.main()
",
        ),
    ];
    assert_eq!(
        reaching(&files, "shop/main.py::run"),
        ["test_module", "test_start"]
    );
    assert_eq!(reaching(&files, "shop/main.py::main"), ["test_start"]);
    assert_eq!(reaching(&files, "tools/report.py::clear"), ["test_report"]);
    assert_eq!(reaching(&files, "shop/clear.py::clear"), [""; 0]);
}

/// A program beside the package of the same name, which every import of that name gets.
#[test]
fn a_package_hides_a_module_of_the_same_name() {
    let files = [
        ("shop.py", "from shop.main import main\nmain()\n"),
        ("shop/__init__.py", "from . import main\nTABLE = [main]\n"),
        ("shop/main.py", "def main(): pass\n"),
        (
            "test_shop.py",
            "import shop\ndef test_table(): shop.TABLE\ndef test_main(): shop.main.main()\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/main.py::main"), ["test_main"]);
}

/// Each way to say in which module a function is.
#[test]
fn an_import_says_which_one_is_meant() {
    let here = "def run(): pass\n";
    let ways = [
        ("import shop.gate\n", "shop.gate.run()"),
        ("import shop.gate as gate\n", "gate.run()"),
        ("from shop import gate\n", "gate.run()"),
        ("from shop.gate import run\n", "run()"),
        ("from shop.gate import run as go\n", "go()"),
        ("from shop.gate import *\n", "run()"),
        ("from shop.all import run\n", "run()"),
        ("from shop.star import run\n", "run()"),
        ("from shop import star\n", "star.run()"),
        ("from shop.gate import run\n", "map(run, [])"),
        (
            "try:\n    from shop.gate import run\nexcept ImportError:\n    run = None\n",
            "run()",
        ),
        (
            "from shop import (\n    door,\n    gate as g,\n)\n",
            "g.run()",
        ),
    ];
    for (import, call) in ways {
        let test = format!("{import}\n\ndef test_it():\n    {call}\n");
        let files = [
            ("shop/__init__.py", ""),
            ("shop/gate.py", here),
            ("shop/door.py", here),
            ("shop/all.py", "from .gate import run\n"),
            ("shop/star.py", "from .all import *\n"),
            ("tests/test_it.py", &test),
        ];
        assert_eq!(
            reaching(&files, "shop/gate.py::run"),
            ["test_it"],
            "{import}{call}"
        );
        assert_eq!(
            reaching(&files, "shop/door.py::run"),
            [""; 0],
            "{import}{call}"
        );
    }
}

/// What the file does not say is everything that is called so, as before.
#[test]
fn a_name_that_nothing_explains_is_all_that_are_called_so() {
    let ways = [
        ("", "make().run()"),
        ("", "things[0].run()"),
        ("def of(gate): gate.run()\n", "of(1)"),
        (
            "import importlib\ngate = importlib.import_module('shop.gate')\n",
            "gate.run()",
        ),
        ("from shop import lazy\n", "lazy.run()"),
        ("from shop.lazy import run\n", "run()"),
        ("from shop.compiled import run\n", "run()"),
        ("from .helpers import gate\n", "gate.run()"),
        ("", "run()"),
        (
            "import shop.gate\ndef swap():\n    shop = make()\n    shop.run()\n",
            "swap()",
        ),
    ];
    for (above, call) in ways {
        let test = format!("{above}\n\ndef test_it():\n    {call}\n");
        let files = [
            ("shop/__init__.py", ""),
            ("shop/gate.py", "def run(): pass\n"),
            (
                "shop/lazy.py",
                "def __getattr__(name): return find(name)\ndef find(name): pass\n",
            ),
            ("tests/test_it.py", &test),
        ];
        assert_eq!(
            reaching(&files, "shop/gate.py::run"),
            ["test_it"],
            "{above}{call}"
        );
    }
    // A module that puts others in the place of its names can do so with one that it has.
    let files = [
        ("shop/gate.py", "def run(): pass\n"),
        (
            "shop/swapped.py",
            "import sys\ndef run(): pass\nsys.modules[__name__] = make()\n",
        ),
        (
            "test_it.py",
            "from shop import swapped\ndef test_it(): swapped.run()\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/gate.py::run"), ["test_it"]);
}

/// What the language or a package from outside has is none of the tree's.
#[test]
fn what_is_from_outside_leads_to_nothing_here() {
    let files = [
        (
            "shop.py",
            "def loads(text): pass\ndef run(): pass\ndef print(x): pass\n",
        ),
        (
            "shapes.py",
            "class Shape:\n    def join(self): pass\n    def draw(self): pass\n",
        ),
        (
            "test_it.py",
            "import json, subprocess
from kit import board
def test_load(): json.loads('1')
def test_run(): subprocess.run(['a'])
def test_print(): print(1)
def test_join(): ', '.join([])
def test_draw(): board.draw()
def test_nothing(): pass
",
        ),
    ];
    for name in [
        "shop.py::loads",
        "shop.py::run",
        "shop.py::print",
        "shapes.py::Shape::join",
    ] {
        assert_eq!(reaching(&files, name), [""; 0], "{name}");
    }
    // Something of a package can have been given a shape of ours.
    assert_eq!(reaching(&files, "shapes.py::Shape::draw"), ["test_draw"]);

    // A module that is not Python is no file that an import finds.
    let native = [
        ("src/lib.rs", "#[pyfunction]\nfn validate() {}\n"),
        (
            "test_core.py",
            "import kit_core\nfrom kit_core import validate\ndef test_a(): validate()\ndef test_b(): kit_core.validate()\n",
        ),
    ];
    assert_eq!(
        reaching(&native, "src/lib.rs::validate"),
        ["test_a", "test_b"]
    );
}

/// `chat()` of a program calls `chat()` of a client. By their names that was one that calls
/// itself, which is no edge.
#[test]
fn a_function_can_call_one_of_the_same_name() {
    let files = [
        ("client.py", "def chat(): pass\n"),
        (
            "program.py",
            "import client\ndef chat(): return client.chat()\n",
        ),
        (
            "test_program.py",
            "from program import chat\ndef test_chat(): chat()\n",
        ),
    ];
    assert_eq!(reaching(&files, "client.py::chat"), ["test_chat"]);
}

/// A method is looked for in the class that is named, and by its name when that does not have it.
#[test]
fn a_method_is_the_one_of_the_class_that_is_named() {
    let files = [
        (
            "shapes.py",
            "class Shape:
    def __init__(self): pass
    def make(self): pass
    def draw(self):
        pass

class Round(Shape):
    def make(self): pass
    size = 1
class Other:
    def __init__(self): pass
    def make(self): pass
",
        ),
        (
            "test_shapes.py",
            "from shapes import Round, Shape
import shapes
def test_own(): Shape.make(1)
def test_round(): shapes.Round.make(1)
def test_above(): Round.draw(1)
def test_new(): Shape()
",
        ),
    ];
    assert_eq!(reaching(&files, "shapes.py::Shape::make"), ["test_own"]);
    assert_eq!(reaching(&files, "shapes.py::Round::make"), ["test_round"]);
    assert_eq!(reaching(&files, "shapes.py::Shape::draw"), ["test_above"]);
    assert!(reaching(&files, "shapes.py::Shape::__init__").contains(&"test_new".to_string()));
    let index = indexed(&files);
    assert_eq!(
        selected(&index, "shapes.py::Shape::__init__", 1),
        ["test_shapes.py::test_new", "test_shapes.py::test_own",]
    );
}

/// A name that many have is one edge, and not one for each of them in each file.
#[test]
fn a_name_that_many_have_is_one_edge() {
    let mut files: Vec<(String, String)> = Vec::new();
    for i in 0..200 {
        let text = format!(
            "class C{i}:\n    def run(self): pass\ndef use{i}(x): x.run()\ndef go(): pass\n"
        );
        files.push((format!("m{i}.py"), text));
    }
    files.push(("test_a.py".into(), "def test_a(x): x.run(); go()\n".into()));
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&a[..], &b[..])).collect();
    let index = indexed(&files);
    let test = index.get_symbol("test_a.py::test_a").expect("the test");
    assert_eq!(test.dependencies, ["go", "run"]);
}

/// Names that lead to each other have an end.
#[test]
fn imports_in_a_circle_come_to_an_end() {
    let files = [
        (
            "a.py",
            "from b import x\nfrom a import y\nfrom c import *\n",
        ),
        ("b.py", "from a import x\nfrom c import *\n"),
        ("c.py", "from a import *\nfrom b import *\ndef z(): pass\n"),
        (
            "test_a.py",
            "from a import x, y, z\ndef test_x(): x()\ndef test_y(): y()\ndef test_z(): z()\n",
        ),
    ];
    assert_eq!(reaching(&files, "c.py::z"), ["test_z"]);
}

/// A function that hands on to a method of its own name. Whoever calls it by its module leads to
/// the function, and only the function to the method.
#[test]
fn a_function_hands_on_to_a_method_of_its_name() {
    let files = [
        (
            "shop/gate.py",
            "class Gate:
    def stop(self):
        return 1

gate = None

def stop():
    gate.stop()
",
        ),
        (
            "test_shop.py",
            "from shop import gate\ndef test_stop(): gate.stop()\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/gate.py::Gate::stop"), ["test_stop"]);
}

/// A method that something else is to call, handed on by a value that is not `self`.
#[test]
fn a_method_can_be_handed_on() {
    let files = [
        (
            "shop/gate.py",
            "class Gate:
    def open(self):
        return 1

    def shut(self):
        return super().shut()

def gates(run):
    return run(Gate().open)
",
        ),
        (
            "test_shop.py",
            "from shop.gate import Gate, gates
def test_open(): gates(1)
def test_gate(): Gate()
",
        ),
    ];
    assert_eq!(reaching(&files, "shop/gate.py::Gate::open"), ["test_open"]);
    // Nobody names this one but itself, so whoever has a gate can run it.
    let shut = reaching(&files, "shop/gate.py::Gate::shut");
    assert_eq!(shut, ["test_gate", "test_open"]);
}

/// Where a module does not say what it has, it is all that are called so there, and not all that
/// have the name it is given here.
#[test]
fn a_new_name_for_something_that_is_not_known() {
    let files = [
        ("shop/made.py", "globals()['thing'] = 1\n"),
        ("shop/__init__.py", "from shop.made import thing as other\n"),
        ("shop/real.py", "def thing(): pass\n"),
        ("native/lib.rs", "pub fn quick() {}\n"),
        (
            "test_shop.py",
            "import shop
from shop.made import thing as t
from native import quick as q
def test_here(): t()
def test_package(): shop.other()
def test_native(): q()
",
        ),
    ];
    let both = ["test_here", "test_package"];
    assert_eq!(reaching(&files, "shop/real.py::thing"), both);
    assert_eq!(reaching(&files, "native/lib.rs::quick"), ["test_native"]);
}

/// The name of a module that is too long to keep, and what comes with everything of a module that
/// has names nobody sees, can each be all that are called so.
#[test]
fn what_nobody_can_say_is_every_one_of_that_name() {
    let long = ["part"; 200].join(".");
    let test = format!(
        "from {long} import thing as t
def test_long(): t()
"
    );
    let files = [
        ("shop/made.py", "globals()['Gate'] = 1\n"),
        (
            "shop/real.py",
            "def thing(): pass\nclass Gate:\n    def open(self): pass\n",
        ),
        ("test_long.py", &test),
        (
            "test_star.py",
            "from shop.made import *\ndef test_star(): run_later(Gate.open)\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/real.py::thing"), ["test_long"]);
    assert_eq!(reaching(&files, "shop/real.py::Gate::open"), ["test_star"]);
}
