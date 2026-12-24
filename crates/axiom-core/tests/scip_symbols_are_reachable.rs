//! A symbol ingested from a SCIP index answers to the name the index gave it.
//!
//! `render_symbol` joins a type to its member with `#`, so a method is
//! `com.example.Foo#bar`, and a CAS reference joins a symbol to its hash with
//! the same character. Reading the first `#` as the start of a hash looked
//! `com.example.Foo` up instead and reported it missing or stale, so on the path
//! the README recommends for precise results no method could be queried by its
//! own key, nor by the `cas_ref` the server itself had just handed out.

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};

const METHOD: &str = "com.example.Foo#bar";

fn server() -> AxiomMcpServer {
    let server = AxiomMcpServer::with_index(None).expect("server");
    server
        .ast_index
        .index_node("com.example.Foo", "type", "class Foo", vec![]);
    server
        .ast_index
        .index_node(METHOD, "method", "int bar()", vec![]);
    server.ast_index.index_node(
        "com.example.FooTest#checksBar",
        "test",
        "void checksBar()",
        vec![METHOD.into()],
    );
    server
}

async fn request(server: &AxiomMcpServer, method: &str, params: Value) -> Result<Value, String> {
    let response = server
        .handle_request(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        })
        .await;
    if let Some(e) = response.error {
        return Err(e["message"].as_str().unwrap_or_default().to_string());
    }
    let result = response.result.expect("result");
    let text = result["content"][0]["text"]
        .as_str()
        .or(result["contents"][0]["text"].as_str())
        .expect("text");
    Ok(serde_json::from_str(text).expect("json"))
}

async fn tool(server: &AxiomMcpServer, name: &str, symbol: &str) -> Value {
    let params = json!({"name": name, "arguments": {"symbol_path": symbol}});
    request(server, "tools/call", params)
        .await
        .expect("a result")
}

async fn read(server: &AxiomMcpServer, uri: &str) -> Result<Value, String> {
    request(server, "resources/read", json!({ "uri": uri })).await
}

#[tokio::test]
async fn a_method_is_found_by_its_key_its_short_name_and_its_own_references() {
    let server = server();
    let found = tool(&server, "axiom_query_symbol", METHOD).await;
    assert_eq!(found["symbol_path"], METHOD, "{found}");

    for name in [
        "Foo#bar",
        "bar",
        found["cas_ref"].as_str().expect("cas_ref"),
    ] {
        let again = tool(&server, "axiom_query_symbol", name).await;
        assert_eq!(again["symbol_path"], METHOD, "{name}: {again}");
        let radius = tool(&server, "axiom_get_blast_radius", name).await;
        assert_eq!(
            radius["impacted_tests"],
            json!(["com.example.FooTest#checksBar"]),
            "{name}: {radius}"
        );
    }

    let uri = found["cas_uri"].as_str().expect("cas_uri");
    assert_eq!(read(&server, uri).await.expect("slice")["symbol"], METHOD);
    for uri in [
        format!("axiom://symbols/{METHOD}"),
        format!("axiom://slice/{METHOD}"),
        format!("axiom://blast-radius/{METHOD}"),
    ] {
        read(&server, &uri)
            .await
            .unwrap_or_else(|e| panic!("{uri}: {e}"));
    }
}

/// `Foo#nope` is either a stale reference to `Foo` or a member that does not
/// exist, and the text alone cannot say which, so the answer says both.
#[tokio::test]
async fn a_member_that_does_not_exist_is_not_only_called_stale() {
    let answer = tool(&server(), "axiom_query_symbol", "com.example.Foo#nope").await;
    let error = answer["error"].as_str().expect("an error");
    assert!(error.contains("hash mismatch"), "{error}");
    assert!(
        error.contains("no symbol is named \"com.example.Foo#nope\""),
        "{error}"
    );
}

/// A name that could mean several symbols is refused with the candidates, by
/// every surface that takes one.
#[tokio::test]
async fn an_ambiguous_name_is_answered_with_its_candidates_everywhere() {
    let server = server();
    server
        .ast_index
        .index_node("com.example.Baz#bar", "method", "int bar()", vec![]);

    for name in ["axiom_query_symbol", "axiom_get_blast_radius"] {
        let answer = tool(&server, name, "bar").await;
        assert_eq!(
            answer["candidates"],
            json!(["com.example.Baz#bar", METHOD]),
            "{name}: {answer}"
        );
    }
    for uri in ["symbols", "slice", "blast-radius"] {
        let error = read(&server, &format!("axiom://{uri}/bar"))
            .await
            .expect_err("two symbols answer to it");
        assert!(error.contains("com.example.Baz#bar"), "{uri}: {error}");
    }
}
