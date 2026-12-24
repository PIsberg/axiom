//! Tier 1: a WebAssembly module, run in this process by wasmtime.
//!
//! This is the one tier that is a sandbox, and the guest shares a process with
//! the MCP server, so what the guest can reach of that process matters. Three
//! things it could reach, it no longer can:
//!
//! - **The protocol.** The guest inherited stdout, and stdout is the JSON-RPC
//!   channel. A snippet that printed was writing into the stream an agent reads
//!   replies from, and could have written a reply. Its output is captured and
//!   returned in the report, like every other tier's.
//! - **The server's life.** The synchronous WASI shims block on a runtime of
//!   their own, which panics on a thread that already drives one, and the
//!   server's does. Any module that made a WASI call at all took the whole
//!   server down, and every verification it was holding with it. The guest runs
//!   as a task of its own through the asynchronous shims, and a panic there is a
//!   refusal rather than an exit.
//! - **The machine's memory.** Fuel bounds how long a guest computes and says
//!   nothing about `memory.grow`. What it can hold is capped, in total: a limit
//!   on each memory is no limit on a module that declares many.
//!
//! A deadline covers what fuel cannot: a guest asleep in a host call burns none,
//! and one looping over an expensive call burns next to none. It ends the guest
//! rather than the wait for it, because the run is dropped where it stands and
//! its memory with it. For that the guest has to give the deadline a turn, so
//! every `TICK` the epoch moves and it yields.

