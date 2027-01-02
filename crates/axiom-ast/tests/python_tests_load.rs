//! Which tests of Python run what is in a file for tests: those that can load it.

mod common;

use common::{Tree, indexed};

fn names(tests: impl IntoIterator<Item = String>) -> Vec<String> {
    let names = tests
        .into_iter()
        .map(|key| key.rsplit("::").next().unwrap().to_string());
    names.collect()
}

fn reaching(files: &[(&str, &str)], symbol: &str) -> Vec<String> {
    names(indexed(files).tests_reaching([symbol]))
}

const LOW: (&str, &str) = ("shop/low.py", "def low(): pass\n");
/// It runs whatever it is given that has a `run`.
const WORK: (&str, &str) = ("shop/work.py", "def work(job):\n    job.run()\n");
const TEST_WORK: (&str, &str) = (
    "tests/test_work.py",
    "from shop.work import work\ndef test_work(): work(object())\n",
);
const RUN: &str = "from shop.low import low\ndef run(): low()\n";

/// `run` in a test file has the name of what the program calls. No other test has that file.
#[test]
fn a_helper_counts_for_the_tests_that_can_load_it() {
    let own = format!("{RUN}def test_low(): run()\n");
    let files = [LOW, WORK, TEST_WORK, ("tests/test_low.py", own.as_str())];
    assert_eq!(reaching(&files, "shop/low.py::low"), ["test_low"]);

    // The same in a file that both of them load, in one that pytest loads for all below it, and
    // in one that this test loads by a name nobody can tell.
    let user = "from helpers import run\ndef test_low(): run()\n";
    let work = "import helpers\nfrom shop.work import work\ndef test_work(): work(helpers)\n";
    let files = [
        LOW,
        WORK,
        ("tests/helpers.py", RUN),
        ("tests/test_low.py", user),
        ("tests/test_work.py", work),
    ];
    let both = ["test_low", "test_work"];
    assert_eq!(reaching(&files, "shop/low.py::low"), both);
    let files = [LOW, WORK, TEST_WORK, ("tests/conftest.py", RUN)];
    assert_eq!(reaching(&files, "shop/low.py::low"), ["test_work"]);
    let files = [LOW, WORK, TEST_WORK, ("tests/unit/conftest.py", RUN)];
    assert_eq!(reaching(&files, "shop/low.py::low"), [""; 0]);
    let any = "import importlib, sys
from shop.work import work
def test_work(): work(importlib.import_module(sys.argv[1]))
";
    let files = [
        LOW,
        WORK,
        ("tests/test_low.py", own.as_str()),
        ("tests/test_work.py", any),
    ];
    assert_eq!(reaching(&files, "shop/low.py::low"), both);
}

/// To run its own file, or to load a module that it names, is not to load anything there is.
#[test]
fn a_test_that_runs_its_own_file_loads_no_other() {
    let own = format!("{RUN}def test_low(): run()\n");
    let ways = [
        "import pytest\nif __name__ == '__main__':\n    pytest.main([__file__, '-v'])\n",
        "os = __import__('os')\n",
        "import importlib\nwork_too = importlib.import_module('shop.work')\n",
        "import importlib\nlow_too = importlib.import_module('shop')\n",
    ];
    for way in ways {
        let work = format!("{}{way}", TEST_WORK.1);
        let files = [
            LOW,
            WORK,
            ("tests/test_low.py", own.as_str()),
            ("tests/test_work.py", work.as_str()),
        ];
        assert_eq!(reaching(&files, "shop/low.py::low"), ["test_low"], "{way}");
    }
}

/// The way led through a file that all can load into one that a single test can, and from there
/// on to everybody.
#[test]
fn each_file_on_the_way_leaves_fewer_tests() {
    let files = [
        LOW,
        ("shop/start.py", "def start(job):\n    job.open()\n"),
        WORK,
        TEST_WORK,
        (
            "tests/conftest.py",
            "from shop.low import low\ndef open(): low()\n",
        ),
        (
            "tests/test_start.py",
            "from shop.start import start\ndef run(): start(1)\ndef test_start(): run()\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/low.py::low"), ["test_start"]);
}

/// A test in another language that starts programs can start any of it.
#[test]
fn a_test_in_another_language_is_still_found() {
    let files = [
        LOW,
        (
            "tests/helpers.py",
            "from shop.low import low\ndef run_low(): low()\n",
        ),
        (
            "tests/low.test.ts",
            "import { spawn } from 'child_process';\ntest('low', () => {\n  spawn('python3', [file]);\n  run_low();\n});\n",
        ),
    ];
    assert_eq!(reaching(&files, "shop/low.py::low"), ["low"]);
}

/// What asks where it is can read any file from there. To say where modules are, to run
/// this file and to open one by its name is not that.
#[test]
fn where_a_file_is_can_be_asked_for_one_thing() {
    let always = |head: &str, body: &str| {
        let text = format!(
            "import sys, pytest\nfrom pathlib import Path\n{head}\ndef test_it():\n    {body}\n"
        );
        // The lines are read again, so the files have to be there.
        let tree = Tree::of(&[("tests/test_it.py", text.as_str())]);
        names(tree.scan().tests_to_run([], &[]))
    };
    let one_thing = [
        (
            "sys.path.insert(0, str(Path(__file__).parent.parent))",
            "pass",
        ),
        (
            "if __name__ == '__main__':\n    pytest.main([__file__, '-v'])",
            "pass",
        ),
        (
            "",
            "open(Path(__file__).parent / 'data' / 'one.json').read()",
        ),
    ];
    for (head, body) in one_thing {
        assert_eq!(always(head, body), [""; 0], "{head} {body}");
    }
    let any = [
        (
            "ROOT = Path(__file__).parent.parent",
            "list(ROOT.glob('*'))",
        ),
        ("", "open(Path(__file__).parent / sys.argv[1]).read()"),
        (
            "",
            "open(Path(__file__).parent / 'data' / 'shop.py').read()",
        ),
        ("import shop", "open(shop.__file__).read()"),
    ];
    for (head, body) in any {
        assert_eq!(always(head, body), ["test_it"], "{head} {body}");
    }
}
