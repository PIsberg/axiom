//! Writing one symbol into its source file, beside everybody else who does.
//!
//! The caller says what it read and what it wants. The symbol is found again in
//! the file as it reads now, and what changed there since is kept: merged with
//! the caller's change where the two touch different lines, and handed back with
//! the file untouched where they touch the same ones. Writing the caller's text
//! as sent would discard what another agent wrote in between, silently, which is
//! the one outcome this exists to prevent.
//!
//! Writes are serialised through one lock per workspace, held from the read
//! through the op-log append, so a second writer always reads the first one's
//! result and the op log orders the writes as the file did.

use crate::mcp::{AxiomMcpServer, SourceWrite, append_crdt_op, append_record, optional_flag};
use crate::names::apart;
use axiom_ast::{Edited, SourceExtent};
use axiom_proto::AstNode;
use serde_json::{Value, json};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// What to do with a symbol's lines.
pub(crate) enum SourceEdit {
    Replace {
        base: String,
        content: String,
        with_attributes: bool,
    },
    InsertAfter {
        content: String,
    },
    Delete {
        base: String,
    },
}

impl SourceEdit {
    /// The values of `edit`, the first being the default.
    pub(crate) const KINDS: [&str; 3] = ["replace", "insert_after", "delete"];

    pub(crate) fn from_args(args: &Value) -> Result<Self, String> {
        let kind = match args.get("edit") {
            None | Some(Value::Null) => Self::KINDS[0],
            Some(kind) => kind.as_str().unwrap_or_default(),
        };
        let with_attributes = optional_flag(args, "with_attributes", false)?;
        let text = |name: &str| {
            let text = args.get(name)?.as_str()?;
            Some(
                text.replace("\r\n", "\n")
                    .trim_end_matches('\n')
                    .to_string(),
            )
        };
        let content = text("content");
        let base = text("base_content");
        if content.as_ref().is_some_and(|c| c.trim().is_empty()) {
            return Err(
                "content is empty. To take the symbol out of its file, set edit to delete".into(),
            );
        }
        match (kind, base, content) {
            ("replace", _, None) => {
                Err("content is required with write_source: it is the symbol's new text".into())
            }
            ("replace", None, _) => Err("base_content is required with write_source: it is the symbol's text as you read it, the source_text axiom_query_symbol returns. Without it, a change another agent made since cannot be told apart from one you are making, and writing over it would lose it.".into()),
            ("replace", Some(base), Some(content)) => Ok(Self::Replace {
                base,
                content,
                with_attributes,
            }),
            ("insert_after", None, Some(content)) => Ok(Self::InsertAfter { content }),
            ("insert_after", _, _) => Err("insert_after takes content, the text to add below symbol_path, and no base_content, since symbol_path itself stays as it is".into()),
            ("delete", Some(base), None) => Ok(Self::Delete { base }),
            ("delete", _, _) => Err("delete takes base_content, the symbol as axiom_query_symbol returns it with with_attributes set, so that nothing is deleted that you have not read, and no content".into()),
            _ => Err(format!("edit must be one of {}", Self::KINDS.join(", "))),
        }
    }
}

/// The lines to replace, and with what.
struct Plan {
    lines: Range<usize>,
    new: String,
    /// Whether `new` holds changes made since the caller read the symbol.
    merged: bool,
}

enum Refusal {
    /// The symbol changed since the caller read it, on the lines this changes.
    Conflict {
        current: String,
        preview: Option<String>,
    },
    /// The two changes are on different lines and do not fit together, by the names in them.
    Apart {
        current: String,
        why: String,
    },
    Impossible(String),
}

