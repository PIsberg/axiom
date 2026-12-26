use anyhow::Result;
use async_trait::async_trait;
use axiom_proto::{CtopReport, CtopStatus, FailedCheck};
use std::process::Command;
use std::time::Instant;
use wasmtime::{Config, Engine, Module, OptLevel};

pub mod artifact_cache;
pub mod daemon;
pub mod native;
pub mod sandbox;
pub mod test_count;
mod unrun;
mod wasm;

pub use native::parse_compiler_diagnostics;

/// Sandboxed execution backend trait
#[async_trait]
pub trait SandboxEngine: Send + Sync {
    async fn execute_wasi(&self, wasm_binary: &[u8], entrypoint: &str) -> Result<CtopReport>;

    /// Evaluate a snippet written in the language of the file `symbol_path`
    /// lives in, named by its extension.
    ///
    /// The extension is not a hint the engine may ignore. Handing a Java symbol
    /// to `rustc` produces a syntax error that reads as though the caller wrote
    /// bad code, when the real answer is that a different toolchain was needed.
    ///
    /// `edition` is what the package of a Rust symbol is written in, when that is known.
    async fn execute_eval_as(
        &self,
        symbol_path: &str,
        code_snippet: &str,
        language: Option<&str>,
        edition: Option<&str>,
    ) -> Result<CtopReport>;

    /// The same, for a snippet of no package.
    async fn execute_eval_in(
        &self,
        symbol_path: &str,
        code_snippet: &str,
        language: Option<&str>,
    ) -> Result<CtopReport> {
        self.execute_eval_as(symbol_path, code_snippet, language, None)
            .await
    }

    /// Evaluate a snippet as Rust, for callers that already know it is Rust.
    async fn execute_eval(&self, symbol_path: &str, code_snippet: &str) -> Result<CtopReport> {
        self.execute_eval_in(symbol_path, code_snippet, None).await
    }
}

/// Tier 1: In-Process WASI Engine with real Cranelift JIT compiler & native sandbox executor
pub struct WasiEngine {
    engine: Engine,
}

impl WasiEngine {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        // config.async_support(false) used to sit here. wasmtime 48 deprecates it
        // as having no effect: whether a call is sync or async is decided by which
        // API is used, and this engine uses add_to_linker_sync and TypedFunc::call
        // throughout.
        config.cranelift_opt_level(OptLevel::Speed);
        config.consume_fuel(true);
        // Without this a guest runs until its fuel is gone, whatever the
        // deadline says; see `wasm.rs`.
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        Ok(Self { engine })
    }

    /// Fast pre-compilation check
    pub fn compile(&self, wasm_bytes: &[u8]) -> Result<Module> {
        Ok(Module::from_binary(&self.engine, wasm_bytes)?)
    }
}

/// What the WebAssembly path calls itself.
const WASM_ENGINE: &str = "tier1_wasi_cranelift";

