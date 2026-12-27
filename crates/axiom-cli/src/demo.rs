//! `axiom demo`: the loop an agent goes through, on two functions and two tests that are
//! made up for it, in a workspace that is made for it and removed.
//!
//! What it says it measured, it measured. It once closed with a table of "5,000 tests",
//! "99.98% pruned" and a speedup over ten minutes that nobody had timed.

use axiom_core::{AxiomMcpServer, mcp::JsonRpcRequest};
use serde_json::{Value, json};
use std::time::Instant;

const SYMBOL: &str = "auth::service::validate_token";
/// A snippet is compiled with nothing it did not bring.
const SOURCE: &str = "fn validate_token(token: &str) -> bool { token.len() > 10 }";

pub async fn run() -> anyhow::Result<()> {
    // Not where it was started: an attestation of a fixture would stay in the ledger there.
    let workspace = axiom_vmm::native::temp_work_dir("demo")?;
    let index = workspace.path().join(".axiom").join("index.json");
    let server = AxiomMcpServer::with_index(Some(&index))?;
    server.seed_demo_workspace();
    let began = Instant::now();

    println!("AXIOM: one change to {SYMBOL}, as an agent makes it");
    println!("The workspace is made up for this and has 2 functions and 2 tests.\n");

    println!("[1/5] Query the symbol");
    let (node, query_ms) = call(
        &server,
        "axiom_query_symbol",
        json!({ "symbol_path": SYMBOL }),
    )
    .await;
    println!("      {}", node["signature"].as_str().unwrap_or(SOURCE));

    println!("[2/5] Ask which tests reach it");
    let arguments = json!({ "symbol_path": SYMBOL, "max_depth": 5 });
    let (radius, radius_ms) = call(&server, "axiom_get_blast_radius", arguments).await;
    // Zeros would read as "nothing is affected" when the truth is that the query failed.
    if let Some(error) = radius["error"].as_str() {
        anyhow::bail!("the demo could not compute a blast radius: {error}");
    }
    let targeted = radius["impacted_tests"].as_array().map_or(0, Vec::len);
    let reached = format!("{targeted} of {} tests", radius["total_tests_in_repo"]);
    println!("      {reached}");

    println!("[3/5] Try a change that is wrong: an empty token is valid");
    let wrong = format!("{SOURCE}\nassert!(validate_token(\"\"));");
    let (wrong, wrong_ms) = evaluate(&server, &wrong).await;
    println!("      {}", outcome(&wrong));

    println!("[4/5] Try it corrected");
    let right = format!("{SOURCE}\nassert!(validate_token(\"secret_bearer_token_998\"));");
    let (right, right_ms) = evaluate(&server, &right).await;
    println!("      {}", outcome(&right));

    println!("[5/5] Record the check that passed");
    let arguments = json!({
        "prompt": "Fix token validation threshold invariant",
        "symbol_path": SYMBOL,
        "ctop_task_id": right["task_id"].as_str().unwrap_or_default(),
    });
    let (record, record_ms) = call(&server, "axiom_attest_commit", arguments).await;
    let recorded = match (record["error"].as_str(), record["signature"].as_str()) {
        (Some(refused), _) => format!("refused: {refused}"),
        (None, Some(signature)) if !signature.is_empty() => "sealed and signed".to_string(),
        _ => "sealed, and not signed, since no signing key is configured".to_string(),
    };
    println!("      {recorded}");
    let whole_ms = began.elapsed().as_secs_f64() * 1000.0;

    println!("\nMeasured in this run:");
    println!("  symbol query       {query_ms:>9.2} ms");
    println!("  blast radius       {radius_ms:>9.2} ms   {reached}");
    println!(
        "  first evaluation   {wrong_ms:>9.2} ms   {}",
        status(&wrong)
    );
    println!(
        "  second evaluation  {right_ms:>9.2} ms   {}",
        status(&right)
    );
    println!("  record             {record_ms:>9.2} ms");
    println!("  the five steps     {whole_ms:>9.2} ms");
    println!("\nAn evaluation compiles and runs the snippet, so it is mostly rustc.");
    Ok(())
}

async fn evaluate(server: &AxiomMcpServer, snippet: &str) -> (Value, f64) {
    let arguments = json!({ "symbol_path": SYMBOL, "code_snippet": snippet });
    call(server, "axiom_eval_patch", arguments).await
}

/// What a tool answers, and after how many milliseconds.
async fn call(server: &AxiomMcpServer, tool: &str, arguments: Value) -> (Value, f64) {
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "tools/call".into(),
        params: Some(json!({ "name": tool, "arguments": arguments })),
    };
    let began = Instant::now();
    let response = server.handle_request(request).await;
    let took = began.elapsed().as_secs_f64() * 1000.0;
    (crate::tool_payload(&response), took)
}

/// What an evaluation came to, read from its reply.
///
/// The demo once printed a fixed `FAILED` and a fixed `PASSED`. On a machine with no rustc
/// both evaluations come back `EVALUATOR_UNAVAILABLE`, and it announced a correction that
/// never happened.
fn status(report: &Value) -> &str {
    report["status"].as_str().unwrap_or("UNKNOWN")
}

fn outcome(report: &Value) -> String {
    let hint = report["failed_checks"][0]["hint"].as_str();
    match hint {
        Some(hint) => format!("{}: {hint}", status(report)),
        None => status(report).to_string(),
    }
}
