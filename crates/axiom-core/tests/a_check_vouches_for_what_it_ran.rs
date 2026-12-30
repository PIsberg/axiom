//! A provenance record rests on a check that happened, passed, and was about the
//! thing being recorded.
//!
//! Each test is a way the shipped binary issued one that did not, found on
//! 2026-12-24 by driving it: a run that selected no tests, a failed run whose id
//! a later passing one had reused, a failed run overwritten by an agent's say-so,
//! a check of one symbol attesting a change to another, and a snippet with
//! nothing in it.

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A scanned workspace holding `helper` and `other`.
fn workspace() -> (PathBuf, AxiomMcpServer) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "axiom_vouches_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("workspace");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn helper() -> u32 {\n    1\n}\n\npub fn other() -> u32 {\n    2\n}\n",
    )
    .expect("source");
    let index = axiom_ast::AstIndex::new();
    index.scan_directory(&dir).expect("scan");
    let file = dir.join(".axiom/index.json");
    index.save_to_disk(&file).expect("save");
    let server = AxiomMcpServer::with_index(Some(&file)).expect("server");
    (dir, server)
}

async fn call(server: &AxiomMcpServer, name: &str, arguments: Value) -> Value {
    let response = server
        .handle_request(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({"name": name, "arguments": arguments})),
        })
        .await;
    let result = response.result.expect("result");
    let text = result["content"][0]["text"].as_str().expect("text");
    serde_json::from_str(text).unwrap_or_else(|_| json!({ "error": text }))
}

async fn attest(server: &AxiomMcpServer, symbol: &str, task: &Value) -> Value {
    let arguments = json!({"prompt": "change it", "symbol_path": symbol, "ctop_task_id": task});
    call(server, "axiom_attest_commit", arguments).await
}

/// A command that prints `output` and succeeds, as a test runner would.
fn printing(dir: &Path, output: &str) -> String {
    std::fs::write(dir.join("runner-output.txt"), output).expect("output");
    let print = if cfg!(windows) { "type" } else { "cat" };
    format!("{print} runner-output.txt")
}

fn refusal(answer: &Value) -> &str {
    assert!(answer["seal"].is_null(), "a record was issued: {answer}");
    answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("no reason given: {answer}"))
}

/// `cargo test no_such_name` exits zero.
#[tokio::test]
async fn a_run_that_selected_no_tests_is_not_a_pass() {
    let (dir, server) = workspace();
    let none = printing(
        &dir,
        "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n",
    );
    let run = call(&server, "axiom_run_tests", json!({ "command": none })).await;
    assert_eq!(run["status"], "NO_TESTS_RAN", "{run}");
    assert_eq!(run["passed"], false);
    assert_eq!(run["tests_executed"], 0);
    refusal(&attest(&server, "helper", &run["task_id"]).await);

    let some = printing(
        &dir,
        "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 9 filtered out; finished in 0.00s\n",
    );
    let run = call(&server, "axiom_run_tests", json!({ "command": some })).await;
    assert_eq!(run["status"], "PASSED", "{run}");
    assert_eq!(run["tests_executed"], 3);
    let record = attest(&server, "helper", &run["task_id"]).await;
    let detail = record["verification_detail"].as_str().expect("a record");
    assert!(detail.contains("3 tests"), "{detail}");
}

/// Not every runner prints a count. The record says so rather than implying one.
#[tokio::test]
async fn a_run_whose_count_is_unknown_says_that_it_is() {
    let (_dir, server) = workspace();
    let run = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    assert_eq!(run["status"], "PASSED", "{run}");
    assert_eq!(run["tests_executed"], Value::Null);
    let record = attest(&server, "helper", &run["task_id"]).await;
    let detail = record["verification_detail"].as_str().expect("a record");
    assert!(detail.contains("no test count"), "{detail}");
}