fn plan(edit: &SourceEdit, lines: &[&str], at: SourceExtent, file: &str) -> Result<Plan, Refusal> {
    let blank = |line: &&&str| line.trim().is_empty();
    let below = lines[at.end..].iter().take_while(blank).count();
    let next = lines.get(at.end + below);
    match edit {
        SourceEdit::Replace {
            base,
            content,
            with_attributes,
        } => {
            let from = if *with_attributes {
                at.leading
            } else {
                at.start
            };
            let current = lines[from..at.end].join("\n");
            let (new, conflicts) = axiom_crdt::merge_statements_3way(base, &current, content);
            if conflicts {
                return Err(Refusal::Conflict {
                    current,
                    preview: Some(new),
                });
            }
            let merged = *base != current;
            let ext = file.rsplit_once('.').map_or("", |(_, ext)| ext);
            if merged && let Some(why) = apart([base, &current, content, &new], ext) {
                return Err(Refusal::Apart { current, why });
            }
            Ok(Plan {
                lines: from..at.end,
                new,
                merged,
            })
        }
        SourceEdit::InsertAfter { content } => {
            // As far from the symbol as what follows it was, or one line when it
            // was the last in its block.
            let last = next.is_none_or(|n| closes(n) || indent(n) < indent(lines[at.start]));
            let gap = if last { 1 } else { below };
            Ok(Plan {
                lines: at.end..at.end,
                new: "\n".repeat(gap) + content.trim_start_matches('\n'),
                merged: false,
            })
        }
        SourceEdit::Delete { base } => {
            // With its attributes and doc comment. Left behind, they would be
            // those of whatever comes next.
            let current = lines[at.leading..at.end].join("\n");
            if *base != current {
                return Err(Refusal::Conflict {
                    current,
                    preview: None,
                });
            }
            let above = lines[..at.leading].iter().rev().take_while(blank).count();
            let before = lines[..at.leading - above].last();
            let only_one = || {
                let is_code = |line: &&&str| !blank(line) && !line.trim_start().starts_with('#');
                let opens = lines[..at.leading].iter().rev().find(is_code);
                opens.is_some_and(|line| line.trim_end().ends_with(':'))
                    && next.is_none_or(|n| indent(n) < indent(lines[at.start]))
            };
            if file.ends_with(".py") && only_one() {
                return Err(Refusal::Impossible(format!(
                    "it is all there is in its block, and Python needs something in it. {file} was not written. Replace the symbol around it instead"
                )));
            }
            let at_an_edge = before
                .is_none_or(|line| line.trim_end().ends_with(['{', '(', '[', ':']))
                || next.is_none_or(|n| closes(n));
            let gap = if at_an_edge { 0 } else { above.max(below) };
            Ok(Plan {
                lines: at.leading - above..at.end + below,
                new: "\n".repeat(gap),
                merged: false,
            })
        }
    }
}

