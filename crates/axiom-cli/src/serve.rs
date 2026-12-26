//! `axiom serve`: JSON-RPC over stdio.
//!
//! One thread reads and one request runs at a time, in the order they came,
//! because an agent that changes a symbol and then asks about it means the
//! symbol as changed. A ping is the exception. It asks whether anybody is there,
//! and a client that gets no answer while a test suite runs closes the session.
//! So is a cancellation, which is about a request that runs or waits.

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::{JsonRpcRequest, JsonRpcResponse};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// The requests that somebody still waits for, by their ids.
#[derive(Default)]
struct Wanted {
    waiting: Vec<Value>,
    running: Option<Value>,
}

impl Wanted {
    /// Whether this one, whose turn it is, is to run. One with no id cannot be cancelled.
    fn begin(&mut self, id: Option<&Value>) -> bool {
        axiom_vmm::native::cancel_commands(false);
        let Some(id) = id else { return true };
        let Some(at) = self.waiting.iter().position(|waits| waits == id) else {
            return false;
        };
        self.running = Some(self.waiting.remove(at));
        true
    }

    /// Whether the one that ran is to be answered.
    fn end(&mut self) -> bool {
        self.running.take().is_some()
    }

    /// The commands of the one that runs are ended, and one that waits never begins. One
    /// that has been answered, or that never was, is no concern of what runs now.
    fn cancel(&mut self, id: &Value) {
        if self.running.as_ref() == Some(id) {
            self.running = None;
            axiom_vmm::native::cancel_commands(true);
        }
        self.waiting.retain(|waits| waits != id);
    }
}

/// Answer what arrives on stdin until it closes, and what arrived before that.
pub async fn run(server: Arc<AxiomMcpServer>) -> anyhow::Result<()> {
    let (queue, mut requests) = unbounded_channel::<JsonRpcRequest>();
    let wanted = Arc::new(Mutex::new(Wanted::default()));
    let reader = std::thread::spawn({
        let wanted = wanted.clone();
        move || read(&queue, &wanted)
    });

    while let Some(request) = requests.recv().await {
        if !wanted.lock().unwrap().begin(request.id.as_ref()) {
            continue;
        }
        // A message with no id is a notification, and a notification draws no
        // reply. Answering `notifications/initialized` is a protocol violation
        // that a strict client rejects.
        let id = request.id.clone();
        let server = server.clone();
        let response = answered(
            id.clone(),
            async move { server.handle_request(request).await },
        );
        let response = response.await;
        if wanted.lock().unwrap().end() {
            send(&response)?;
        }
    }
    reader.join().expect("the reader does not panic")?;
    Ok(())
}

fn read(queue: &UnboundedSender<JsonRpcRequest>, wanted: &Mutex<Wanted>) -> io::Result<()> {
    for line in io::stdin().lock().split(b'\n') {
        let line = line?;
        if line.trim_ascii().is_empty() {
            continue;
        }
        // Whoever sent this waits for an answer, so it gets one, with its id if
        // that much can be read.
        let message: Value = match serde_json::from_slice(&line) {
            Ok(message) => message,
            Err(e) => {
                send(&refused(Value::Null, -32700, &format!("parse error: {e}")))?;
                continue;
            }
        };
        let id = message.get("id").cloned().unwrap_or_default();
        match serde_json::from_value::<JsonRpcRequest>(message) {
            Ok(request) if request.method == "ping" && request.id.is_some() => {
                send(&AxiomMcpServer::pong(id))?;
            }
            Ok(request) if request.method == "notifications/cancelled" => {
                let params = request.params.unwrap_or_default();
                if let Some(id) = params.get("requestId") {
                    wanted.lock().unwrap().cancel(id);
                }
            }
            Ok(request) => {
                wanted.lock().unwrap().waiting.extend(request.id.clone());
                if queue.send(request).is_err() {
                    break;
                }
            }
            Err(e) => send(&refused(id, -32600, &format!("invalid request: {e}")))?,
        }
    }
    Ok(())
}

/// What a request is answered with, which is an error when handling it panics.
/// The panic used to end the process, and with it every later request.
async fn answered(
    id: Option<Value>,
    handling: impl Future<Output = JsonRpcResponse> + Send + 'static,
) -> JsonRpcResponse {
    match tokio::spawn(handling).await {
        Ok(response) => response,
        Err(e) => refused(
            id.unwrap_or_default(),
            -32603,
            &format!(
                "axiom failed on this request, and nothing it says about it can be relied on: {e}"
            ),
        ),
    }
}

fn refused(id: Value, code: i32, message: &str) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_string(),
        id,
        result: None,
        error: Some(json!({ "code": code, "message": message })),
    }
}

/// One line, whole, whichever thread it comes from.
fn send(response: &JsonRpcResponse) -> io::Result<()> {
    let mut line = serde_json::to_vec(response)?;
    line.push(b'\n');
    let mut out = io::stdout().lock();
    out.write_all(&line)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_that_panics_is_answered_and_the_next_one_too() {
        let failed = answered(Some(json!(1)), async { panic!("out of cheese") }).await;
        let failed = serde_json::to_value(failed).expect("a response");
        assert_eq!(failed["id"], 1);
        assert_eq!(failed["error"]["code"], -32603);
        let message = failed["error"]["message"].as_str().expect("a message");
        assert!(message.contains("out of cheese"), "{message}");

        let next = answered(Some(json!(2)), async { AxiomMcpServer::pong(json!(2)) }).await;
        assert!(next.error.is_none());
    }
}
