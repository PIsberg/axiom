//! What `axiom serve` puts on the wire, driven as a real stdio process.
//!
//! JSON-RPC 2.0 draws one line the server was on the wrong side of: a
//! notification is a message with no `id`, and it must draw no response.
//! `notifications/initialized` is the first thing an MCP client sends after
//! `initialize`, and the server answered it with an `id: null` "method not
//! found" error, which a strict client treats as a protocol violation.
//!
//! And a line that is not JSON at all was dropped in silence, so a client that
//! sent one and waited for its answer waited forever. The spec's answer is a
//! parse error with a null id.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Feed the given lines to `axiom serve` and return the response lines it
/// wrote to stdout.
fn serve(lines: &[&str]) -> Vec<serde_json::Value> {
    serve_bytes((lines.join("\n") + "\n").as_bytes())
}

fn serve_bytes(input: &[u8]) -> Vec<serde_json::Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn axiom serve");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input).expect("write requests");
        // Dropping stdin closes it, so the read loop reaches EOF and the
        // process exits rather than blocking this test.
    }

    let out = child.wait_with_output().expect("wait for serve");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("non-JSON line {l:?}: {e}")))
        .collect()
}

#[test]
fn a_notification_draws_no_response() {
    let responses = serve(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ]);

    // initialize and tools/list each answer; the notification does not. Three
    // messages in, two responses out.
    assert_eq!(
        responses.len(),
        2,
        "the notification must not be answered: {responses:#?}"
    );
    let ids: Vec<_> = responses.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, vec![serde_json::json!(1), serde_json::json!(2)]);
}

#[test]
fn a_line_that_is_not_json_is_a_parse_error_with_a_null_id() {
    let responses = serve(&[
        "this is not json at all",
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#,
    ]);

    assert_eq!(responses.len(), 2, "{responses:#?}");
    let parse_error = &responses[0];
    assert_eq!(parse_error["id"], serde_json::Value::Null);
    assert_eq!(
        parse_error["error"]["code"], -32700,
        "a parse error is -32700 by the spec: {parse_error}"
    );
    // The valid request that followed is still answered, so one bad line does
    // not derail the session.
    assert_eq!(responses[1]["id"], serde_json::json!(7));
}

/// Each of these left the client waiting for an answer to id 3, or for any
/// answer at all: a request with no method was answered with no id, and one
/// byte that is not text ended the session.
#[test]
fn a_message_that_makes_no_sense_costs_only_itself() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":3}\n\xff\xfe\n{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/list\"}\n";
    let responses = serve_bytes(input);
    let codes: Vec<_> = responses
        .iter()
        .map(|r| (r["id"].clone(), r["error"]["code"].clone()))
        .collect();
    let null = serde_json::Value::Null;
    assert_eq!(
        codes,
        [
            (3.into(), (-32600).into()),
            (null.clone(), (-32700).into()),
            (4.into(), null)
        ],
        "{responses:#?}"
    );
}

/// A client asks with a ping whether the server is still there, and gives up on
/// one that does not answer. That was every server with a test suite running,
/// and the answer after it was "method not found".
#[test]
fn a_ping_is_answered_while_a_tool_runs() {
    let slow = if cfg!(windows) {
        "ping -n 5 127.0.0.1"
    } else {
        "sleep 4"
    };
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "axiom_run_tests", "arguments": { "command": slow } }
    });
    let responses = serve(&[
        &call.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ]);
    let ids: Vec<_> = responses.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [2, 1, 3], "the rest in the order they were sent");
    assert_eq!(responses[0]["result"], serde_json::json!({}));
}

fn run_tests(id: u32, command: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": { "name": "axiom_run_tests", "arguments": { "command": command } }
    })
    .to_string()
}

fn cancelled(id: u32) -> String {
    serde_json::json!({
        "jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": { "requestId": id, "reason": "the user pressed escape" }
    })
    .to_string()
}

