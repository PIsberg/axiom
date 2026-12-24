//! A mutation changes the one symbol it named, and undoing it undoes all of it.
//!
//! Found on 2026-12-24 by driving the shipped binary: a rollback left the
//! symbol with a hash it never had, a mutation under a short name created a
//! second symbol beside the real one, every mutation moved the recorded
//! position down a line, and one that never reached the index on disk still
//! answered `APPLIED` (#107).

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const HELPER: &str = "src/lib.rs::helper";

/// A scanned workspace with one `helper` and two functions called `twin`.
fn workspace() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "axiom_exact_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("workspace");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn twin() -> u32 {\n    0\n}\n\npub fn helper() -> u32 {\n    twin()\n}\n",
    )
    .expect("source");
    std::fs::write(dir.join("src/b.rs"), "pub fn twin() -> u32 {\n    2\n}\n").expect("source");
    let index = axiom_ast::AstIndex::new();
    index.scan_directory(&dir).expect("scan");
    index.save_to_disk(&index_of(&dir)).expect("save");
    dir
}

fn index_of(dir: &Path) -> PathBuf {
    dir.join(".axiom/index.json")
}

fn server(dir: &Path) -> AxiomMcpServer {
    AxiomMcpServer::with_index(Some(&index_of(dir))).expect("server")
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

async fn mutate(server: &AxiomMcpServer, arguments: Value) -> Value {
    call(server, "axiom_apply_mutation", arguments).await
}

async fn symbol(server: &AxiomMcpServer, name: &str) -> Value {
    call(server, "axiom_query_symbol", json!({ "symbol_path": name })).await
}

#[tokio::test]
async fn a_rollback_puts_back_exactly_what_was_there() {
    let server = server(&workspace());
    let before = symbol(&server, HELPER).await;

    for content in ["fn helper() { a() }", "fn helper() { b() }"] {
        let stage = json!({"symbol_path": "helper", "content": content, "speculative": true});
        let staged = mutate(&server, stage).await;
        assert_eq!(staged["status"], "STAGED", "{staged}");
        assert_ne!(symbol(&server, HELPER).await["hash"], before["hash"]);
    }
    let undone = json!({"symbol_path": HELPER, "rollback_staged": true});
    let undone = mutate(&server, undone).await;

    assert_eq!(undone["status"], "ROLLED_BACK", "{undone}");
    assert_eq!(symbol(&server, HELPER).await, before);
}

#[tokio::test]
async fn rolling_back_a_symbol_that_did_not_exist_removes_it() {
    let server = server(&workspace());
    let stage = json!({"symbol_path": "src/new.rs::planned", "content": "fn planned() {}", "speculative": true});
    mutate(&server, stage).await;
    let undone = json!({"symbol_path": "src/new.rs::planned", "rollback_staged": true});
    mutate(&server, undone).await;

    let gone = symbol(&server, "src/new.rs::planned").await;
    assert!(gone["error"].is_string(), "{gone}");
    assert_eq!(gone["total_symbols_in_index"], 3, "{gone}");
}

#[tokio::test]
async fn a_short_name_changes_the_symbol_it_means() {
    let dir = workspace();
    let first = server(&dir);
    let before = symbol(&first, HELPER).await;
    let change = json!({"symbol_path": "helper", "content": "fn helper() { 9 }"});
    let applied = mutate(&first, change).await;
    assert_eq!(applied["status"], "APPLIED", "{applied}");
    assert_eq!(applied["symbol_path"], HELPER);
    assert_eq!(applied["crdt_op"]["Insert"]["symbol"], HELPER, "{applied}");

    // And what was saved is what a second server reads.
    let after = symbol(&server(&dir), HELPER).await;
    assert_ne!(after["hash"], before["hash"]);
    assert_eq!(after["source_range"], before["source_range"]);
    assert_eq!(after["signature"], before["signature"]);
    assert_eq!(after["kind"], before["kind"]);
}

#[tokio::test]
async fn a_name_two_symbols_answer_to_changes_neither() {
    let server = server(&workspace());
    for extra in ["speculative", "commit_staged", "rollback_staged"] {
        let mut change = json!({"symbol_path": "twin", "content": "fn twin() { 9 }"});
        change[extra] = json!(true);
        let answer = mutate(&server, change).await;
        assert_eq!(
            answer["candidates"].as_array().map(Vec::len),
            Some(2),
            "{extra}: {answer}"
        );
    }
    let change = json!({"symbol_path": "twin", "content": "fn twin() { 9 }"});
    let answer = mutate(&server, change).await;
    assert_eq!(answer["candidates"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn a_change_that_was_not_saved_is_not_applied() {
    let dir = workspace();
    let server = server(&dir);
    let stage =
        json!({"symbol_path": "helper", "content": "fn helper() { 1 }", "speculative": true});
    mutate(&server, stage).await;
    std::fs::write(index_of(&dir), "{ trunc").expect("damage it");

    let commit = json!({"symbol_path": "helper", "commit_staged": true});
    let other = json!({"symbol_path": "src/b.rs::twin", "content": "fn twin() { 9 }"});
    for change in [commit, other] {
        let answer = mutate(&server, change).await;
        assert!(answer["error"].is_string(), "{answer}");
        assert_ne!(answer["status"], "APPLIED");
        assert_ne!(answer["status"], "COMMITTED");
    }
}

/// The op log is what other agents replay. Once it holds a change there is
/// nothing left to roll back, and before that nothing has happened.
#[tokio::test]
async fn a_change_stays_staged_until_something_recorded_replaces_it() {
    let dir = workspace();
    let server = server(&dir);
    let stage =
        json!({"symbol_path": "helper", "content": "fn helper() { 1 }", "speculative": true});
    let commit = json!({"symbol_path": "helper", "commit_staged": true});
    let rollback = json!({"symbol_path": "helper", "rollback_staged": true});
    let log = dir.join(".axiom/crdt_ops.json");

    mutate(&server, stage.clone()).await;
    std::fs::write(&log, "[ { \"Insert").expect("damage it");
    assert!(mutate(&server, commit.clone()).await["error"].is_string());
    std::fs::remove_file(&log).expect("repair it");
    let committed = mutate(&server, commit).await;
    assert_eq!(committed["status"], "COMMITTED", "{committed}");

    // A source write settles it too: rolling back would put an index entry for
    // the old text over the new.
    mutate(&server, stage).await;
    let source = symbol(&server, "helper").await["source_text"].clone();
    let write = json!({
        "symbol_path": "helper", "write_source": true, "base_content": source,
        "content": "pub fn helper() -> u32 {\n    twin() + 1\n}"
    });
    assert_eq!(mutate(&server, write).await["status"], "WRITTEN");
    assert!(mutate(&server, rollback).await["error"].is_string());
}

/// `node_id` is optional, and every mutation that left it out was one node: the
/// second replaced the first in the tree every agent converges on.
#[tokio::test]
async fn two_symbols_changed_without_a_node_id_are_two_nodes() {
    let server = server(&workspace());
    let mut nodes = Vec::new();
    for name in [HELPER, "src/b.rs::twin"] {
        let change = json!({"symbol_path": name, "content": "fn changed() {}"});
        nodes.push(mutate(&server, change).await["active_ast_nodes"].clone());
    }
    assert_eq!(
        nodes[1].as_u64(),
        nodes[0].as_u64().map(|n| n + 1),
        "{nodes:?}"
    );
}
