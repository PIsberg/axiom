//! Text search over the source, through the trigrams of each file.
//!
//! Built from the source on every server start, so what it costs per file is
//! what a user waits for. It hashed every byte of every file into a set of
//! document ids, on one thread: 2.6 of the 2.9 seconds a scan of 709 files took.
//! Each file's trigrams are now sorted and freed of duplicates first, all files
//! at once, and only those are added.

use crate::ZoektMatch;
use rayon::prelude::*;
use regex::Regex;
use std::collections::HashMap;

struct Document {
    path: String,
    text: String,
}

/// An in-memory trigram index of source files.
#[derive(Default)]
pub struct ZoektIndex {
    /// By id. One that was removed leaves `None`, and its postings are passed
    /// over until there are enough of those to sweep.
    documents: Vec<Option<Document>>,
    ids: HashMap<String, u32>,
    /// Each trigram's documents, ascending, since an id is never used twice.
    postings: HashMap<u32, Vec<u32>>,
}

/// The distinct trigrams of a text, packed three bytes to a number.
fn trigrams(text: &str) -> Vec<u32> {
    let mut found: Vec<u32> = text
        .as_bytes()
        .windows(3)
        .map(|w| u32::from_be_bytes([0, w[0], w[1], w[2]]))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

impl ZoektIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one file, in place of what was known under its path.
    pub fn add_document(&mut self, path: &str, content: &str) {
        self.add_documents(vec![(path.to_string(), content.to_string())]);
    }

    /// Add files, given as path and text, each in place of what was known under
    /// its path.
    pub fn add_documents(&mut self, files: Vec<(String, String)>) {
        let found: Vec<Vec<u32>> = files.par_iter().map(|(_, text)| trigrams(text)).collect();
        for ((path, text), trigrams) in files.into_iter().zip(found) {
            self.remove_document(&path);
            let id = self.documents.len() as u32;
            for trigram in trigrams {
                self.postings.entry(trigram).or_default().push(id);
            }
            self.ids.insert(path.clone(), id);
            self.documents.push(Some(Document { path, text }));
        }
    }

    /// What is known as a file's text.
    pub fn text_of(&self, path: &str) -> Option<&str> {
        let id = *self.ids.get(path)?;
        let document = self.documents[id as usize].as_ref()?;
        Some(&document.text)
    }

    /// Forget a file, so that nothing is found in it any more.
    pub fn remove_document(&mut self, path: &str) {
        let Some(id) = self.ids.remove(path) else {
            return;
        };
        self.documents[id as usize] = None;
        let removed = self.documents.len() - self.ids.len();
        if removed > self.ids.len() + 64 {
            self.sweep();
        }
    }

    /// Number the documents that are left from zero, in the order they are in.
    fn sweep(&mut self) {
        let mut renumbered = vec![None; self.documents.len()];
        let mut next = 0u32;
        for (old, document) in self.documents.iter().enumerate() {
            if let Some(document) = document {
                renumbered[old] = Some(next);
                self.ids.insert(document.path.clone(), next);
                next += 1;
            }
        }
        self.documents.retain(Option::is_some);
        self.postings.retain(|_, ids| {
            *ids = ids
                .iter()
                .filter_map(|id| renumbered[*id as usize])
                .collect();
            !ids.is_empty()
        });
    }

    /// The first `max_results` matching lines, by path and then by line.
    pub fn search(
        &self,
        query: &str,
        compiled: Option<&Regex>,
        max_results: usize,
    ) -> Vec<ZoektMatch> {
        let mut candidates = self.candidates(query, compiled.is_some());
        candidates.sort_unstable_by(|a, b| a.path.cmp(&b.path));

        let mut matches = Vec::new();
        for document in candidates {
            for (line_no, line) in document.text.lines().enumerate() {
                let hit = match compiled {
                    Some(re) => re.is_match(line),
                    None => line.contains(query),
                };
                if hit {
                    matches.push(ZoektMatch {
                        match_kind: "text".to_string(),
                        file_path: document.path.clone(),
                        line_number: Some(line_no + 1),
                        line_content: line.trim().to_string(),
                    });
                    if matches.len() >= max_results {
                        return matches;
                    }
                }
            }
        }
        matches
    }

    /// The documents a query can match in. Trigrams narrow a literal query of
    /// three bytes or more; those of a pattern are not text that appears in any
    /// file, so a regex reads every document rather than missing some.
    fn candidates(&self, query: &str, is_pattern: bool) -> Vec<&Document> {
        if is_pattern || query.len() < 3 {
            return self.documents.iter().flatten().collect();
        }
        let mut lists = Vec::new();
        for trigram in trigrams(query) {
            match self.postings.get(&trigram) {
                Some(ids) => lists.push(ids),
                None => return Vec::new(),
            }
        }
        lists.sort_unstable_by_key(|ids| ids.len());
        let Some((rarest, others)) = lists.split_first() else {
            return Vec::new();
        };
        rarest
            .iter()
            .filter(|id| others.iter().all(|ids| ids.binary_search(id).is_ok()))
            .filter_map(|id| self.documents[*id as usize].as_ref())
            .collect()
    }
}