impl WasiEngine {
    /// Compile a module, from its binary or its text form, run `entrypoint`
    /// and report what happened. See `wasm.rs` for what the guest can reach.
    async fn evaluate_module(
        &self,
        task_id: String,
        module: &[u8],
        symbol: &str,
        entrypoint: &str,
    ) -> CtopReport {
        let start = Instant::now();
        let elapsed_ms = || start.elapsed().as_secs_f64() * 1000.0;
        let check = |error_type: &str, expected: String, actual: String, hint: &str| FailedCheck {
            symbol: symbol.to_string(),
            error_type: error_type.to_string(),
            expected: Some(expected),
            actual: Some(actual),
            stack_trace_ast_nodes: vec![symbol.to_string()],
            hint: Some(hint.to_string()),
            diagnostics: Vec::new(),
        };
        let refused = |status: CtopStatus, check: FailedCheck, stdout: String, stderr: String| {
            let mut report = CtopReport::fail(
                task_id.clone(),
                WASM_ENGINE.to_string(),
                elapsed_ms(),
                vec![check],
                stdout,
                stderr,
            );
            report.status = status;
            report
        };

        let module = match Module::new(&self.engine, module) {
            Ok(m) => m,
            Err(e) => {
                let actual = format!("{e:#}");
                let check = check(
                    "WasmCompileError",
                    "a valid WebAssembly module".to_string(),
                    actual.clone(),
                    "Fix the module: this is the compiler's own message",
                );
                return refused(CtopStatus::CompilationError, check, String::new(), actual);
            }
        };

        let deadline = native::configured_timeout();
        let run = match wasm::run(&self.engine, module, entrypoint, deadline).await {
            Ok(run) => run,
            Err(wasm::Interrupted::TimedOut) => {
                let check = check(
                    "EvaluationTimeout",
                    format!("`{entrypoint}` to finish within {}s", deadline.as_secs()),
                    format!("it was still running after {}s", deadline.as_secs()),
                    "The module did not return, so nothing is known about whether it would have passed. Raise AXIOM_EVAL_TIMEOUT_SECS if the work is genuinely slow.",
                );
                return refused(CtopStatus::Timeout, check, String::new(), String::new());
            }
            Err(wasm::Interrupted::Panicked) => {
                let actual = "the WebAssembly host failed while running the module, so there is no verdict on it".to_string();
                let check = check(
                    "EvaluatorUnavailable",
                    "the host to survive the module".to_string(),
                    actual.clone(),
                    "This is a defect in axiom or wasmtime and not in the module; the server's stderr has the panic",
                );
                return refused(
                    CtopStatus::EvaluatorUnavailable,
                    check,
                    String::new(),
                    actual,
                );
            }
        };

        let failed = match run.outcome {
            wasm::Outcome::Returned => {
                let mut report = CtopReport::pass(
                    task_id.clone(),
                    WASM_ENGINE.to_string(),
                    elapsed_ms(),
                    1,
                    run.stdout,
                );
                report.stderr = run.stderr;
                report.passed_checks_basis =
                    format!("the exported `{entrypoint}` function returned without trapping");
                return report;
            }
            wasm::Outcome::Trapped(trap) => check(
                "Trap/ExecutionError",
                format!("`{entrypoint}` to return"),
                trap,
                "The module trapped: check memory bounds, unreachable instructions, fuel, and how much it prints",
            ),
            wasm::Outcome::NoEntryPoint => check(
                "SymbolNotFound",
                format!("an exported function named `{entrypoint}` taking and returning nothing"),
                "no such export, so nothing was executed".to_string(),
                "Export the entry point under that name",
            ),
            wasm::Outcome::NotInstantiated(reason) => check(
                "InstantiationError",
                "a module that links against WASI preview 1 and fits its memory limit".to_string(),
                reason,
                "Check the module's imports, its initial memory, and AXIOM_SANDBOX_MEMORY_LIMIT_MB",
            ),
        };
        refused(CtopStatus::Failed, failed, run.stdout, run.stderr)
    }
}

/// The rustc tier could not run anything: no compiler, or no writable work
/// directory. Never a verdict about the snippet.
fn unavailable_rustc(
    task_id: String,
    symbol_path: &str,
    duration_ms: f64,
    actual: String,
) -> CtopReport {
    CtopReport {
        task_id,
        engine: RUSTC_ENGINE.to_string(),
        status: CtopStatus::EvaluatorUnavailable,
        execution_duration_ms: duration_ms,
        blast_radius_nodes: 1,
        failed_checks: vec![FailedCheck {
            symbol: symbol_path.to_string(),
            error_type: "EvaluatorUnavailable".to_string(),
            expected: Some("rustc on PATH and a writable temp directory".to_string()),
            actual: Some(actual.clone()),
            stack_trace_ast_nodes: vec![symbol_path.to_string()],
            hint: Some("Install rustc and put it on PATH, or run the project's own tests and report the outcome with axiom_record_verification".to_string()),
            diagnostics: Vec::new(),
        }],
        passed_checks_count: 0,
        passed_checks_basis: String::new(),
        stdout: String::new(),
        stderr: actual,
        memory_allocated_bytes: None,
        compile_cache: None,
        diagnostics: Vec::new(),
        suggested_fixes: Vec::new(),
    }
}

