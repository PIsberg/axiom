//! Keeping what the server answers from in step with the code.
//!
//! People and agents edit the files the index was made from, other servers write
//! to the index, and a scan can happen at any time. So before each request the
//! server looks whether either has changed, and catches up in memory. It does not
//! write the index: it may be under version control, and a question is not a
//! reason to change it.

use crate::mcp::AxiomMcpServer;
use axiom_ast::{AstIndex, Drift};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::SystemTime;

/// How many changed files an answer names.
const NAMED: usize = 20;

/// How the op log looked when it was last replayed.
pub(crate) type Replayed = Option<(u64, Option<SystemTime>)>;

impl AxiomMcpServer {
    /// Bring the index up to date with the workspace.
    ///
    /// An error when the workspace's own files cannot be read, so nothing can be
    /// answered from them. Otherwise what an answer has to say about how old it
    /// is, or `None` when it is about the code as it is.
    pub fn catch_up(&self) -> Result<Option<Value>, String> {
        self.read_workspace()?;

        let Some(drift) = self.ast_index.drift() else {
            return Ok(Some(json!({
                "reason": "this index was written by an older axiom and does not say which files it was made from, so whether they have changed since is not known. Run 'axiom scan' in the workspace.",
            })));
        };
        if drift.is_empty() {
            return Ok(None);
        }

        let refresh = std::env::var("AXIOM_AUTO_REFRESH").map_or(true, |v| v != "off");
        let (can, cannot): (Vec<_>, Vec<_>) = drift
            .into_iter()
            .partition(|tree| refresh && !tree.scip && tree.unreadable.is_none());
        let mut left: Vec<_> = cannot
            .into_iter()
            .map(|tree| (why_not(&tree), tree.changed))
            .collect();
        if !can.is_empty() {
            let scan = || {
                for tree in can {
                    if let Err(e) = self.ast_index.rescan(&tree) {
                        left.push((format!("scanning it again failed: {e}"), tree.changed));
                    }
                }
            };
            self.noting_what_goes(|| self.without_staged(scan));
        }
        if left.is_empty() {
            return Ok(None);
        }
        let reasons: Vec<&str> = left.iter().map(|(why, _)| why.as_str()).collect();
        let reasons = reasons.join("; and ");
        let changed: Vec<&String> = left.iter().flat_map(|(_, files)| files).collect();
        let reason = if changed.is_empty() {
            format!("this answer may be incomplete: {reasons}")
        } else {
            format!("this answer is from before these files changed, and {reasons}")
        };
        Ok(Some(json!({
            "reason": reason,
            "changed_files": &changed[..changed.len().min(NAMED)],
            "changed_count": changed.len(),
        })))
    }

    /// Read the index and the op log, if somebody else has written to them.
    pub(crate) fn read_workspace(&self) -> Result<(), String> {
        // Held to the end, since two of these at once would undo each other.
        let mut replayed = self.replayed.lock().unwrap();
        self.reload_index()?;
        let log = std::fs::metadata(self.op_log_path()).ok();
        let now = log.map(|m| (m.len(), m.modified().ok()));
        if now != *replayed {
            self.replay_op_log().map_err(|e| e.to_string())?;
            *replayed = now;
        }
        Ok(())
    }

    /// Read the index again when it is not the one this server last read or
    /// wrote: a scan, another server's mutation, a repair, or the first scan of
    /// a workspace this server was started in too early.
    fn reload_index(&self) -> Result<(), String> {
        let path = self.index_path();
        if !self.ast_index.is_behind(&path) {
            return Ok(());
        }
        let mut read = Ok(());
        self.noting_what_goes(|| self.without_staged(|| read = self.ast_index.reload(&path)));
        match read {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "{} exists but could not be read, so nothing can be answered from it: {e}. Run 'axiom scan' in the workspace to rebuild it.",
                path.display()
            )),
        }
    }

    /// Run something that brings the index up to date, and remember when each
    /// symbol it no longer holds was found to be gone. A check that ran before
    /// that was not of the code as it is now.
    fn noting_what_goes(&self, update: impl FnOnce()) {
        let before = self.ast_index.symbol_paths();
        update();
        let after: HashSet<String> = self.ast_index.symbol_paths().into_iter().collect();
        let now = SystemTime::now();
        let gone = before.into_iter().filter(|symbol| !after.contains(symbol));
        self.gone
            .write()
            .unwrap()
            .extend(gone.map(|symbol| (symbol, now)));
    }

    /// Whether `symbol`, which is in no file, was in one after `moment`.
    pub(crate) fn gone_since(&self, symbol: &str, moment: SystemTime) -> bool {
        self.gone.read().unwrap().iter().any(|(key, when)| {
            *when >= moment && (key == symbol || AstIndex::ends_in_name(key, symbol))
        })
    }

    /// Run something that replaces nodes, with what is staged taken off them
    /// first and put back on what is there afterwards.
    fn without_staged(&self, replace: impl FnOnce()) {
        let mut staged = self.staged_mutations.write().unwrap();
        for mutation in staged.values_mut() {
            let original = mutation.original.take();
            self.ast_index
                .restore_symbol(&mutation.symbol_path, original);
        }
        replace();
        for mutation in staged.values_mut() {
            let symbol = &mutation.symbol_path;
            mutation.original = self
                .ast_index
                .get_symbol(symbol)
                .filter(|node| node.symbol_path == *symbol);
            self.ast_index.set_content(symbol, &mutation.content);
        }
    }
}

fn why_not(tree: &Drift) -> String {
    let root = tree.root.display();
    if let Some(why) = &tree.unreadable {
        return format!("{root} could not be read: {why}");
    }
    if tree.scip {
        return format!(
            "{root} was indexed from a SCIP file, which only its indexer can make again. Run that, and 'axiom scan --scip' on the result"
        );
    }
    let by_another = if tree.other_parsers {
        format!(
            "{root} was indexed by another version of axiom, which can have missed symbols and calls this one reads, and "
        )
    } else {
        String::new()
    };
    format!("{by_another}AXIOM_AUTO_REFRESH is off. Run 'axiom scan' to bring the index up to date")
}
