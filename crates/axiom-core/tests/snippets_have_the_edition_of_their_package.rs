//! A Rust snippet was compiled as edition 2024 whatever its package said (#145). Code that
//! is right in the package then came back as a compilation error, which tells an agent that
//! it wrote bad code.

use axiom_ast::AstIndex;
use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn package(root: &Path, name: &str, manifest: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src/deep")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "mod deep;\n").unwrap();
    let source = format!("pub fn in_{name}() {{}}\n");
    std::fs::write(dir.join("src/deep/mod.rs"), source).unwrap();
}

async fn evaluate(server: &AxiomMcpServer, symbol: &str, snippet: &str) -> Value {
    let response = server
        .handle_request(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({
                "name": "axiom_eval_patch",
                "arguments": { "symbol_path": symbol, "code_snippet": snippet }
            })),
        })
        .await;
    let result = response.result.expect("a result");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn a_snippet_is_compiled_as_the_package_of_its_symbol_is() {
    let root = std::env::temp_dir().join(format!("axiom-editions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".axiom")).unwrap();
    let workspace = Workspace(root.clone());
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"*\"]\n\n[workspace.package]\nedition = \"2021\"\n",
    )
    .unwrap();
    let named = |rest: &str| format!("[package]\nname = \"p\"\n{rest}\n[dependencies]\n");
    package(&root, "unsaid", &named(""));
    package(&root, "own", &named("edition = \"2018\" # for now\n"));
    package(&root, "shared", &named("edition.workspace = true\n"));
    package(&root, "table", &named("edition = { workspace = true }\n"));
    package(&root, "newest", &named("edition = \"2024\"\n"));
    std::fs::create_dir_all(root.join("loose")).unwrap();
    std::fs::write(root.join("loose/a.rs"), "pub fn in_none() {}\n").unwrap();

    let index = AstIndex::new();
    index.scan_directory(&root).unwrap();
    let saved = root.join(".axiom/index.json");
    index.save_to_disk(&saved).unwrap();
    let server = AxiomMcpServer::with_index(Some(&saved)).unwrap();

    // A name in 2015 and a keyword since, one in 2021 and a keyword since, and a trait that
    // everything has since 2021.
    let is_2015 = "let async = 1; assert_eq!(async, 1);";
    let before_2024 = "let gen = 1; assert_eq!(gen, 1);";
    let since_2021 = "let n: u8 = 7u16.try_into().unwrap(); assert_eq!(n, 7);";
    for (symbol, accepts) in [
        ("in_unsaid", [true, true, false]),
        ("in_own", [false, true, false]),
        ("in_shared", [false, true, true]),
        ("in_table", [false, true, true]),
        ("in_newest", [false, false, true]),
        // With no package to ask, the newest there is.
        ("in_none", [false, false, true]),
        ("anonymous", [false, false, true]),
    ] {
        for (snippet, accepted) in [is_2015, before_2024, since_2021].iter().zip(accepts) {
            let report = evaluate(&server, symbol, snippet).await;
            let expected = if accepted {
                "PASSED"
            } else {
                "COMPILATION_ERROR"
            };
            assert_eq!(report["status"], expected, "{symbol}: {snippet}\n{report}");
        }
    }
    // The report of an error says which edition it is one in.
    let report = evaluate(&server, "in_own", since_2021).await;
    let hint = report["failed_checks"][0]["hint"].as_str().unwrap();
    assert!(hint.contains("edition 2018"), "{hint}");
    drop(workspace);
}
