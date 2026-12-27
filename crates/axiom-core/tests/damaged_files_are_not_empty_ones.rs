//! A file that is there and cannot be read is not an empty one.
//!
//! Each case here was found on 2026-12-24 by damaging one file under `.axiom`
//! and driving the shipped binary. All of them came back as success: a corrupt
//! index was served as "0 symbols" and then overwritten by the next mutation, a
//! torn ledger line swallowed the record appended after it, and a corrupt
//! ledger was attested over as though nothing had ever been recorded.

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::{JsonRpcRequest, append_crdt_op, load_attestations_from, load_crdt_ops};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A workspace with one Rust file, scanned.
fn workspace() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "axiom_damaged_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("workspace");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .expect("source");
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

/// Attest a change to `helper` against a check reported a moment before.
async fn attest(server: &AxiomMcpServer, extra: Value) -> Value {
    let verification = json!({"task_id": "t", "passed": true, "command": "cargo test"});
    call(server, "axiom_record_verification", verification).await;
    let mut arguments = json!({
        "prompt": "change it", "symbol_path": "helper", "ctop_task_id": "t"
    });
    for (key, value) in extra.as_object().into_iter().flatten() {
        arguments[key] = value.clone();
    }
    call(server, "axiom_attest_commit", arguments).await
}

fn error_of(answer: &Value) -> &str {
    answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a refusal: {answer}"))
}

#[tokio::test]
async fn an_index_that_does_not_parse_is_refused_and_left_alone() {
    let dir = workspace();
    let damaged = "{ \"format_version\": 2, \"nodes\": { trunc";
    std::fs::write(index_of(&dir), damaged).expect("damage it");
    let server = server(&dir);

    for (tool, arguments) in [
        ("axiom_query_symbol", json!({"symbol_path": "helper"})),
        ("axiom_get_blast_radius", json!({"symbol_path": "helper"})),
        ("axiom_search_regex", json!({"query": "helper"})),
        (
            "axiom_apply_mutation",
            json!({"symbol_path": "helper", "content": "fn helper() {}"}),
        ),
    ] {
        let answer = call(&server, tool, arguments).await;
        let error = error_of(&answer);
        assert!(
            error.contains("index.json") && error.contains("axiom scan"),
            "{tool}: {error}"
        );
    }
    for uri in ["axiom://symbols", "axiom://symbols/helper"] {
        let response = server
            .handle_request(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "resources/read".into(),
                params: Some(json!({ "uri": uri })),
            })
            .await;
        assert!(response.error.is_some(), "{uri} answered from no index");
    }

    assert_eq!(
        std::fs::read_to_string(index_of(&dir)).expect("still there"),
        damaged,
        "a mutation replaced the index it could not read"
    );
}

/// A process killed part-way through an append leaves half a line. The next
/// record has to start a line of its own, or it becomes the end of that one and
/// both are lost, after its seal has already been handed out.
#[tokio::test]
async fn a_record_after_a_torn_line_is_still_a_record() {
    let dir = workspace();
    let server = server(&dir);
    attest(&server, json!({})).await;
    let ledger = dir.join(".axiom/attestations.json");
    let whole = std::fs::read_to_string(&ledger).expect("ledger");
    std::fs::write(&ledger, format!("{whole}{{\"agent_identity\": \"to")).expect("tear it");

    let answer = attest(&server, json!({})).await;
    let seal = answer["seal"].as_str().expect("a sealed record");

    let records = load_attestations_from(&ledger).expect("readable");
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].seal, seal);
    assert!(axiom_proto::verify_chain(&records).is_ok());
}