use crate::sandbox;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use wasmtime::{Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;

/// How much a guest may compute before it traps.
const FUEL: u64 = 10_000_000;

/// How often a running guest yields, so that its deadline is looked at.
const TICK: Duration = Duration::from_millis(10);

/// How much linear memory a guest may hold when
/// `AXIOM_SANDBOX_MEMORY_LIMIT_MB` does not say.
const DEFAULT_MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// Tables are host memory as well, a pointer or so to an element. WASI modules
/// have one memory and a table for their indirect calls.
const MAX_TABLES: usize = 4;
const MAX_TABLE_ELEMENTS: usize = 100_000;

/// How much a guest may print to each stream before it traps.
const OUTPUT_LIMIT: usize = 1024 * 1024;

struct Host {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

/// How a guest's run ended.
pub(crate) enum Outcome {
    /// The entry point ran and returned.
    Returned,
    /// It trapped: an `unreachable`, a bad access, no fuel, no memory.
    Trapped(String),
    /// The module has no such export, so nothing was executed.
    NoEntryPoint,
    /// The module could not be linked or its start function failed.
    NotInstantiated(String),
}

pub(crate) struct Run {
    pub outcome: Outcome,
    pub stdout: String,
    pub stderr: String,
}

/// Why there is no `Run` to report. Neither says anything about the snippet.
pub(crate) enum Interrupted {
    TimedOut,
    Panicked,
}

/// Run `entrypoint`, a function taking and returning nothing, for no longer
/// than `deadline`.
pub(crate) async fn run(
    engine: &Engine,
    module: Module,
    entrypoint: &str,
    deadline: Duration,
) -> Result<Run, Interrupted> {
    let (engine, entrypoint) = (engine.clone(), entrypoint.to_string());
    // A thread and not a timer: on a runtime with one worker, a guest that does
    // not yield is what keeps the timer from firing. It ends with `_running`.
    let (_running, ended) = std::sync::mpsc::channel::<()>();
    let clock = engine.clone();
    std::thread::spawn(move || {
        while ended.recv_timeout(TICK) == Err(RecvTimeoutError::Timeout) {
            clock.increment_epoch();
        }
    });
    let guest = async move { run_guest(&engine, &module, &entrypoint).await };
    match tokio::spawn(tokio::time::timeout(deadline, guest)).await {
        Ok(Ok(run)) => Ok(run),
        Ok(Err(_)) => Err(Interrupted::TimedOut),
        Err(_) => Err(Interrupted::Panicked),
    }
}

async fn run_guest(engine: &Engine, module: &Module, entrypoint: &str) -> Run {
    let stdout = MemoryOutputPipe::new(OUTPUT_LIMIT);
    let stderr = MemoryOutputPipe::new(OUTPUT_LIMIT);
    let outcome = call(engine, module, entrypoint, &stdout, &stderr)
        .await
        .unwrap_or_else(|e| Outcome::NotInstantiated(format!("{e:#}")));
    let text = |pipe: &MemoryOutputPipe| String::from_utf8_lossy(&pipe.contents()).into_owned();
    Run {
        outcome,
        stdout: text(&stdout),
        stderr: text(&stderr),
    }
}

async fn call(
    engine: &Engine,
    module: &Module,
    entrypoint: &str,
    stdout: &MemoryOutputPipe,
    stderr: &MemoryOutputPipe,
) -> wasmtime::Result<Outcome> {
    let mut linker: Linker<Host> = Linker::new(engine);
    p1::add_to_linker_async(&mut linker, |host| &mut host.wasi)?;

    let memory = sandbox::configured_memory_limit_bytes().unwrap_or(DEFAULT_MEMORY_LIMIT);
    let host = Host {
        wasi: WasiCtxBuilder::new()
            .stdout(stdout.clone())
            .stderr(stderr.clone())
            .build_p1(),
        limits: StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(memory)
            .tables(MAX_TABLES)
            .table_elements(MAX_TABLE_ELEMENTS)
            .instances(1)
            .build(),
    };
    let mut store = Store::new(engine, host);
    store.limiter(|host| &mut host.limits);
    store.set_fuel(FUEL)?;
    store.set_epoch_deadline(1);
    store.epoch_deadline_async_yield_and_update(1);

    let instance = linker.instantiate_async(&mut store, module).await?;
    let Ok(entry) = instance.get_typed_func::<(), ()>(&mut store, entrypoint) else {
        return Ok(Outcome::NoEntryPoint);
    };
    Ok(match entry.call_async(&mut store, ()).await {
        Ok(()) => Outcome::Returned,
        Err(trap) => Outcome::Trapped(format!("{trap:#}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fuel is spent by instructions, and a guest asleep in a host call runs
    /// none. The deadline is an argument here so that raising
    /// `AXIOM_EVAL_TIMEOUT_SECS` in CI does not weaken this.
    #[tokio::test]
    async fn a_guest_asleep_in_a_host_call_is_given_up_on() {
        let engine = crate::WasiEngine::new().expect("engine").engine;
        // One clock subscription at address 0, a minute ahead.
        let module = Module::new(
            &engine,
            r#"(module
                (import "wasi_snapshot_preview1" "poll_oneoff"
                  (func $poll_oneoff (param i32 i32 i32 i32) (result i32)))
                (memory (export "memory") 1)
                (func (export "run")
                  (i32.store (i32.const 16) (i32.const 1))
                  (i64.store (i32.const 24) (i64.const 60000000000))
                  (drop (call $poll_oneoff
                    (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 128)))))"#,
        )
        .expect("module");

        let started = std::time::Instant::now();
        let run = run(&engine, module, "run", Duration::from_millis(200)).await;

        assert!(matches!(run, Err(Interrupted::TimedOut)));
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// Fuel counts instructions, so a loop around one expensive host call costs
    /// almost none of it, and such a call is ready at once, so the guest never
    /// gave the deadline a turn either.
    #[tokio::test]
    async fn a_guest_that_loops_over_an_expensive_call_is_ended_at_the_deadline() {
        let engine = crate::WasiEngine::new().expect("engine").engine;
        let module = Module::new(
            &engine,
            r#"(module
                (import "wasi_snapshot_preview1" "random_get"
                  (func $random_get (param i32 i32) (result i32)))
                (memory (export "memory") 2)
                (func (export "run")
                  (loop $again
                    (drop (call $random_get (i32.const 0) (i32.const 65536)))
                    (br $again))))"#,
        )
        .expect("module");

        let started = std::time::Instant::now();
        let run = run(&engine, module, "run", Duration::from_millis(200)).await;

        assert!(
            matches!(run, Err(Interrupted::TimedOut)),
            "it ran for {:?} against a deadline of 200 ms",
            started.elapsed()
        );
    }
}
