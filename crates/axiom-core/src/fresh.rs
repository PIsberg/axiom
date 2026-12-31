//! Keeping what the server answers from in step with the code.
//!
//! People and agents edit the files the index was made from, other servers write
//! to the index, and a scan can happen at any time. So before each request the
//! server looks whether either has changed, and catches up in memory. It does not
//! write the index: it may be under version control, and a question is not a
//! reason to change it.

use crate::mcp::{AxiomMcpServer, repository_around};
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
        let stale = self.read_what_changed()?;
        // Not before all of it is read: the index that another server saved has only the
        // first line of what it wrote.
        self.note_changes();
        Ok(stale)
    }

    fn read_what_changed(&self) -> Result<Option<Value>, String> {
        self.read_workspace()?;

        let nothing = || {
            let why = self.nothing_to_go_by();
            why.map(|why| json!({ "reason": why }))
        };
        let Some(drift) = self.ast_index.drift() else {
            let why_not = match self.read_in_place_of_an_old_index() {
                Ok(()) => return Ok(nothing()),
                Err(why_not) => why_not,
            };
            return Ok(Some(json!({
                "reason": format!("this index was written by an older axiom and does not say which files it was made from, so whether they have changed since is not known. It was not made again, because {why_not}. Run 'axiom scan' in the workspace."),
            })));
        };
        if drift.is_empty() {
            return Ok(nothing());
        }

        let refresh = may_read_the_tree();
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
            return Ok(nothing());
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
        self.read_unscanned()?;
        let now = self.op_log_now();
        if now != *replayed {
            self.replay_op_log().map_err(|e| e.to_string())?;
            *replayed = now;
        }
        Ok(())
    }

    fn op_log_now(&self) -> Replayed {
        let log = std::fs::metadata(self.op_log_path()).ok()?;
        Some((log.len(), log.modified().ok()))
    }

    /// Whether somebody recorded a change since this server last looked.
    pub(crate) fn is_behind_the_log(&self) -> bool {
        self.op_log_now() != *self.replayed.lock().unwrap()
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

    /// Read the repository this server was started in, when there is no index of it.
    ///
    /// Where nobody had run `axiom scan` every answer was from nothing, and no tool scans.
    /// It is kept in memory, as after an edit: the first mutation or a scan makes the file.
    fn read_unscanned(&self) -> Result<(), String> {
        let Some(root) = &self.unscanned else {
            return Ok(());
        };
        if !self.ast_index.is_of_no_tree() || !may_read_the_tree() {
            return Ok(());
        }
        let read = self.ast_index.scan_directory(root);
        read.map(drop).map_err(|e| {
            format!(
                "{} has no index and could not be read to make one: {e}",
                root.display()
            )
        })
    }

    /// Read the workspace in place of an index that does not say what it was made from, or say
    /// why not.
    ///
    /// Such an index is from before the end of 2026. No tool scans, so whoever had one was
    /// answered from the code of the day it was written, for as long as nobody ran a command
    /// that the answer named: four months, in the repository this was found in.
    fn read_in_place_of_an_old_index(&self) -> Result<(), String> {
        if !may_read_the_tree() {
            return Err("AXIOM_AUTO_REFRESH is off".to_string());
        }
        // The same goes for it as for one that nobody has scanned.
        let workspace = self.axiom_dir().parent();
        let Some(workspace) = workspace.filter(|dir| repository_around(dir).is_some()) else {
            return Err("it is in no git repository, or in one with the home directory".into());
        };
        // What joins a member to its type in the keys of a SCIP index, and in no key of a
        // parser at that time.
        if self
            .ast_index
            .symbol_paths()
            .iter()
            .any(|key| key.contains('#'))
        {
            return Err(
                "it looks like one from a SCIP file, which only its indexer can make".into(),
            );
        }
        let mut read = Ok(());
        let scan = || read = self.ast_index.read_anew(workspace);
        self.noting_what_goes(|| self.without_staged(scan));
        read.map_err(|e| format!("{} could not be read: {e}", workspace.display()))
    }

    /// Why there is nothing here to answer from, when there is not. That something is not
    /// there may only be said of code that was read.
    pub(crate) fn nothing_to_go_by(&self) -> Option<String> {
        if !self.ast_index.is_empty() {
            return None;
        }
        let index = self.index_path();
        let index = index.display();
        Some(match &self.unscanned {
            _ if !self.ast_index.is_of_no_tree() => {
                "Nothing is indexed: no file here is in a language that axiom has a parser for, so no symbol and no test in it is known. axiom_search_regex searches the text of the files there are.".to_string()
            }
            Some(_) => format!(
                "Nothing is indexed: there is no {index}, and AXIOM_AUTO_REFRESH=off keeps the repository from being read for it. Run 'axiom scan' there."
            ),
            None => format!(
                "Nothing is indexed: there is no {index}, and the server was started in no git repository, which it would have read. A home directory that is one does not count. Run 'axiom scan' in the project."
            ),
        })
    }

    /// Run something that brings the index up to date, and remember when each
    /// symbol it no longer holds was found to be gone. A check that ran before
    /// that was not of the code as it is now.
    fn noting_what_goes(&self, update: impl FnOnce()) {
        self.remember_declared();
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

    /// The symbols that were found to be gone after `moment`, and can be back.
    pub(crate) fn all_gone_since(&self, moment: SystemTime) -> Vec<String> {
        let gone = self.gone.read().unwrap();
        let since = gone.iter().filter(|(_, when)| **when >= moment);
        since.map(|(key, _)| key.clone()).collect()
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

/// Whether a question is a reason to scan, which can be turned off.
fn may_read_the_tree() -> bool {
    std::env::var("AXIOM_AUTO_REFRESH").map_or(true, |v| v != "off")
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