#[tokio::test]
async fn a_ledger_that_cannot_be_read_is_not_attested_over() {
    let dir = workspace();
    let ledger = dir.join(".axiom/attestations.json");
    std::fs::write(&ledger, "[ { \"seal\": \"tru").expect("damage it");

    let answer = attest(&server(&dir), json!({})).await;

    assert!(
        error_of(&answer).contains("attestations.json"),
        "the refusal names the file: {answer}"
    );
    assert_eq!(
        std::fs::read_to_string(&ledger).expect("still there"),
        "[ { \"seal\": \"tru"
    );
}

/// There used to be a second log, `crdt_ops.bin`, preferred when both existed
/// and written after this one with its errors dropped. Whenever it fell behind,
/// a server started from it was missing operations other agents had recorded.
#[test]
fn the_op_log_is_the_one_every_agent_appends_to() {
    let dir = workspace();
    let log = dir.join(".axiom/crdt_ops.json");
    let tree = axiom_core::mcp::axiom_crdt::TreeCrdt::new(1);
    let record = |name: &str| {
        let op = tree.insert_node("root", name, name, "function", "fn x() {}");
        append_crdt_op(&log, &op).expect("append");
    };
    record("first");
    let behind = std::fs::read(log.with_extension("bin")).unwrap_or_else(|_| b"stale".to_vec());
    record("second");
    std::fs::write(log.with_extension("bin"), behind).expect("a log left behind");

    assert_eq!(load_crdt_ops(&log).expect("readable").len(), 2);
}

#[tokio::test]
async fn an_op_log_that_cannot_be_read_is_refused() {
    let dir = workspace();
    std::fs::write(dir.join(".axiom/crdt_ops.json"), "[ { \"InsertNode").expect("damage it");
    let answer = attest(&server(&dir), json!({})).await;
    assert!(error_of(&answer).contains("crdt_ops.json"), "{answer}");
}

/// Patch memory is shared as well: two servers each wrote the whole file from
/// their own view, so the second erased what the first had recorded, and a
/// file neither could read was replaced without a word.
#[tokio::test]
async fn patch_memory_keeps_what_other_servers_recorded() {
    let dir = workspace();
    let (one, two) = (server(&dir), server(&dir));
    for (server, signature) in [(&one, "E0308"), (&two, "E0425")] {
        attest(
            server,
            json!({"error_signature": signature, "patch_content": "fn helper() {}"}),
        )
        .await;
    }
    let path = dir.join(".axiom/fix_cache.json");
    let stored = std::fs::read_to_string(&path).expect("fix cache");
    assert!(
        stored.contains("E0308") && stored.contains("E0425"),
        "{stored}"
    );

    std::fs::write(&path, "{ trunc").expect("damage it");
    let answer = attest(&one, json!({"error_signature": "E0599"})).await;
    assert!(answer["seal"].is_string(), "the record stands: {answer}");
    assert!(
        answer["fix_not_recorded"]
            .as_str()
            .is_some_and(|why| why.contains("fix_cache.json")),
        "{answer}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("file"), "{ trunc");
}

/// The first record can arrive while somebody reads. The log was looked for once and read
/// once more, so one that was missing the first time and there the second had "no records"
/// in it, and an agent was told to move the others' work aside.
#[test]
fn a_log_that_was_not_there_yet_is_not_a_damaged_one() {
    let dir = workspace().join("logs");
    std::fs::create_dir_all(&dir).expect("directory");
    let tree = axiom_core::mcp::axiom_crdt::TreeCrdt::new(1);
    let op = tree.insert_node("root", "helper", "helper", "function", "fn x() {}");
    for round in 0..300 {
        let log = dir.join(format!("{round}.json"));
        let read = std::thread::scope(|threads| {
            let reader = threads.spawn(|| {
                loop {
                    match load_crdt_ops(&log) {
                        Ok(ops) if ops.is_empty() => {}
                        read => return read.map(|ops| ops.len()).map_err(|e| e.to_string()),
                    }
                }
            });
            append_crdt_op(&log, &op).expect("append");
            reader.join().expect("reader")
        });
        assert_eq!(read, Ok(1), "round {round}");
    }
}
