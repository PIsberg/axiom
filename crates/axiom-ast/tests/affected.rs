//! What may be left out after a change, which is another question than what to run first.

mod common;

use axiom_ast::AstIndex;
use common::indexed;

fn reaching(index: &AstIndex, symbol: &str) -> Vec<String> {
    index.tests_reaching([symbol]).into_iter().collect()
}

#[test]
fn no_test_is_too_far_away() {
    let steps: String = (0..40)
        .map(|i| format!("def step{i}(): step{}()\n", i + 1))
        .collect();
    let index = indexed(&[
        (
            "steps.py",
            &format!("{steps}def step40(): pass\ndef other(): pass\n"),
        ),
        (
            "test_steps.py",
            "def test_first(): step0()\ndef test_other(): other()\n",
        ),
    ]);
    assert_eq!(
        reaching(&index, "steps.py::step40"),
        ["test_steps.py::test_first"]
    );
    assert_eq!(
        reaching(&index, "steps.py::other"),
        ["test_steps.py::test_other"]
    );
}

/// A base class outside the tree calls it, or something does by its name in a string. So
/// whoever uses the type can run it, and saying "no test" would be a guess.
#[test]
fn a_member_that_nobody_names_belongs_to_its_type() {
    let index = indexed(&[
        (
            "view.py",
            "from collections.abc import Set
class View(Set):
    def _from_iterable(cls, it): return set(it)
    def named(self): pass
    def last(self):
        pass
class Other(Set):
    def _from_iterable(cls, it): return set(it)
def loose(): pass
",
        ),
        (
            "test_view.py",
            "from view import View
def test_union(): View() | View()
def test_named(value): value.named()
",
        ),
    ]);
    let view = |name: &str| reaching(&index, &format!("view.py::{name}"));
    assert_eq!(view("View::_from_iterable"), ["test_view.py::test_union"]);
    assert_eq!(view("View::named"), ["test_view.py::test_named"]);
    assert_eq!(view("Other::_from_iterable"), [""; 0]);
    assert_eq!(view("loose"), [""; 0]);
}

/// A test that changed is one to run, and in Java so is all of its class: the graph goes by
/// types there.
#[test]
fn a_test_reaches_itself() {
    let gate = "class GateTest {\n    @Test void opens() { }\n    @Test void closes() { }\n}\n";
    let wide = "class WideTest extends GateTest {\n}\n";
    let index = indexed(&[
        ("GateTest.java", gate),
        ("WideTest.java", wide),
        (
            "test_gate.py",
            "def test_opens(): pass\ndef test_closes(): pass\n",
        ),
    ]);
    // The one beside it has nothing of it, other than in a class that shares what it has.
    assert_eq!(
        reaching(&index, "GateTest::opens"),
        ["GateTest::opens", "WideTest"]
    );
    assert_eq!(
        reaching(&index, "test_gate.py::test_opens"),
        ["test_gate.py::test_opens"]
    );
}

/// A test can have the title of the method it tests, and uses that all the same. Without it nobody
/// did, and each test with a cart was one for the method.
#[test]
fn a_test_with_the_name_of_a_method_uses_it() {
    let index = indexed(&[
        (
            "src/cart.ts",
            "export class Cart {\n  add() {\n    return 1;\n  }\n  size() {\n    return 1;\n  }\n}\n",
        ),
        (
            "test/add.test.ts",
            "import { Cart } from '../src/cart';\ntest('add', () => {\n  make().add();\n});\n",
        ),
        (
            "test/cart.test.ts",
            "import { Cart } from '../src/cart';\ntest('is there', () => {\n  new Cart();\n});\n",
        ),
    ]);
    let tests = index.tests_reaching(["src/cart.ts::Cart::add"]);
    assert_eq!(Vec::from_iter(tests), ["test/add.test.ts::add"]);
}