/// What the Rust path calls itself. It used to say `tier1_wasi_cranelift`,
/// naming an engine it does not use; a reader of a provenance record sees
/// this under "Checked by", so it has to say what ran.
const RUSTC_ENGINE: &str = "tier1_native_rustc";

/// The edition a Rust snippet of no package is compiled as.
///
/// Named because `rustc` alone means 2015, where `async fn` is an error.
pub const RUST_EDITION: &str = "2024";

#[async_trait]
impl SandboxEngine for WasiEngine {
    async fn execute_wasi(&self, wasm_binary: &[u8], entrypoint: &str) -> Result<CtopReport> {
        let task_id = crate::native::next_task_id("task_wasi");
        Ok(self
            .evaluate_module(task_id, wasm_binary, entrypoint, entrypoint)
            .await)
    }

    async fn execute_eval_as(
        &self,
        symbol_path: &str,
        code_snippet: &str,
        language: Option<&str>,
        edition: Option<&str>,
    ) -> Result<CtopReport> {
        let start = Instant::now();
        let task_id = crate::native::next_task_id("eval");

        // 1. A WebAssembly module in its text form.
        let trimmed = code_snippet.trim();
        if trimmed.starts_with("(module") || trimmed.starts_with("(func") {
            return Ok(self
                .evaluate_module(task_id, code_snippet.as_bytes(), symbol_path, "run")
                .await);
        }

        // 2. Anything that is not Rust goes to its own toolchain.
        //
        // WAT is checked first above, because a WebAssembly module is
        // recognisable from its own text and does not belong to the file the
        // symbol was indexed from.
        if let Some(ext) = language {
            let ext = ext.to_ascii_lowercase();
            if ext != "rs" {
                return Ok(match native::language_for(&ext) {
                    Some(lang) => crate::daemon::DaemonPool::global().evaluate(
                        lang,
                        code_snippet,
                        symbol_path,
                        Some(native::configured_timeout()),
                    ),
                    // Kotlin and Scala reach here: the indexer reads them with
                    // the Java parser, which does not make javac able to run
                    // them.
                    None => CtopReport {
                        task_id,
                        engine: "tier2_native".to_string(),
                        status: CtopStatus::EvaluatorUnavailable,
                        execution_duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                        blast_radius_nodes: 1,
                        failed_checks: vec![FailedCheck {
                            symbol: symbol_path.to_string(),
                            error_type: "UnsupportedLanguage".to_string(),
                            expected: Some("a language axiom can evaluate".to_string()),
                            actual: Some(format!(
                                "{symbol_path:?} is defined in a .{ext} file, and axiom has no evaluator for it"
                            )),
                            stack_trace_ast_nodes: vec![symbol_path.to_string()],
                            hint: Some(
                                "Run this symbol's own test suite instead and report the outcome \
                                 with axiom_record_verification; axiom_get_blast_radius will name \
                                 the tests to run."
                                    .to_string(),
                            ),
                            diagnostics: Vec::new(),
                        }],
                        passed_checks_count: 0,
                        passed_checks_basis: String::new(),
                        stdout: String::new(),
                        stderr: format!("no evaluator for .{ext}"),
                        memory_allocated_bytes: None,
                        compile_cache: None,
                        diagnostics: Vec::new(),
                        suggested_fixes: Vec::new(),
                    },
                });
            }
        }

        // 3. Rust, compiled by rustc and run as a process of its own.
        //
        // A substring check used to sit here and return CompilationError for
        // any snippet containing `???`, `@@@`, "invalid syntax" or "this is
        // not valid", before rustc saw it. `println!("???")` compiles, and the
        // only thing allowed to say otherwise is the compiler.
        //
        // Not a sandbox, whatever the old engine label said: this is the same
        // arrangement as tier 2, a temp directory and the real toolchain with
        // this process's privileges, and the label now says so. The work
        // directory is removed when `work` drops, on every path out.
        let work = match native::temp_work_dir("rs") {
            Ok(d) => d,
            Err(e) => {
                return Ok(unavailable_rustc(
                    task_id,
                    symbol_path,
                    start.elapsed().as_secs_f64() * 1000.0,
                    format!("could not create a work directory: {e}"),
                ));
            }
        };
        let temp_dir = work.path().to_path_buf();
        let src_file = temp_dir.join("eval_main.rs");
        let bin_file = temp_dir.join(if cfg!(windows) {
            "eval_main.exe"
        } else {
            "eval_main"
        });

        let edition = edition.unwrap_or(RUST_EDITION);
        // Format code into runnable harness
        let source_code = rust_program(code_snippet);
        let runs_tests = declares_tests(&source_code);
        if let Some(check) =
            unrun::unrun_check(&source_code, "rs", &["assert", "panic!("], runs_tests)
        {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let nothing_ran = unavailable_rustc(task_id, symbol_path, ms, String::new());
            return Ok(unrun::refusal(nothing_ran, unrun::uncalled(&check)));
        }

        if let Err(e) = std::fs::write(&src_file, &source_code) {
            return Ok(unavailable_rustc(
                task_id,
                symbol_path,
                start.elapsed().as_secs_f64() * 1000.0,
                format!("could not write the snippet to {}: {e}", src_file.display()),
            ));
        }

        // Compile. run_with_timeout confines the environment and ends the
        // whole process tree on timeout, for rustc and for the binary alike.
        //
        // The compile step is content-addressed: the same wrapped source under
        // the same rustc on the same platform produces the same binary, so a
        // repeat evaluation restores it and pays only the run. The verdict is
        // never cached: a hit still executes the binary, so a failing snippet
        // fails again and a nondeterministic one can still change its answer.
        let timeout = native::configured_timeout();
        let cache_key = if artifact_cache::enabled() {
            Some(artifact_cache::rustc_key(&source_code, edition))
        } else {
            None
        };
        let mut compile_cache: Option<String> = None;
        let mut have_binary = false;
        if let Some(key) = cache_key.as_deref() {
            if artifact_cache::restore(key, &temp_dir) && bin_file.exists() {
                have_binary = true;
                compile_cache = Some("hit".to_string());
            } else {
                compile_cache = Some("miss".to_string());
            }
        }
        if !have_binary {
            let mut rustc = Command::new("rustc");
            rustc
                .args(["--edition", edition])
                .arg(&src_file)
                .arg("-o")
                .arg(&bin_file)
                .arg("--crate-type")
                .arg("bin");
            if runs_tests {
                rustc.arg("--test");
            }
            let c_out = match native::run_with_timeout(rustc, timeout) {
                Ok(c) => c,
                Err(e) => {
                    return Ok(unavailable_rustc(
                        task_id,
                        symbol_path,
                        start.elapsed().as_secs_f64() * 1000.0,
                        format!("could not run rustc: {e}"),
                    ));
                }
            };
            if c_out.timed_out {
                let dur = start.elapsed().as_secs_f64() * 1000.0;
                return Ok(rustc_timeout(
                    task_id,
                    symbol_path,
                    dur,
                    timeout,
                    "rustc",
                    c_out,
                ));
            }
            // A `rustc` from before the edition refuses the flag, having looked
            // at no code.
            if !c_out.succeeded() && c_out.stderr.contains("argument for `--edition`") {
                return Ok(unavailable_rustc(
                    task_id,
                    symbol_path,
                    start.elapsed().as_secs_f64() * 1000.0,
                    format!(
                        "this rustc does not know edition {edition}: {}",
                        c_out.stderr
                    ),
                ));
            }
            if !c_out.succeeded() {
                let stderr = c_out.stderr.clone();
                let dur = start.elapsed().as_secs_f64() * 1000.0;
                let diags = native::parse_compiler_diagnostics(&stderr, &c_out.stdout);
                return Ok(CtopReport {
                    task_id,
                    engine: RUSTC_ENGINE.to_string(),
                    status: CtopStatus::CompilationError,
                    execution_duration_ms: dur,
                    blast_radius_nodes: 1,
                    failed_checks: vec![FailedCheck {
                        symbol: symbol_path.to_string(),
                        error_type: "RustcCompilationError".to_string(),
                        expected: Some("Clean compilation".to_string()),
                        actual: Some(stderr.clone()),
                        stack_trace_ast_nodes: vec![symbol_path.to_string()],
                        hint: Some(format!(
                            "Fix syntax or type error reported by compiler. It was compiled as edition {edition}."
                        )),
                        diagnostics: diags.clone(),
                    }],
                    passed_checks_count: 0,
                    passed_checks_basis: String::new(),
                    stdout: c_out.stdout,
                    stderr,
                    memory_allocated_bytes: None,
                    compile_cache,
                    diagnostics: diags,
                    suggested_fixes: Vec::new(),
                });
            }
            // Built by the exact rustc the key names, from exactly this
            // source; the source file itself is rewritten fresh every time
            // and is excluded.
            if let Some(key) = cache_key.as_deref() {
                artifact_cache::store(key, &temp_dir, &["eval_main.rs"]);
            }
        }

        // Run the binary as a process of its own.
        let r_out = match native::run_with_timeout(Command::new(&bin_file), timeout) {
            Ok(r) => r,
            Err(e) => {
                return Ok(unavailable_rustc(
                    task_id,
                    symbol_path,
                    start.elapsed().as_secs_f64() * 1000.0,
                    format!("could not run the compiled snippet: {e}"),
                ));
            }
        };
        let dur = start.elapsed().as_secs_f64() * 1000.0;
        drop(work);

        if r_out.timed_out {
            let mut report = rustc_timeout(
                task_id,
                symbol_path,
                dur,
                timeout,
                "the compiled snippet",
                r_out,
            );
            report.compile_cache = compile_cache;
            return Ok(report);
        }
        let executed = runs_tests.then(|| test_count::tests_executed(&r_out.stdout).unwrap_or(0));
        if r_out.succeeded() && executed == Some(0) {
            let mut report = unavailable_rustc(task_id, symbol_path, dur, String::new());
            report = unrun::refusal(report, unrun::NO_TEST_RAN.to_string());
            report.stdout = r_out.stdout;
            report.compile_cache = compile_cache;
            return Ok(report);
        }
        if r_out.succeeded() {
            let mut report = CtopReport::pass(
                task_id,
                RUSTC_ENGINE.to_string(),
                dur,
                code_snippet.matches("assert").count(),
                String::new(),
            );
            if let Some(tests) = executed {
                report.passed_checks_count = tests as usize;
                report.passed_checks_basis = "tests the harness reported as run".to_string();
            }
            report.stdout = r_out.stdout;
            report.stderr = r_out.stderr;
            report.memory_allocated_bytes = r_out.peak_memory_bytes;
            report.compile_cache = compile_cache;
            return Ok(report);
        }
        let stderr = r_out.stderr.clone();
        // The test harness reports a failure on stdout.
        let said = if runs_tests { &r_out.stdout } else { &stderr };
        let mut report = CtopReport::fail(
            task_id,
            RUSTC_ENGINE.to_string(),
            dur,
            vec![FailedCheck {
                symbol: symbol_path.to_string(),
                error_type: "Panic/AssertionFailure".to_string(),
                expected: Some("the snippet to run to completion".to_string()),
                actual: Some(if said.is_empty() {
                    "Process exited with non-zero status".to_string()
                } else {
                    said.clone()
                }),
                stack_trace_ast_nodes: vec![symbol_path.to_string()],
                hint: Some(
                    "The snippet compiled, ran and failed; the output is its own".to_string(),
                ),
                diagnostics: Vec::new(),
            }],
            r_out.stdout,
            stderr,
        );
        report.memory_allocated_bytes = r_out.peak_memory_bytes;
        report.compile_cache = compile_cache;
        Ok(report)
    }
}

