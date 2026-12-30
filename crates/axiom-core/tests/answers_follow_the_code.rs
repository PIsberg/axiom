//! An answer is about the code as it is, not as it was when it was scanned.
//!
//! The index was a snapshot. An agent edits a file and asks who calls what it
//! just wrote, and it was answered from before the edit, without a word: a
//! function it had deleted was still there, the one it had added was not, and
//! every line number below the edit was wrong.

use axiom_ast::AstIndex;
use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const LIB: &str = "def target():\n    return 1\n\ndef below():\n    return target()\n";

struct Workspace(PathBuf);

impl Workspace {
    fn unscanned() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "axiom-follows-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".axiom")).unwrap();
        let ws = Self(dir);
        ws.write("lib.py", LIB);
        ws.write("test_lib.py", "def test_target():\n    target()\n");
        ws
    }

    fn new() -> Self {
        let ws = Self::unscanned();
        ws.scan();
        ws
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn index(&self) -> PathBuf {
        self.0.join(".axiom/index.json")
    }

    /// What `axiom scan` does, in another process as far as a server can tell.
    fn scan(&self) {
        let index = AstIndex::load_from_disk(&self.index()).unwrap_or_default();
        index.scan_directory(&self.0).expect("scan");
        index.save_to_disk(&self.index()).expect("save");
    }

    fn server(&self) -> AxiomMcpServer {
        AxiomMcpServer::with_index(Some(&self.index())).expect("server")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn request(server: &AxiomMcpServer, method: &str, params: Value) -> Value {
    let response = server
        .handle_request(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        })
        .await;
    match response.error {
        Some(error) => json!({ "error": error["message"] }),
        None => response.result.expect("result"),
    }
}

async fn call(server: &AxiomMcpServer, name: &str, arguments: Value) -> Value {
    let params = json!({"name": name, "arguments": arguments});
    let result = request(server, "tools/call", params).await;
    let text = result["content"][0]["text"].as_str().expect("text");
    serde_json::from_str(text).unwrap_or_else(|_| json!({ "error": text }))
}

async fn query(server: &AxiomMcpServer, symbol: &str) -> Value {
    call(server, "axiom_query_symbol", json!({"symbol_path": symbol})).await
}

async fn tests_of(server: &AxiomMcpServer, symbol: &str) -> Value {
    let args = json!({"symbol_path": symbol});
    call(server, "axiom_get_blast_radius", args).await["impacted_tests"].clone()
}

#[tokio::test]
async fn an_edit_is_in_the_next_answer() {
    let ws = Workspace::new();
    let server = ws.server();
    assert_eq!(query(&server, "below").await["source_range"], json!([4, 4]));
    let saved = std::fs::read(ws.index()).unwrap();

    // Renamed, moved, added, and a test that is new.
    ws.write(
        "lib.py",
        "import os\n\n\ndef renamed():\n    return 1\n\ndef below():\n    return renamed()\n",
    );
    ws.write("test_new.py", "def test_new():\n    renamed()\n");
    std::fs::remove_file(ws.0.join("test_lib.py")).unwrap();

    assert!(query(&server, "target").await.get("error").is_some());
    let renamed = query(&server, "renamed").await;
    assert_eq!(renamed["symbol_path"], "lib.py::renamed", "{renamed}");
    assert_eq!(query(&server, "below").await["source_range"], json!([7, 7]));
    assert_eq!(
        tests_of(&server, "renamed").await,
        json!(["test_new.py::test_new"])
    );
    let found = call(&server, "axiom_search_regex", json!({"query": "test_"})).await;
    assert!(found.to_string().contains("test_new.py"), "{found}");
    assert!(!found.to_string().contains("test_lib.py"), "{found}");
    let symbols = request(&server, "resources/read", json!({"uri": "axiom://symbols"})).await;
    assert!(symbols.to_string().contains("test_new"), "{symbols}");
    assert!(!symbols.to_string().contains("test_target"), "{symbols}");

    // Asking does not write: the index may be under version control.
    assert_eq!(saved, std::fs::read(ws.index()).unwrap());
}

/// A server is started with the editor, often before anybody has scanned.
#[tokio::test]
async fn a_scan_after_the_server_started_is_seen() {
    let ws = Workspace::unscanned();
    let server = ws.server();
    assert!(query(&server, "target").await.get("error").is_some());
    ws.scan();
    assert_eq!(query(&server, "target").await["kind"], "function");
}

#[tokio::test]
async fn an_index_repaired_while_the_server_runs_is_used() {
    let ws = Workspace::new();
    let server = ws.server();
    let good = std::fs::read(ws.index()).unwrap();
    std::fs::write(ws.index(), "{ \"nodes\": tru").unwrap();
    let refused = query(&server, "target").await;
    assert!(
        refused["error"].as_str().unwrap().contains("index.json"),
        "{refused}"
    );
    std::fs::write(ws.index(), good).unwrap();
    assert_eq!(query(&server, "target").await["kind"], "function");
}

/// What one agent records without writing the file reaches the others, holds
/// while other files change, and gives way when its own file does.
#[tokio::test]
async fn a_recorded_mutation_holds_until_its_file_changes() {
    let ws = Workspace::new();
    let (one, other) = (ws.server(), ws.server());
    let before = query(&other, "target").await["hash"].clone();
    let args = json!({"symbol_path": "target", "content": "def target():\n    return 9"});
    let applied = call(&one, "axiom_apply_mutation", args).await;
    assert_eq!(applied["status"], "APPLIED", "{applied}");
    let recorded = query(&one, "target").await["hash"].clone();
    assert_ne!(before, recorded);
    assert_eq!(query(&other, "target").await["hash"], recorded);

    ws.write("another.py", "def another(): pass\n");
    assert_eq!(query(&other, "another").await["kind"], "function");
    for server in [&one, &other, &ws.server()] {
        assert_eq!(query(server, "target").await["hash"], recorded);
    }
    ws.write("lib.py", &LIB.replace("return 1", "return 5"));
    for server in [&one, &other] {
        let now = query(server, "target").await["hash"].clone();
        assert!(now != recorded && now != before, "{now}");
    }
}

/// Undoing a staged change has to give back the code there is now.
#[tokio::test]
async fn a_staged_change_stays_staged_on_the_new_code() {
    let ws = Workspace::new();
    let server = ws.server();
    let mutate = |mut args: Value| {
        args["symbol_path"] = json!("target");
        call(&server, "axiom_apply_mutation", args)
    };
    let staged = mutate(json!({"content": "def target(): ...", "speculative": true})).await;
    assert_eq!(staged["status"], "STAGED", "{staged}");
    let overlay = query(&server, "target").await["hash"].clone();

    ws.write("lib.py", &LIB.replace("return 1", "return 5"));
    assert_eq!(query(&server, "target").await["hash"], overlay);
    let rolled = mutate(json!({"rollback_staged": true})).await;
    assert_eq!(rolled["status"], "ROLLED_BACK", "{rolled}");
    assert_eq!(
        query(&server, "target").await["hash"],
        query(&ws.server(), "target").await["hash"]
    );
}

/// An index its language's own compiler made cannot be made again by reading
/// lines, and an old one does not say what it was made from. Both still answer,
/// and say what is not known.
#[tokio::test]
async fn an_index_that_cannot_be_brought_up_to_date_says_so() {
    let ws = Workspace::new();
    let raw = std::fs::read_to_string(ws.index()).unwrap();
    let mut by_scip: Value = serde_json::from_str(&raw).unwrap();
    by_scip["sources"]["."]["scip"] = json!(true);
    let mut old: Value = serde_json::from_str(&raw).unwrap();
    old.as_object_mut().unwrap().remove("sources");

    std::fs::write(ws.index(), by_scip.to_string()).unwrap();
    let server = ws.server();
    assert!(query(&server, "target").await.get("index_stale").is_none());
    ws.write("lib.py", "def other(): pass\n");
    let answer = query(&server, "target").await;
    assert_eq!(answer["kind"], "function");
    assert_eq!(answer["index_stale"]["changed_files"], json!(["lib.py"]));
    let refused = query(&server, "other").await;
    assert!(refused["error"].is_string() && refused["index_stale"].is_object());
    let uri = json!({"uri": "axiom://symbols/target"});
    let read = request(&server, "resources/read", uri).await;
    assert!(read.to_string().contains("index_stale"), "{read}");
    let prompt = json!({"name": "axiom_review_patch", "arguments": {"symbol_path": "target"}});
    let prompt = request(&server, "prompts/get", prompt).await;
    assert!(prompt.to_string().contains("lib.py"), "{prompt}");

    std::fs::write(ws.index(), old.to_string()).unwrap();
    let answer = query(&ws.server(), "target").await;
    let reason = answer["index_stale"]["reason"].as_str().expect("a reason");
    assert!(reason.contains("axiom scan"), "{reason}");
}

/// An index from an axiom of last summer does not say which files it was made from. It was
/// answered from as it is, with the advice to run a command that no tool runs: in the
/// repository this was found in that was the code of four months ago.
#[tokio::test]
async fn an_index_that_does_not_say_what_it_was_made_from_is_made_again() {
    let ws = Workspace::new();
    std::fs::create_dir(ws.0.join(".git")).unwrap();
    let raw = std::fs::read_to_string(ws.index()).unwrap();
    let mut old: Value = serde_json::from_str(&raw).unwrap();
    old.as_object_mut().unwrap().remove("sources");
    // The oldest format has no files in it, so what is in none can be anything.
    let bare = old["nodes"].clone();

    for old in [&old, &bare] {
        ws.write("lib.py", LIB);
        std::fs::write(ws.index(), old.to_string()).unwrap();
        ws.write("lib.py", "def other():\n    return 1\n");
        let server = ws.server();
        let answer = query(&server, "other").await;
        assert_eq!(answer["symbol_path"], "lib.py::other", "{answer}");
        assert!(answer.get("index_stale").is_none(), "{answer}");
        let gone = query(&server, "below").await;
        assert!(gone["error"].is_string(), "{gone}");
        // A question is no reason to change the file.
        let saved = std::fs::read_to_string(ws.index()).unwrap();
        assert_eq!(saved, old.to_string());
        // And it follows the code from there on.
        ws.write("lib.py", "def third():\n    return 1\n");
        assert_eq!(query(&server, "third").await["kind"], "function");

        // The first change leaves one that says it, with nothing in it of what is gone.
        let change = json!({"node_id": "n", "symbol_path": "third", "content": "def third(): ..."});
        let changed = call(&server, "axiom_apply_mutation", change).await;
        assert_eq!(changed["status"], "APPLIED", "{changed}");
        let saved: Value =
            serde_json::from_slice(&std::fs::read(ws.index()).unwrap()).expect("json");
        assert!(saved["sources"]["."].is_object(), "{}", saved["sources"]);
        let mut symbols: Vec<&String> = saved["nodes"].as_object().unwrap().keys().collect();
        symbols.sort();
        assert_eq!(symbols, ["lib.py::third", "test_lib.py::test_target"]);
    }

    // A compiler's index is worth more than what a scan would put in its place.
    let mut by_scip = old.clone();
    by_scip["nodes"]["com.example.Gate#isOpen"] = by_scip["nodes"]["lib.py::target"].clone();
    std::fs::write(ws.index(), by_scip.to_string()).unwrap();
    let answer = query(&ws.server(), "com.example.Gate#isOpen").await;
    let reason = answer["index_stale"]["reason"].as_str().expect("a reason");
    assert!(reason.contains("axiom scan"), "{reason}");
}