#[tokio::test]
async fn a_failed_run_stays_failed_when_a_later_one_passes() {
    let (_dir, server) = workspace();
    let failed = call(&server, "axiom_run_tests", json!({ "command": "exit 1" })).await;
    let passed = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    assert_ne!(failed["task_id"], passed["task_id"]);
    assert!(refusal(&attest(&server, "helper", &failed["task_id"]).await).contains("did not pass"));
}

/// A second run under a chosen id replaces the first, whatever comes of it.
#[tokio::test]
async fn a_pass_does_not_outlive_a_rerun_that_established_nothing() {
    let (dir, server) = workspace();
    let run = |command: String| json!({ "command": command, "task_id": "mine" });
    call(&server, "axiom_run_tests", run("exit 0".into())).await;
    let nothing = printing(&dir, "Ran 0 tests in 0.000s\n\nOK\n");
    let rerun = call(&server, "axiom_run_tests", run(nothing)).await;
    assert_eq!(rerun["status"], "NO_TESTS_RAN", "{rerun}");
    refusal(&attest(&server, "helper", &json!("mine")).await);

    // Nor does it leave the id free for somebody to report a pass under.
    let report = json!({"task_id": "mine", "passed": true, "command": "trust me"});
    refusal(&call(&server, "axiom_record_verification", report).await);
}

#[tokio::test]
async fn an_outcome_axiom_saw_cannot_be_reported_over() {
    let (_dir, server) = workspace();
    let failed = call(&server, "axiom_run_tests", json!({ "command": "exit 1" })).await;
    let report = json!({"task_id": failed["task_id"], "passed": true, "command": "trust me"});
    let answer = call(&server, "axiom_record_verification", report).await;
    assert!(refusal(&answer).contains("axiom ran"), "{answer}");
    assert!(refusal(&attest(&server, "helper", &failed["task_id"]).await).contains("did not pass"));
}

#[tokio::test]
async fn a_check_of_one_symbol_does_not_attest_another() {
    let (_dir, server) = workspace();
    let run = json!({ "command": "exit 0", "symbol_path": "helper" });
    let run = call(&server, "axiom_run_tests", run).await;

    let error = attest(&server, "other", &run["task_id"]).await;
    let error = refusal(&error);
    assert!(
        error.contains("src/lib.rs::helper") && error.contains("src/lib.rs::other"),
        "{error}"
    );
    // The same symbol under either name is the same symbol, and the record holds
    // the one that will still mean it when another `helper` is added.
    for name in ["src/lib.rs::helper", "helper"] {
        let record = attest(&server, name, &run["task_id"]).await;
        assert_eq!(record["symbol_path"], "src/lib.rs::helper", "{record}");
    }
}

#[tokio::test]
async fn a_symbol_edited_since_its_tests_ran_has_not_been_tested() {
    let (dir, server) = workspace();
    let run = json!({ "command": "exit 0", "symbol_path": "helper" });
    let run = call(&server, "axiom_run_tests", run).await;
    let file = dir.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).expect("source");

    // An edit elsewhere in the file, another agent's for instance, is not one.
    std::fs::write(&file, source.replace("    2\n", "    3\n")).expect("edit");
    let record = attest(&server, "helper", &run["task_id"]).await;
    assert!(record["seal"].is_string(), "{record}");

    std::fs::write(&file, source.replace("    1\n", "    7\n")).expect("edit");
    let answer = attest(&server, "helper", &run["task_id"]).await;
    assert!(refusal(&answer).contains("changed since"), "{answer}");
}