/// Whether `source` marks its checks with `#[test]`, which only the test
/// harness runs. A plain build leaves them out, and a `#[cfg(test)]` module with
/// them, so a failing test in one was a program with nothing in it and passed.
pub(crate) fn declares_tests(source: &str) -> bool {
    source.lines().map(str::trim_start).any(|line| {
        line.starts_with("#[test]") || (line.starts_with("#[cfg(") && line.contains("test"))
    })
}

/// The program a Rust snippet is compiled as.
///
/// A snippet with no `main` becomes the body of one, so statements and the
/// functions they use can stand side by side. Each function it declares without
/// parameters is then called: a snippet that only defines `fn check()` would
/// otherwise compile, run nothing and pass. Methods are left alone, which is
/// what the indentation is for.
fn rust_program(snippet: &str) -> String {
    if snippet.contains("fn main") {
        return snippet.to_string();
    }
    if declares_tests(snippet) {
        return format!(
            "#![allow(unused_variables, unused_mut, dead_code, unused_imports)]\n{snippet}\n"
        );
    }
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let outermost = snippet
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(indent_of)
        .min()
        .unwrap_or(0);
    let calls: String = snippet
        .lines()
        .filter(|line| indent_of(line) == outermost)
        .filter_map(|line| {
            let line = line.trim_start();
            let declared = line.strip_prefix("pub ").unwrap_or(line);
            let declared = declared.strip_prefix("async ").unwrap_or(declared);
            let (name, parameters) = declared.strip_prefix("fn ")?.split_once('(')?;
            let callable = parameters.trim_start().starts_with(')');
            callable.then(|| format!("    {}();\n", name.trim()))
        })
        .collect();
    // The statement before the calls may have ended without its semicolon.
    let calls = if calls.is_empty() {
        calls
    } else {
        format!(";\n{calls}")
    };
    format!(
        "#![allow(unused_variables, unused_mut, dead_code, unused_imports)]\nfn main() {{\n{snippet}\n{calls}}}\n"
    )
}

