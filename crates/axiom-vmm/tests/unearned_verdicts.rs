//! Verdicts the evaluator used to hand out without running anything.
//!
//! The rule the whole tool rests on is that `PASSED` is only ever produced by
//! a run that happened and succeeded, and that a negative verdict names
//! something the toolchain found. Three paths broke it, each found by
//! driving the server by hand on 2026-08-23.

use axiom_proto::CtopStatus;
use axiom_vmm::{SandboxEngine, WasiEngine};
use std::process::{Command, Stdio};

fn rustc_is_installed() -> bool {
    Command::new("rustc")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

async fn eval(snippet: &str) -> axiom_proto::CtopReport {
    WasiEngine::new()
        .expect("engine")
        .execute_eval_in("anonymous", snippet, None)
        .await
        .expect("a report")
}

/// A WebAssembly module whose `run` export traps was reported as PASSED with
/// one passed check, because the call's result was discarded.
#[tokio::test]
async fn a_wat_module_that_traps_is_not_passed() {
    let report = eval("(module (func (export \"run\") unreachable))").await;

    assert_eq!(report.status, CtopStatus::Failed, "{report:?}");
    assert_eq!(report.passed_checks_count, 0);
    assert!(
        report
            .failed_checks
            .iter()
            .any(|c| c.error_type == "Trap/ExecutionError"),
        "the trap must be named: {:?}",
        report.failed_checks
    );
}

/// A module with no `run` export executes nothing, and nothing executed is
/// not a pass.
#[tokio::test]
async fn a_wat_module_without_a_run_export_is_not_passed() {
    let report = eval("(module (func (export \"other\")))").await;

    assert_eq!(report.status, CtopStatus::Failed, "{report:?}");
    assert_eq!(report.passed_checks_count, 0);
    assert!(
        report
            .failed_checks
            .iter()
            .any(|c| c.error_type == "SymbolNotFound"),
        "{:?}",
        report.failed_checks
    );
}

/// The positive case still holds, so the two above are not passing because
/// the path was removed.
#[tokio::test]
async fn a_wat_module_whose_run_returns_is_passed() {
    let report = eval("(module (func (export \"run\")))").await;
    assert_eq!(report.status, CtopStatus::Passed, "{report:?}");
    assert_eq!(report.engine, "tier1_wasi_cranelift");
}

/// `println!("???")` was reported as a compilation error with the message
/// "unexpected illegal token in stream" before rustc ever saw it: a leftover
/// substring check from a demo evaluator. The only thing allowed to say a
/// snippet does not compile is the compiler.
#[tokio::test]
async fn a_string_that_looks_like_a_syntax_error_is_compiled_not_pattern_matched() {
    let report = eval("println!(\"??? @@@ this is not valid\");").await;

    if !rustc_is_installed() {
        assert_eq!(
            report.status,
            CtopStatus::EvaluatorUnavailable,
            "{report:?}"
        );
        return;
    }
    assert_eq!(
        report.status,
        CtopStatus::Passed,
        "rustc accepts this snippet, so nothing else may reject it: {report:?}"
    );
}

/// The rustc path labelled itself `tier1_wasi_cranelift`, which names an
/// engine it does not use. The label is what a reader of a provenance record
/// sees under "Checked by", so it has to say what ran.
#[tokio::test]
async fn the_rustc_tier_names_the_engine_that_ran() {
    let report = eval("assert!(1 + 1 == 2);").await;
    if !rustc_is_installed() {
        return;
    }
    assert_eq!(report.status, CtopStatus::Passed, "{report:?}");
    assert_eq!(report.engine, "tier1_native_rustc");
    assert_eq!(report.passed_checks_count, 1);
    assert!(
        !report.passed_checks_basis.is_empty(),
        "a count has to say what it counts"
    );
}

#[tokio::test]
async fn a_rust_test_function_in_snippet_is_executed_and_can_fail() {
    if !rustc_is_installed() {
        return;
    }
    let report = eval("fn test_failure() { assert!(1 + 1 == 3); }").await;
    assert_eq!(report.status, CtopStatus::Failed, "{report:?}");
    assert_eq!(report.engine, "tier1_native_rustc");

    let report_pass = eval("fn test_success() { assert!(1 + 1 == 2); }").await;
    assert_eq!(report_pass.status, CtopStatus::Passed, "{report_pass:?}");
}

/// Every Rust snippet was compiled beside a `validate_token` of axiom's own, so
/// one that called it passed in a codebase with no such function.
#[tokio::test]
async fn a_snippet_is_compiled_with_nothing_it_did_not_bring() {
    if !rustc_is_installed() {
        eprintln!("SKIPPED a_snippet_is_compiled_with_nothing_it_did_not_bring: no rustc");
        return;
    }
    let report = eval("assert!(validate_token(\"a token of some length\"));").await;
    assert_eq!(report.status, CtopStatus::CompilationError, "{report:?}");
}

/// The natural snippet defines what it is about and then asserts on it. Which
/// functions to call was decided by looking for `()` anywhere on their line, so
/// a one-line body or a constructor was enough to make these fail to compile.
#[tokio::test]
async fn a_snippet_can_define_something_and_assert_on_it() {
    if !rustc_is_installed() {
        eprintln!("SKIPPED a_snippet_can_define_something_and_assert_on_it: no rustc");
        return;
    }
    let one_line = "fn long(t: &str) -> bool { t.len() > 10 }";
    let constructor = "struct Gate { open: bool }\nimpl Gate {\n    pub fn new() -> Self {\n        Gate { open: true }\n    }\n}";
    let check = "fn check() {\n    assert_eq!(1 + 1, 2);\n}";
    for (snippet, expected) in [
        (
            format!("{one_line}\nassert!(long(\"a long token\"));"),
            CtopStatus::Passed,
        ),
        (
            format!("{one_line}\nassert!(long(\"\")); // a trailing comment"),
            CtopStatus::Failed,
        ),
        (
            format!("{constructor}\nassert!(Gate::new().open);"),
            CtopStatus::Passed,
        ),
        (
            format!("{constructor}\n{check}\nassert!(!Gate::new().open)"),
            CtopStatus::Failed,
        ),
        (format!("{check}\nassert!(true)"), CtopStatus::Passed),
    ] {
        let report = eval(&snippet).await;
        assert_eq!(report.status, expected, "{snippet}\n{report:?}");
    }
}

/// Snippets whose only assertion is false and never runs. The first seven were
/// `PASSED` with one check passed until 2026-12-24. The rest each look called to
/// something that only searches for the name.
#[tokio::test]
async fn a_check_that_nothing_calls_is_not_passed() {
    let engine = WasiEngine::new().expect("engine");
    for (language, snippet) in [
        ("py", "def test_a():\n    assert False\n"),
        (
            "py",
            "import unittest\nclass T(unittest.TestCase):\n    def test_a(self):\n        self.assertTrue(False)\n",
        ),
        ("js", "function testA() { assert(false); }\n"),
        ("ts", "function testA() { throw new Error('no'); }\n"),
        (
            "go",
            "package main\nimport \"testing\"\nfunc TestA(t *testing.T) { t.Fatal(\"no\") }\nfunc main() {}\n",
        ),
        ("rs", "fn main() {}\nfn check() { assert!(false); }\n"),
        (
            "rs",
            "mod checks {\n    fn check() { assert!(false); }\n}\n",
        ),
        (
            "rs",
            "let x = 1;\n    fn check() {\n        assert!(false);\n    }\n",
        ),
        ("js", "const testA = () => { assert(false); };\n"),
        (
            "py",
            "def test_a():\n    assert False\nready = True  # then test_a()\n",
        ),
        (
            "py",
            "def test_a():\n    assert False\nprint('running test_a()')\n",
        ),
        ("py", "def test_a():\n    assert False\n    test_a()\n"),
        (
            "py",
            "def check():\n    assert False\ndef test_all():\n    check()\n",
        ),
        (
            "py",
            "import unittest\ndef test_a():\n    assert False\nif __name__ == '__main__':\n    unittest.main(exit=False)\n",
        ),
        (
            "rs",
            "#[test]\nfn a() { assert!(true); }\nfn check() { assert!(false); }\n",
        ),
        (
            "rs",
            "fn main() { assert!(false); }\n#[test]\nfn a() { assert!(true); }\n",
        ),
    ] {
        let report = engine
            .execute_eval_in("anonymous", snippet, Some(language))
            .await
            .expect("a report");
        assert_eq!(
            report.status,
            CtopStatus::EvaluatorUnavailable,
            "{snippet}\n{report:?}"
        );
        assert_eq!(report.failed_checks[0].error_type, "CheckNotRun");
        assert_eq!(report.passed_checks_count, 0);
    }
}

/// The refusal reads the snippet's text, so it has to know a call when it sees
/// one: each of these runs its check, and each check holds.
#[tokio::test]
async fn a_check_that_is_called_still_passes() {
    let engine = WasiEngine::new().expect("engine");
    for (language, snippet) in [
        ("py", "def test_a():\n    assert True\n\ntest_a()\n"),
        (
            "py",
            "def test_a():\n    assert True\n\nfor check in [test_a]:\n    check()\n",
        ),
        (
            "py",
            "import unittest\nclass T(unittest.TestCase):\n    def test_a(self):\n        self.assertTrue(True)\nunittest.main()\n",
        ),
        (
            "py",
            "def holds():\n    assert True\n\ndef test_a():\n    holds()\n\ntest_a()\n",
        ),
        ("js", "const testA = () => { assert(true); };\ntestA();\n"),
        (
            "rs",
            "let quote = '\"'; fn check() { assert!(true); } check();",
        ),
        // A helper with an assertion of its own is code, not a check.
        (
            "py",
            "def half(n):\n    assert n % 2 == 0\n    return n // 2\n\nassert 1 < 2\n",
        ),
        ("rs", "fn check() { assert!(true); } check();"),
        ("rs", "    fn check() {\n        assert!(true);\n    }\n"),
    ] {
        let report = engine
            .execute_eval_in("anonymous", snippet, Some(language))
            .await
            .expect("a report");
        let not_installed = report
            .failed_checks
            .iter()
            .any(|c| c.error_type != "CheckNotRun")
            && report.status == CtopStatus::EvaluatorUnavailable;
        if not_installed {
            eprintln!("SKIPPED {language}: {report:?}");
            continue;
        }
        assert_eq!(report.status, CtopStatus::Passed, "{snippet}\n{report:?}");
    }
}

/// `#[test]` functions are run by the test harness and by nothing else.
#[tokio::test]
async fn a_rust_test_module_is_run_as_one() {
    if !rustc_is_installed() {
        eprintln!("SKIPPED a_rust_test_module_is_run_as_one: no rustc");
        return;
    }
    let module = |body: &str| {
        format!(
            "fn one() -> u32 {{ 1 }}\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{body}\n}}\n"
        )
    };
    let passes = eval(&module("    #[test]\n    fn a() { assert_eq!(one(), 1); }")).await;
    assert_eq!(passes.status, CtopStatus::Passed, "{passes:?}");
    assert_eq!(passes.passed_checks_count, 1);

    let fails = eval(&module("    #[test]\n    fn a() { assert_eq!(one(), 2); }")).await;
    assert_eq!(fails.status, CtopStatus::Failed, "{fails:?}");
    let said = fails.failed_checks[0].actual.as_deref().unwrap_or("");
    assert!(said.contains("left: 1"), "{said}");

    let ignored = eval(&module(
        "    #[test]\n    #[ignore]\n    fn a() { panic!() }",
    ))
    .await;
    assert_eq!(
        ignored.status,
        CtopStatus::EvaluatorUnavailable,
        "{ignored:?}"
    );
    let empty = eval(&module("    fn a() { assert_eq!(one(), 2); }")).await;
    assert_eq!(empty.status, CtopStatus::EvaluatorUnavailable, "{empty:?}");
}

/// Without an edition `rustc` takes 2015, and valid code came back as
/// COMPILATION_ERROR: it tells an agent that its code is wrong when it is not.
#[tokio::test]
async fn rust_is_compiled_as_the_edition_it_is_written_in() {
    if !rustc_is_installed() {
        eprintln!("SKIPPED rust_is_compiled_as_the_edition_it_is_written_in: no rustc");
        return;
    }
    for snippet in [
        "async fn answer() -> u32 {\n    3\n}\nfn main() {\n    let _waiting = answer();\n    assert_eq!(1 + 2, 3);\n}\n",
        "assert_eq!(u8::try_from(3i32), Ok(3));",
        "let (a, b) = (Some(1), true);\nif let Some(x) = a && b {\n    assert_eq!(x, 1);\n}",
    ] {
        let report = eval(snippet).await;
        assert_eq!(report.status, CtopStatus::Passed, "{snippet}: {report:?}");
    }
}
