//! The count of tests in a finished run, against output the runners printed.
//!
//! Every block was captured on 2026-12-24, by running the tool over a two or
//! three test project, except Maven's, which are lines of real build logs. A
//! format written from memory would pin the memory.

use axiom_vmm::test_count::tests_executed;

fn assert_counts(cases: &[(&str, &str, Option<u64>)]) {
    for (what, output, expected) in cases {
        assert_eq!(tests_executed(output), *expected, "{what}: {output}");
    }
}

#[test]
fn a_run_that_executed_tests_is_counted() {
    assert_counts(&[
        (
            "cargo test, one ignored, then its doc tests",
            "running 2 tests\ntest b ... ignored\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n   Doc-tests d\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            Some(1),
        ),
        (
            "pytest 9.0.2",
            "collected 2 items\r\n\r\ntest_a.py .s                              [100%]\r\n\r\n======================== 1 passed, 1 skipped in 1.03s =========================\r\n",
            Some(1),
        ),
        (
            "pytest -q",
            ".s                                       [100%]\r\n1 passed, 1 skipped in 0.79s\r\n",
            Some(1),
        ),
        (
            "python -m unittest",
            ".s\r\n----------------------------------------------------------------------\r\nRan 2 tests in 0.001s\r\n\r\nOK (skipped=1)\r\n",
            Some(1),
        ),
        (
            "go test -v, with a subtest",
            "=== RUN   TestA\n--- PASS: TestA (0.00s)\n=== RUN   TestB\n=== RUN   TestB/sub\n--- PASS: TestB (0.00s)\n    --- PASS: TestB/sub (0.00s)\nPASS\nok  \tdemo\t1.314s\n?   \tdemo/empty\t[no test files]\n",
            Some(2),
        ),
        (
            "node --test",
            "✔ a (2.598ms)\n✔ b (0.2362ms)\nℹ tests 2\nℹ suites 0\nℹ pass 2\nℹ fail 0\nℹ skipped 0\n",
            Some(2),
        ),
        (
            "node --test --test-reporter=tap",
            "1..2\n# tests 2\n# suites 0\n# pass 2\n# fail 0\n# skipped 0\n",
            Some(2),
        ),
        (
            "deno test, in colour",
            "b ... \x1b[0m\x1b[32mok\x1b[0m \x1b[0m\x1b[38;5;245m(322µs)\x1b[0m\n\n\x1b[0m\x1b[32mok\x1b[0m | 2 passed | 0 failed \x1b[0m\x1b[38;5;245m(21ms)\x1b[0m\n",
            Some(2),
        ),
        (
            "vitest 5.0.5",
            " Test Files  1 passed (1)\n      Tests  2 passed | 1 skipped (3)\n   Start at  12:51:16\n",
            Some(2),
        ),
        (
            "ctest",
            "2/2 Test #2: b ................   Passed    0.11 sec\n\n100% tests passed out of 2\n",
            Some(2),
        ),
        (
            "maven, where a class line repeats what the total counts",
            "[INFO] Tests run: 9, Failures: 0, Errors: 0, Skipped: 0, Time elapsed: 0.459 s -- in p.ATest\n[INFO] Tests run: 9, Failures: 0, Errors: 0, Skipped: 0\n",
            Some(9),
        ),
    ]);
}

#[test]
fn a_run_that_executed_none_is_zero() {
    assert_counts(&[
        (
            "cargo test nope",
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n",
            Some(0),
        ),
        ("pytest -q -k nope", "2 deselected in 0.59s\r\n", Some(0)),
        (
            "python -m unittest -k nope",
            "Ran 0 tests in 0.000s\r\n\r\nOK\r\n",
            Some(0),
        ),
        (
            "go test -run Nope ./...",
            "ok  \tdemo\t1.384s [no tests to run]\n?   \tdemo/empty\t[no test files]\n",
            Some(0),
        ),
        (
            "vitest -t nope",
            " Test Files  1 skipped (1)\n      Tests  3 skipped (3)\n",
            Some(0),
        ),
        (
            "vitest nofile --passWithNoTests",
            "No test files found, exiting with code 0\n\nfilter: nofile\n",
            Some(0),
        ),
        ("ctest", "No tests were found!!!\n", Some(0)),
        ("maven", "[INFO] No tests to run.\n", Some(0)),
        ("maven -DskipTests", "[INFO] Tests are skipped.\n", Some(0)),
    ]);
}

/// Unknown is not none: a pass of an unlisted runner stays a pass.
#[test]
fn a_run_whose_output_gives_no_count_is_unknown() {
    assert_counts(&[
        (
            "go test ./...",
            "ok  \tdemo\t1.357s\n?   \tdemo/empty\t[no test files]\n",
            None,
        ),
        ("nothing printed", "", None),
        ("a build", "Compiling d v0.1.0\nFinished in 2.01s\n", None),
    ]);
}
