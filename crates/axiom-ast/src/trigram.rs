//! Text search over the source, through the trigrams of each file.
//!
//! Built from the source on every server start, so what it costs per file is
//! what a user waits for. It hashed every byte of every file into a set of
//! document ids, on one thread: 2.6 of the 2.9 seconds a scan of 709 files took.
//! Each file's trigrams are now sorted and freed of duplicates first, all files
//! at once, and only those are added.

use crate::ZoektMatch;
use crate::sources::{has_a_secret_in_it, holds_a_secret, is_code};
use rayon::prelude::*;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

struct Document {
    path: String,
    text: String,
    /// Whether a search passes it over, for the secret that is in it.
    is_secret: bool,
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

/// What is looked for: a text as it is, or a pattern.
pub(crate) struct Query<'a> {
    text: &'a str,
    pattern: Option<&'a Regex>,
}

impl<'a> Query<'a> {
    pub fn new(text: &'a str, pattern: Option<&'a Regex>) -> Self {
        Self { text, pattern }
    }

    pub fn is_in(&self, line: &str) -> bool {
        match self.pattern {
            Some(pattern) => pattern.is_match(line),
            None => line.contains(self.text),
        }
    }

    /// The byte it starts at.
    pub fn place_in(&self, line: &str) -> Option<usize> {
        match self.pattern {
            Some(pattern) => pattern.find(line).map(|found| found.start()),
            None => line.find(self.text),
        }
    }
}

/// The first lines of a file that have it in them, `max_results` at most.
pub(crate) fn lines_with(
    query: &Query,
    file: &str,
    text: &str,
    max_results: usize,
) -> Vec<ZoektMatch> {
    let lines = text.lines().enumerate();
    lines
        .filter(|(_, line)| query.is_in(line))
        .take(max_results)
        .map(|(at, line)| ZoektMatch {
            match_kind: "text".to_string(),
            file_path: file.to_string(),
            line_number: Some(at + 1),
            line_content: line.trim().to_string(),
        })
        .collect()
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

/// Whether a file that a scan reads is there for a secret. It reads each `.json` and `.toml`,
/// the key of a service account among them. A source file that has a key in it is code, and is
/// searched: "no match" for a function in it would be wrong.
fn is_secret(path: &str, text: &str) -> bool {
    let file = Path::new(path);
    holds_a_secret(path) || !is_code(file) && has_a_secret_in_it(file, text)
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
        let read = |(path, text): &(String, String)| (trigrams(text), is_secret(path, text));
        let found: Vec<(Vec<u32>, bool)> = files.par_iter().map(read).collect();
        for ((path, text), (trigrams, is_secret)) in files.into_iter().zip(found) {
            self.remove_document(&path);
            let id = self.documents.len() as u32;
            for trigram in trigrams {
                self.postings.entry(trigram).or_default().push(id);
            }
            self.ids.insert(path.clone(), id);
            self.documents.push(Some(Document {
                path,
                text,
                is_secret,
            }));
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

    /// How many files a search looks at that leaves out these.
    pub(crate) fn searched(&self, left_out: &BTreeSet<String>) -> usize {
        let documents = self.documents.iter().flatten();
        documents
            .filter(|document| !document.is_secret && !left_out.contains(&document.path))
            .count()
    }

    /// The files that a search passes over for the secret in them.
    pub(crate) fn secrets(&self) -> impl Iterator<Item = &String> {
        let documents = self.documents.iter().flatten();
        documents
            .filter(|file| file.is_secret)
            .map(|file| &file.path)
    }

    /// The first `max_results` matching lines, by path and then by line.
    pub(crate) fn search(&self, query: &Query, max_results: usize) -> Vec<ZoektMatch> {
        self.search_without(&BTreeSet::new(), query, max_results)
    }

    /// The same, with nothing from these files.
    pub(crate) fn search_without(
        &self,
        left_out: &BTreeSet<String>,
        query: &Query,
        max_results: usize,
    ) -> Vec<ZoektMatch> {
        let mut candidates = self.candidates(query.text, query.pattern.is_some());
        candidates.retain(|document| !document.is_secret && !left_out.contains(&document.path));
        candidates.sort_unstable_by(|a, b| a.path.cmp(&b.path));

        let mut matches = Vec::new();
        for document in candidates {
            let left = max_results - matches.len();
            if left == 0 {
                break;
            }
            matches.extend(lines_with(query, &document.path, &document.text, left));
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