/// A rustc-tier command ran past the deadline. `what` names it.
fn rustc_timeout(
    task_id: String,
    symbol_path: &str,
    duration_ms: f64,
    timeout: std::time::Duration,
    what: &str,
    done: native::Finished,
) -> CtopReport {
    CtopReport {
        task_id,
        engine: RUSTC_ENGINE.to_string(),
        status: CtopStatus::Timeout,
        execution_duration_ms: duration_ms,
        blast_radius_nodes: 1,
        failed_checks: vec![FailedCheck {
            symbol: symbol_path.to_string(),
            error_type: "EvaluationTimeout".to_string(),
            expected: Some(format!("{what} to finish within {}s", timeout.as_secs())),
            actual: Some(format!(
                "{what} was still running after {}s and was killed{}",
                timeout.as_secs(),
                if done.drained {
                    ""
                } else {
                    "; something it started was still holding its output open, so the output below may be incomplete"
                }
            )),
            stack_trace_ast_nodes: vec![symbol_path.to_string()],
            hint: Some(
                "The snippet did not terminate, so nothing is known about whether it would have passed. Raise AXIOM_EVAL_TIMEOUT_SECS if the work is genuinely slow."
                    .to_string(),
            ),
            diagnostics: Vec::new(),
        }],
        passed_checks_count: 0,
        passed_checks_basis: String::new(),
        stdout: done.stdout,
        stderr: done.stderr,
        memory_allocated_bytes: done.peak_memory_bytes,
        compile_cache: None,
        diagnostics: Vec::new(),
        suggested_fixes: Vec::new(),
    }
}
