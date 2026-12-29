//! Turning the name a caller wrote into one symbol, for every surface.
//!
//! Tools, resources and prompts each carried their own copy of this, and the
//! copies disagreed about where a hash starts and about what to say when a name
//! is ambiguous. There is one now, and one set of refusals.

use crate::mcp::AxiomMcpServer;
use axiom_proto::{AstNode, CasSymbolRef};
use serde_json::{Value, json};

/// Why a name did not resolve. Each is a refusal: none of them picks.
#[derive(Debug)]
pub enum Unresolved {
    /// Nothing in the index answers to it.
    Unknown {
        name: String,
        /// Why there is nothing in the index at all, when there is not.
        nothing: Option<String>,
    },
    /// Several symbols do.
    Ambiguous {
        name: String,
        candidates: Vec<String>,
    },
    /// It reads as `symbol#hash` and the symbol's hash is a different one.
    Stale {
        name: String,
        symbol: String,
        expected: String,
        current: String,
    },
}

impl std::fmt::Display for Unresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unresolved::Unknown {
                name,
                nothing: Some(why),
            } => write!(f, "Symbol '{name}' not found in AST index. {why}"),
            Unresolved::Unknown { name, .. } => write!(
                f,
                "Symbol '{name}' not found in AST index. axiom_search_regex finds a part of a name."
            ),
            Unresolved::Ambiguous { name, candidates } => write!(
                f,
                "{name:?} is ambiguous: it matches {} symbols; name one of them: {:?}",
                candidates.len(),
                &candidates[..candidates.len().min(10)]
            ),
            // A member that does not exist reads the same as a hash that has
            // moved, so both are said.
            Unresolved::Stale {
                name,
                symbol,
                expected,
                current,
            } => write!(
                f,
                "CAS reference hash mismatch (stale pointer) for '{symbol}': expected {expected}, current is {current}. If {expected:?} was not meant as a hash, no symbol is named {name:?}."
            ),
        }
    }
}

impl Unresolved {
    /// The refusal as a tool answers it.
    pub fn answer(&self) -> Value {
        let mut answer = json!({ "error": self.to_string() });
        match self {
            Unresolved::Unknown { .. } => {}
            Unresolved::Ambiguous { candidates, .. } => {
                answer["candidates"] = json!(&candidates[..candidates.len().min(10)]);
            }
            Unresolved::Stale {
                symbol,
                expected,
                current,
                ..
            } => {
                answer["symbol"] = json!(symbol);
                answer["expected_hash"] = json!(expected);
                answer["current_hash"] = json!(current);
            }
        }
        answer
    }
}

impl AxiomMcpServer {
    /// The one symbol `name` means.
    ///
    /// `name` is a symbol path, a shorter name that ends one, or either of them
    /// with the symbol's hash after a `#` or an `@`. It is read as a name first,
    /// because a SCIP key has a `#` of its own: `com.example.Foo#bar` is a
    /// method and not a reference to `com.example.Foo`.
    pub fn resolve_symbol(&self, name: &str) -> Result<AstNode, Unresolved> {
        match self.named(name) {
            Err(Unresolved::Unknown { .. }) => {}
            answer => return answer,
        }
        let unknown = || Unresolved::Unknown {
            name: name.to_string(),
            nothing: self.nothing_to_go_by(),
        };
        let (symbol, expected) = CasSymbolRef::split(name).ok_or_else(unknown)?;
        match self.named(symbol) {
            Err(Unresolved::Unknown { .. }) => Err(unknown()),
            Ok(node) if node.hash != expected => Err(Unresolved::Stale {
                name: name.to_string(),
                symbol: symbol.to_string(),
                expected: expected.to_string(),
                current: node.hash,
            }),
            answer => answer,
        }
    }

    fn named(&self, name: &str) -> Result<AstNode, Unresolved> {
        if let Some(node) = self.ast_index.get_symbol(name) {
            return Ok(node);
        }
        let name = name.to_string();
        let candidates = self.ast_index.candidates_for(&name);
        if candidates.is_empty() {
            let nothing = None;
            return Err(Unresolved::Unknown { name, nothing });
        }
        Err(Unresolved::Ambiguous { name, candidates })
    }
}