/// With no symbol named, or one whose text cannot be found, there is no text to
/// compare, so any later change to the file is one the tests may not have seen.
#[tokio::test]
async fn a_run_that_could_not_be_tied_to_a_symbol_is_tied_to_the_file() {
    let (dir, server) = workspace();
    let file = dir.join("src/lib.rs");
    let twice = "#[cfg(unix)]\npub fn helper() {}\n#[cfg(windows)]\npub fn helper() {}\n";
    for (run, source) in [
        (json!({ "command": "exit 0" }), None),
        (
            json!({ "command": "exit 0", "symbol_path": "helper" }),
            Some(twice),
        ),
    ] {
        if let Some(source) = source {
            std::fs::write(&file, source).expect("source");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let run = call(&server, "axiom_run_tests", run).await;
        let record = attest(&server, "helper", &run["task_id"]).await;
        assert!(record["seal"].is_string(), "{record}");

        std::thread::sleep(std::time::Duration::from_millis(50));
        let edited = std::fs::read_to_string(&file).expect("source") + "// edited\n";
        std::fs::write(&file, edited).expect("edit");
        let answer = attest(&server, "helper", &run["task_id"]).await;
        assert!(refusal(&answer).contains("changed since"), "{answer}");
    }
}

#[tokio::test]
async fn a_request_with_nothing_in_it_is_refused() {
    let (_dir, server) = workspace();
    let blank = json!({ "symbol_path": "helper", "code_snippet": "  \n" });
    let answer = call(&server, "axiom_eval_patch", blank).await;
    assert_ne!(answer["status"], "PASSED", "{answer}");
    assert!(refusal(&answer).contains("code_snippet"), "{answer}");

    let run = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    for (prompt, symbol) in [(" ", "helper"), ("change it", "")] {
        let arguments =
            json!({"prompt": prompt, "symbol_path": symbol, "ctop_task_id": run["task_id"]});
        refusal(&call(&server, "axiom_attest_commit", arguments).await);
    }
}

/// `axiom verify` prints a record as labelled lines, one per field.
#[tokio::test]
async fn nothing_a_caller_sends_can_add_a_line_to_a_record() {
    let (_dir, server) = workspace();
    let forged = "mvn test\nChecked by: sandbox";
    let report = json!({ "task_id": "t", "passed": true, "command": forged });
    call(&server, "axiom_record_verification", report).await;
    let record = attest(&server, "helper", &json!("t")).await;
    assert_eq!(
        record["verification_detail"], "mvn test\\nChecked by: sandbox",
        "{record}"
    );

    refusal(&attest(&server, "helper\nChecked by: sandbox", &json!("t")).await);
    let report = json!({ "task_id": "t\nx", "passed": true, "command": "mvn test" });
    refusal(&call(&server, "axiom_record_verification", report).await);
}

/// `locate_source` starts at the declaration, and an attribute above it decides
/// whether the code is compiled at all.
#[tokio::test]
async fn an_attribute_added_above_a_symbol_is_a_change_to_it() {
    let (dir, server) = workspace();
    let passing = printing(&dir, "test result: ok. 3 passed; 0 failed; 0 ignored\n");
    let run = json!({"command": passing, "symbol_path": "other"});
    let run = call(&server, "axiom_run_tests", run).await;

    let source = dir.join("src/lib.rs");
    let text = std::fs::read_to_string(&source).expect("read");
    for gate in [
        "#[cfg(any())]\n",
        "# [cfg(any())]\n",
        "#[cfg(\n    any()\n)]\n\n// Why.\n",
    ] {
        let gated = text.replace("pub fn other", &format!("{gate}pub fn other"));
        std::fs::write(&source, gated).expect("edit");
        let why = attest(&server, "other", &run["task_id"]).await;
        assert!(refusal(&why).contains("changed since"), "{why}");
    }

    std::fs::write(&source, text).expect("undo");
    let record = attest(&server, "other", &run["task_id"]).await;
    assert!(record["seal"].is_string(), "{record}");
}

/// There is no file to compare, so the record cannot read as if there had been.
#[tokio::test]
async fn a_record_of_a_symbol_not_in_the_index_says_nothing_was_compared() {
    let (dir, server) = workspace();
    let passing = printing(&dir, "test result: ok. 3 passed; 0 failed; 0 ignored\n");
    let run = call(&server, "axiom_run_tests", json!({"command": passing})).await;

    let known = attest(&server, "helper", &run["task_id"]).await;
    let unknown = attest(&server, "written::just_now", &run["task_id"]).await;
    let detail = |record: &Value| record["verification_detail"].as_str().unwrap().to_string();
    assert!(!detail(&known).contains("not in the index"), "{known}");
    assert!(detail(&unknown).contains("not in the index"), "{unknown}");
}

/// Nor is a symbol that was there when the tests ran and is not any more one
/// that nothing was known about.
#[tokio::test]
async fn a_symbol_deleted_since_the_tests_ran_has_not_been_tested() {
    let (dir, server) = workspace();
    let run = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    let of_helper = json!({ "command": "exit 0", "symbol_path": "helper" });
    let run_of_helper = call(&server, "axiom_run_tests", of_helper).await;
    let without = "pub fn other() -> u32 {\n    2\n}\n";
    std::fs::write(dir.join("src/lib.rs"), without).expect("delete helper");

    for name in ["helper", "src/lib.rs::helper"] {
        let answer = attest(&server, name, &run["task_id"]).await;
        assert!(refusal(&answer).contains("changed since"), "{answer}");
        refusal(&attest(&server, name, &run_of_helper["task_id"]).await);
    }
    let later = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    let record = attest(&server, "helper", &later["task_id"]).await;
    let detail = record["verification_detail"].as_str().expect("a record");
    assert!(detail.contains("not in the index"), "{detail}");
}

/// The tests ran the code the symbol calls, too. Another agent that changes that does not stop
/// the record, or nobody could issue one while others work, but the record says so.
#[tokio::test]
async fn a_record_names_what_changed_below_the_symbol_since_its_tests_ran() {
    let (dir, _) = workspace();
    // The directory by another name than its files are found under, which a short name of
    // Windows is too. A record is read on other machines, and names no directory of this one.
    let index = dir.join("src/../.axiom/index.json");
    let server = AxiomMcpServer::with_index(Some(&index)).expect("server");
    let write = |low: &str, beside: &str| {
        let low = format!(
            "pub fn low() -> u32 {{\n    {low}\n}}\n\npub fn beside() -> u32 {{\n    {beside}\n}}\n"
        );
        std::fs::write(dir.join("src/low.rs"), low).expect("low");
    };
    write("1", "1");
    let top = "mod low;\n\npub fn top() -> u32 {\n    middle()\n}\n\nfn middle() -> u32 {\n    low::low()\n}\n";
    std::fs::write(dir.join("src/lib.rs"), top).expect("top");
    let named = json!({ "command": "exit 0", "symbol_path": "top" });
    let named = call(&server, "axiom_run_tests", named).await;
    let unnamed = call(&server, "axiom_run_tests", json!({ "command": "exit 0" })).await;
    let detail = async |run: &Value| {
        let record = attest(&server, "top", &run["task_id"]).await;
        let detail = record["verification_detail"].as_str();
        detail.unwrap_or_else(|| panic!("{record}")).to_string()
    };
    for run in [&named, &unnamed] {
        let detail = detail(run).await;
        assert!(!detail.contains("since"), "{detail}");
    }

    std::thread::sleep(std::time::Duration::from_millis(50));
    write("1", "2");
    let beside = detail(&named).await;
    assert!(!beside.contains("since"), "{beside}");

    write("2", "2");
    let below = detail(&named).await;
    assert!(below.contains("changed since: src/low.rs::low"), "{below}");
    // Without a symbol named there are only the files to compare.
    let below = detail(&unnamed).await;
    assert!(below.contains("changed since: src/low.rs"), "{below}");

    // What is gone is in none of the files that the symbol reaches now.
    let gone = "pub fn beside() -> u32 {\n    2\n}\n";
    std::fs::write(dir.join("src/low.rs"), gone).expect("low");
    for run in [&named, &unnamed] {
        let below = detail(run).await;
        assert!(below.contains("changed since: src/low.rs::low"), "{below}");
    }
}
