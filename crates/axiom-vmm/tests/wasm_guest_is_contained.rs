//! What a WebAssembly guest can reach of the process it runs in.
//!
//! Tier 1 is the one evaluator that is a sandbox, and its guest lives in the
//! same process as the MCP server. Found on 2026-12-24 by driving the shipped
//! binary: a module that made any WASI call took the server down with it, and
//! one that asked for 2.6 GB was given it. No test had a guest that did either.
//! `axiom-cli/tests/serve_protocol.rs` pins what the client on the other end of
//! the pipe sees.

use axiom_proto::{CtopReport, CtopStatus};
use axiom_vmm::{SandboxEngine, WasiEngine};

/// Not a language's `eval()`: nothing here interprets a string in this process.
/// It hands a module written in this file to the evaluator under test, which
/// runs it as a contained WebAssembly guest. Safe, and the point of the test.
async fn eval(snippet: &str) -> CtopReport {
    WasiEngine::new()
        .expect("engine")
        .execute_eval_in("anonymous", snippet, None)
        .await
        .expect("a report")
}

/// A module whose `run` prints `hello` to `fd`.
fn printing_to(fd: u32) -> String {
    format!(
        r#"(module
            (import "wasi_snapshot_preview1" "fd_write"
              (func $fd_write (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 8) "hello\0a")
            (func (export "run")
              (i32.store (i32.const 0) (i32.const 8))
              (i32.store (i32.const 4) (i32.const 6))
              (drop (call $fd_write
                (i32.const {fd}) (i32.const 0) (i32.const 1) (i32.const 100)))))"#
    )
}

#[tokio::test]
async fn what_a_guest_prints_is_in_its_report() {
    let report = eval(&printing_to(1)).await;
    assert_eq!(report.status, CtopStatus::Passed, "{report:?}");
    assert_eq!(report.stdout, "hello\n");

    let report = eval(&printing_to(2)).await;
    assert_eq!(report.status, CtopStatus::Passed, "{report:?}");
    assert_eq!(report.stderr, "hello\n");
}

/// Fuel bounds how long a guest computes. `memory.grow` is one instruction.
///
/// The guest traps when it is refused, so a pass here means it was not.
#[tokio::test]
async fn a_guest_cannot_take_as_much_memory_as_it_likes() {
    let grow = |pages: u32| {
        format!(
            r#"(module (memory 1)
                (func (export "run")
                  (if (i32.eq (memory.grow (i32.const {pages})) (i32.const -1))
                    (then unreachable))))"#
        )
    };

    let report = eval(&grow(40_000)).await;
    assert_eq!(
        report.status,
        CtopStatus::Failed,
        "a guest was given 2.6 GB: {report:?}"
    );

    // An ordinary amount is still there to be had: 16 MB.
    let report = eval(&grow(256)).await;
    assert_eq!(report.status, CtopStatus::Passed, "{report:?}");
}

/// The limit is on what a guest holds in total, so it cannot be had in pieces:
/// a module may declare several memories, and tables are host memory too.
#[tokio::test]
async fn the_memory_limit_cannot_be_split_up() {
    let several = (0..8).map(|_| "(memory 4000)").collect::<String>();
    let report = eval(&format!(r#"(module {several} (func (export "run")))"#)).await;
    assert_eq!(
        report.status,
        CtopStatus::Failed,
        "a guest was given eight memories of 250 MB: {report:?}"
    );

    let report = eval(
        r#"(module (table 1 funcref)
            (func (export "run")
              (if (i32.eq (table.grow (ref.null func) (i32.const 100000000)) (i32.const -1))
                (then unreachable))))"#,
    )
    .await;
    assert_eq!(
        report.status,
        CtopStatus::Failed,
        "a guest was given a table of 100 million entries: {report:?}"
    );
}