fn closes(line: &str) -> bool {
    line.trim_start().starts_with(['}', ')', ']'])
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

impl AxiomMcpServer {
    /// Change `symbol` in its file, or say why not and leave the file alone.
    pub(crate) fn write_source(
        &self,
        symbol: &str,
        edit: &SourceEdit,
        node_id: Option<&str>,
        agent: &str,
    ) -> Value {
        self.try_write_source(symbol, edit, node_id, agent)
            .unwrap_or_else(|why| json!({ "error": why }))
    }

    fn try_write_source(
        &self,
        symbol: &str,
        edit: &SourceEdit,
        node_id: Option<&str>,
        agent: &str,
    ) -> Result<Value, String> {
        if let Err(refused) = self.resolve_symbol(symbol) {
            return Ok(refused.answer());
        }
        let lock = axiom_ast::IndexLock::acquire(&self.axiom_dir().join("source_writes"))
            .map_err(|e| format!("could not lock the workspace for a source write: {e}"))?;
        // Whoever had the lock before this one wrote something, and it is not in what this
        // request has read. The symbol may be another one now, or the only call of it new.
        if self.is_behind_the_log() {
            self.catch_up()?;
        }
        let node = match self.resolve_symbol(symbol) {
            Ok(node) => node,
            Err(refused) => return Ok(refused.answer()),
        };
        let canonical = node.symbol_path.as_str();
        let file = self.ast_index.file_of_symbol(canonical).ok_or_else(|| {
            format!("{canonical} was not indexed from a file, so there is nothing to write")
        })?;

        let raw =
            std::fs::read_to_string(&file).map_err(|e| format!("could not read {file}: {e}"))?;
        // A file is written back with the line endings it had. One that mixes
        // them cannot be, without rewriting lines nobody touched.
        let crlf = raw.contains("\r\n");
        let text = raw.replace("\r\n", "\n");
        if crlf && raw.matches("\r\n").count() != raw.matches('\n').count() {
            return Err(format!(
                "{file} mixes CRLF and LF line endings; writing it would change lines outside {canonical}"
            ));
        }

        let at = self.ast_index.source_extent(canonical, &text)?;
        let lines: Vec<&str> = text.lines().collect();
        let plan = match plan(edit, &lines, at, &file) {
            Ok(plan) => plan,
            Err(Refusal::Impossible(why)) => return Err(format!("{canonical}: {why}")),
            Err(Refusal::Apart { current, why }) => {
                let mut answer = json!({
                    "status": "CONFLICT",
                    "symbol_path": canonical,
                    "file": file,
                    "current_content": current,
                    "error": format!("CONFLICT: {canonical} changed since you read it. The changes are on different lines and do not fit together: {why}. {file} was not written."),
                    "how_to_resolve": "Make your change to current_content and send it again with base_content set to current_content.",
                });
                self.log_source_write(&mut answer, canonical, agent, "conflict");
                return Ok(answer);
            }
            Err(Refusal::Conflict { current, preview }) => {
                let mut answer = json!({
                    "status": "CONFLICT",
                    "symbol_path": canonical,
                    "file": file,
                    "current_content": current,
                });
                match preview {
                    Some(preview) => {
                        answer["error"] = json!(format!(
                            "CONFLICT: {canonical} changed since you read it, on the lines you are changing. {file} was not written."
                        ));
                        answer["conflict_preview"] = json!(preview);
                        answer["how_to_resolve"] = json!(
                            "In conflict_preview, LOCAL is the file as it reads now and REMOTE is your content. Make your change to current_content and send it again with base_content set to current_content."
                        );
                    }
                    None => {
                        answer["error"] = json!(format!(
                            "CONFLICT: what would be deleted is not what base_content says. {canonical} changed since you read it, or has attributes or a doc comment, which go with it. {file} was not written."
                        ));
                        answer["how_to_resolve"] = json!(
                            "If current_content is what should go, send the deletion again with it as base_content."
                        );
                    }
                }
                self.log_source_write(&mut answer, canonical, agent, "conflict");
                return Ok(answer);
            }
        };
        let edited =
            self.ast_index
                .replace_lines(canonical, &text, plan.lines.clone(), &plan.new)?;

        // What the op log and the answer are about: the symbol that was added,
        // or the one that was there.
        let (subject, kind) = match edit {
            SourceEdit::InsertAfter { .. } => {
                let added = edited.declares.first().ok_or_else(|| {
                    format!(
                        "content declares no symbol axiom can find again. {file} was not written"
                    )
                })?;
                (added.symbol_path.as_str(), added.kind.as_str())
            }
            _ => (canonical, node.kind.as_str()),
        };
        let new = plan.new.trim_start_matches('\n');

        // Before the write, because a log that cannot be read is a reason not to.
        self.replay_op_log()
            .map_err(|e| format!("{file} was not written: {e}"))?;
        if edited.text != text {
            let written = if crlf {
                edited.text.replace('\n', "\r\n")
            } else {
                edited.text.clone()
            };
            axiom_ast::write_atomically(Path::new(&file), written.as_bytes())
                .map_err(|e| format!("could not write {file}: {e}"))?;
        }

        let deleted = matches!(edit, SourceEdit::Delete { .. });
        let status = if deleted { "DELETED" } else { "WRITTEN" };
        let node_id = node_id.unwrap_or(subject);
        let op = if deleted {
            self.tree_crdt.delete_node(node_id)
        } else {
            self.tree_crdt
                .insert_node("root", node_id, subject, kind, new)
        };
        if let Err(e) = append_crdt_op(&self.op_log_path(), &op) {
            return Ok(json!({
                "error": format!("{file} was written, but the mutation could not be recorded in the op log: {e}"),
                "status": status,
                "file": file
            }));
        }

        let mut answer = json!({
            "status": status,
            "symbol_path": subject,
            "file": file,
            "crdt_op": op,
            "new_merkle_root": self.tree_crdt.compute_tree_merkle_root()
        });
        if !deleted {
            let end = plan.lines.start + plan.new.lines().count();
            answer["lines"] = json!([end + 1 - new.lines().count(), end]);
        }
        if let SourceEdit::Replace { .. } = edit {
            answer["merged_with_changes_since_read"] = json!(plan.merged);
            if plan.merged {
                answer["merged_content"] = json!(plan.new);
            }
            self.index_written(&mut answer, &node, &edited);
        }
        if !matches!(edit, SourceEdit::InsertAfter { .. }) {
            // What was staged on the symbol was staged on text that is gone.
            self.staged_mutations.write().unwrap().remove(canonical);
        }
        let outcome = if plan.merged { "merged" } else { "written" };
        self.log_source_write(&mut answer, subject, agent, outcome);
        drop(lock);
        if let Some(key) = self.ast_index.file_of_key(canonical)
            && let Some(used) = self.note_written(&key, [&text, &edited.text], &edited, agent)
        {
            answer["used_elsewhere"] = used;
        }
        Ok(answer)
    }

    /// Bring the one symbol that was written up to date. The rest of the file,
    /// and a symbol that was added, renamed or deleted, are read from it before
    /// the next answer.
    fn index_written(&self, answer: &mut Value, node: &AstNode, edited: &Edited) {
        let symbol = &node.symbol_path;
        let Ok(at) = self.ast_index.source_extent(symbol, &edited.text) else {
            let names: Vec<&String> = edited.declares.iter().map(|n| &n.symbol_path).collect();
            answer["now_declares"] = json!(names);
            return;
        };
        let lines: Vec<&str> = edited.text.lines().collect();
        self.ast_index.index_node_at(
            symbol,
            &node.kind,
            lines[at.start].trim(),
            &lines[at.start..at.end].join("\n"),
            node.dependencies.clone(),
            Some((at.start, at.start)),
        );
        if let Err(e) = self.ast_index.persist_symbol(&self.index_path(), symbol) {
            answer["index_not_saved"] = json!(e.to_string());
        }
    }

    /// Where every source write and every refusal is recorded, one JSON line
    /// each, for `axiom dashboard` to show where agents collided.
    pub fn source_writes_path(&self) -> PathBuf {
        self.axiom_dir().join("source_writes.jsonl")
    }

    /// Record how a write ended. Called under the source lock, so the log's
    /// order is the order the writes happened in.
    ///
    /// A refused write leaves no trace in the file, the index or the op log, so
    /// without this a conflict is known to the one agent that received it and
    /// to nobody else. The write has already happened or been refused by the
    /// time this runs, so a failure to log is reported beside the answer
    /// rather than turned into one.
    fn log_source_write(&self, answer: &mut Value, symbol: &str, agent: &str, outcome: &str) {
        let record = SourceWrite {
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            agent: agent.to_string(),
            symbol: symbol.to_string(),
            outcome: outcome.to_string(),
        };
        if let Err(e) = append_record(&self.source_writes_path(), &record) {
            answer["write_not_logged"] = json!(e.to_string());
        }
    }
}