/// A client that took back a request got the answer all the same, when the command ended,
/// and what it asked next waited for that (#144).
#[test]
fn a_request_that_is_taken_back_ends_what_it_runs_and_is_not_answered() {
    let dir = std::env::temp_dir().join(format!("axiom-cancel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".axiom")).expect("create the workspace");
    let long = if cfg!(windows) {
        "echo 1> started & ping -n 31 127.0.0.1 & echo 1> ended"
    } else {
        "touch started; sleep 30; touch ended"
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("serve")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn axiom serve");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut say = |line: &str| writeln!(stdin, "{line}").expect("write");

    say(&run_tests(1, long));
    let waited = std::time::Instant::now();
    while !dir.join("started").exists() {
        assert!(waited.elapsed() < Duration::from_secs(20), "it never began");
        std::thread::sleep(Duration::from_millis(20));
    }
    let taken_back = std::time::Instant::now();
    say(&cancelled(1));
    // One that is over, or that never was, is no reason to end what comes after it.
    say(&run_tests(2, "echo two"));
    say(&cancelled(1));
    say(&cancelled(77));
    say(&run_tests(3, "echo three"));
    drop(stdin);

    let out = child.wait_with_output().expect("wait for serve");
    let took = taken_back.elapsed();
    let answers: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("a response"))
        .collect();
    let ids: Vec<_> = answers.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [2, 3], "{answers:#?}");
    for (answer, said) in answers.iter().zip(["two", "three"]) {
        assert!(answer.to_string().contains(said), "{answer}");
    }
    assert!(took < Duration::from_secs(15), "it took {took:?}");
    assert!(!dir.join("ended").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// One that waits for its turn never gets it, so a change that was taken back is not made.
#[test]
fn a_request_that_is_taken_back_before_its_turn_does_not_run() {
    let made = std::env::temp_dir().join(format!("axiom-not-made-{}", std::process::id()));
    let _ = std::fs::remove_file(&made);
    let slow = if cfg!(windows) {
        "ping -n 4 127.0.0.1"
    } else {
        "sleep 3"
    };
    let responses = serve(&[
        &run_tests(1, slow),
        &run_tests(2, &format!("echo 1> \"{}\"", made.display())),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
        &cancelled(2),
    ]);
    let ids: Vec<_> = responses.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [1, 3], "{responses:#?}");
    assert!(!made.exists(), "it ran");
}

/// A WebAssembly guest runs inside the server, and it inherited the server's
/// stdout, which is the channel these replies arrive on. It never got as far as
/// writing there: the WASI call it printed with took the process down first, so
/// the client saw its pipe close with the request unanswered.
#[test]
fn a_guest_that_prints_neither_ends_the_session_nor_writes_into_it() {
    let snippet = r#"(module
        (import "wasi_snapshot_preview1" "fd_write"
          (func $fd_write (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 8) "{\22id\22:2}\0a")
        (func (export "run")
          (i32.store (i32.const 0) (i32.const 8))
          (i32.store (i32.const 4) (i32.const 9))
          (drop (call $fd_write
            (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 100)))))"#;
    let eval = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "axiom_eval_patch", "arguments": {
            "symbol_path": "anonymous", "code_snippet": snippet}}
    });
    let responses = serve(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        &eval.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ]);

    let ids: Vec<_> = responses.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, vec![1, 2, 3], "{responses:#?}");
    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .expect("a tool result");
    let report: serde_json::Value = serde_json::from_str(text).expect("a report");
    assert_eq!(report["status"], "PASSED", "{report}");
    assert_eq!(report["stdout"], "{\"id\":2}\n", "{report}");
}

#[test]
fn a_tool_level_error_is_flagged_as_an_error_result() {
    // A tool that ran and reported a problem is a result with isError set, not
    // a JSON-RPC error: the agent is meant to read the message and react, and
    // an MCP client only surfaces it to the model when it is flagged.
    let responses = serve(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"axiom_query_symbol","arguments":{"symbol_path":"does::not::exist"}}}"#,
    ]);

    let call = responses
        .iter()
        .find(|r| r["id"] == serde_json::json!(2))
        .expect("a response");
    assert_eq!(
        call["result"]["isError"],
        serde_json::json!(true),
        "a not-found result must be flagged as an error: {call}"
    );
}

/// A workspace with one Go file, and a `go` on the path that does not return
/// until it is let go.
struct SlowToolchain(PathBuf);

impl SlowToolchain {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("axiom-slow-go-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).expect("create the workspace");
        std::fs::write(dir.join("main.go"), "package main\n\nfunc Target() {}\n").expect("write");

        let (probed, release) = (dir.join("probed"), dir.join("release"));
        if cfg!(windows) {
            let script = format!(
                "@echo off\r\necho probed> \"{}\"\r\n:wait\r\nif exist \"{}\" exit /b 0\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 2 127.0.0.1 >nul\r\ngoto wait\r\n",
                probed.display(),
                release.display()
            );
            std::fs::write(dir.join("bin/go.cmd"), script).expect("write go.cmd");
        } else {
            let script = format!(
                "#!/bin/sh\necho probed > '{}'\nwhile [ ! -e '{}' ]; do /bin/sleep 0.1; done\n",
                probed.display(),
                release.display()
            );
            std::fs::write(dir.join("bin/go"), script).expect("write go");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let runs = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(dir.join("bin/go"), runs).expect("chmod");
            }
        }
        let slow = Self(dir);
        let scanned = slow.axiom(&["scan", "--path", "."]).status().expect("scan");
        assert!(scanned.success());
        slow
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn axiom(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_axiom"));
        command
            .args(args)
            .current_dir(&self.0)
            .env("PATH", self.0.join("bin"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }
}

impl Drop for SlowToolchain {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("release"), "");
        std::thread::sleep(Duration::from_millis(1500));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every language's compiler was asked for its version, one after the other,
/// before the server read its first line, and before `axiom search` searched. On
/// a tree of Java and Kotlin that was most of the wait.
#[test]
fn no_answer_waits_for_a_toolchain_it_does_not_need() {
    let slow = SlowToolchain::new();
    let answer = |mut child: std::process::Child| {
        let stdout = child.stdout.take().expect("stdout");
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let _ = send.send(line.unwrap_or_default());
            }
        });
        let line = lines.recv_timeout(Duration::from_secs(20));
        let _ = child.kill();
        let _ = child.wait();
        line.expect("no answer while the toolchain is busy")
    };

    let search = slow
        .axiom(&["search", "--query", "Target"])
        .spawn()
        .expect("search");
    answer(search);
    assert!(
        !slow.path().join("probed").exists(),
        "a search compiles nothing, so it has no toolchain to look for"
    );

    let mut serve = slow.axiom(&["serve"]).spawn().expect("serve");
    let mut stdin = serve.stdin.take().expect("stdin");
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"axiom_query_symbol","arguments":{{"symbol_path":"Target"}}}}}}"#
    )
    .expect("ask");
    let line = answer(serve);
    assert!(line.contains("main.go::Target"), "{line}");
}
