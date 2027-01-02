//! Text search over a whole tree: what has a parser from memory, and every other file with
//! text in it from the disk.
//!
//! The trigram index holds what a scan reads. Everything else, `pom.xml` and `ci.yml`, a
//! `Dockerfile` and the source of a language without a parser, was not searched, and an answer
//! of nothing did not say so (#148). Those are read when somebody searches: they are few, an
//! answer about them is never old, and a start does not wait for them.

use crate::drift::{Stamp, stamp};
use crate::sources::{Rest, Unread, is_source, source_files, text_of_any};
use crate::trigram::{Query, lines_with};
use crate::{AstIndex, SearchMode, ZoektMatch, looks_like_a_pattern};
use rayon::prelude::*;
use regex::Regex;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How much of a line is shown. One line can be a whole file that a tool wrote.
const SHOWN: usize = 300;

/// What a search found, and what it looked at.
#[derive(Debug, Clone)]
pub struct Found {
    /// How the query was read.
    pub mode: SearchMode,
    pub matches: Vec<ZoektMatch>,
    /// Whether there are more than were asked for.
    pub more: bool,
    /// The files that were searched. It is not all of them when enough was found before.
    pub files: usize,
    /// Files that are text and too large to be read for a question.
    pub too_large: Vec<String>,
    /// Files that were not searched, for the secret in them.
    pub withheld: Vec<String>,
    /// The names of directories that are there and were not looked into, the most frequent
    /// first. Neither is said when there are more matches, since the search ended before it
    /// had been everywhere.
    pub directories: Vec<String>,
    /// What it did not look at, for an answer that found nothing.
    pub not_searched: String,
}

impl AstIndex {
    /// What no search looks at.
    const NOT_SEARCHED: &str = "text over more than one line, what .gitignore names, hidden directories except those for CI and builds (.github, .gitlab, .circleci, .cargo, .mvn), directories of dependencies and build output (node_modules, venv, build, dist, target, vendor), binary files, links to files that are no source code, and files that are there to hold a secret (such as .env, .npmrc, .pem and .key) or are no code and have a private key in them";

    /// Search all the text of the tree, or the names of symbols when that yields nothing.
    /// What is indexed comes first, and then the other files by their names.
    ///
    /// An invalid pattern is an error, never a silent literal search: answering a different
    /// question than the one asked is worse than refusing.
    pub fn search_tree(
        &self,
        query: &str,
        mode: SearchMode,
        max_results: usize,
    ) -> Result<Found, String> {
        let (mode, compiled) = compiled(query, mode)?;
        let query = Query::new(query, compiled.as_ref());
        // One more than is shown says whether there are more.
        let wanted = max_results.saturating_add(1);
        let (left_out, is_listed) = {
            let sources = self.sources.read().unwrap();
            let trees = || sources.iter().flat_map(|trees| trees.values());
            // The index can have an old text of one that could not be read again.
            let left_out = trees()
                .flat_map(|tree| tree.rest.not_searched.iter().chain(&tree.rest.unread))
                .cloned()
                .collect();
            let is_listed = sources.is_some() && trees().all(|tree| !tree.outside);
            (left_out, is_listed)
        };
        let mut not_searched = Self::NOT_SEARCHED.to_string();
        if !is_listed {
            // An index from an older axiom, or one of a tree that is not to be read.
            not_searched.push_str(", and every file without a parser, such as pom.xml, since the index does not say which there are");
        }
        let (mut matches, mut files) = {
            let indexed = self.zoekt_index.read().unwrap();
            let matches = indexed.search_without(&left_out, &query, wanted);
            (matches, indexed.searched(&left_out))
        };
        let mut too_large = Vec::new();
        let (mut withheld, mut directories) = (Vec::new(), Vec::new());
        if matches.len() < wanted {
            let others = self.not_indexed();
            let read = |(key, path): &(String, PathBuf)| {
                let text = text_of_any(key, path)?;
                Some(text.map(|text| lines_with(&query, key, &text, wanted)))
            };
            withheld = others.secrets;
            directories = others.directories;
            let found: Vec<_> = others.files.par_iter().map(read).collect();
            for ((key, _), found) in others.files.into_iter().zip(found) {
                match found {
                    None => {}
                    Some(Ok(found)) => {
                        files += 1;
                        matches.extend(found);
                    }
                    Some(Err(Unread::TooLarge)) => too_large.push(key),
                    Some(Err(Unread::Secret)) => withheld.push(key),
                }
            }
            withheld.sort();
            withheld.dedup();
        }
        if matches.is_empty() {
            matches = self.symbols_that_have(&query, wanted);
        }
        let more = matches.len() > max_results;
        matches.truncate(max_results);
        for hit in &mut matches {
            hit.line_content = shown(&hit.line_content, &query);
        }
        Ok(Found {
            mode,
            matches,
            more,
            files,
            too_large,
            withheld,
            directories,
            not_searched,
        })
    }

    /// The same over what is indexed alone, with each line as it is.
    pub fn search(
        &self,
        query: &str,
        mode: SearchMode,
        max_results: usize,
    ) -> Result<(SearchMode, Vec<ZoektMatch>), String> {
        let (mode, compiled) = compiled(query, mode)?;
        let query = Query::new(query, compiled.as_ref());
        let mut matches = (self.zoekt_index.read().unwrap()).search(&query, max_results);
        if matches.is_empty() {
            matches = self.symbols_that_have(&query, max_results);
        }
        Ok((mode, matches))
    }

    fn symbols_that_have(&self, query: &Query, max_results: usize) -> Vec<ZoektMatch> {
        let nodes = self.nodes.read().unwrap();
        let nodes = crate::in_key_order(&nodes).into_iter();
        let signature = |node: &axiom_proto::AstNode| node.signature.clone().unwrap_or_default();
        nodes
            .filter(|(symbol, node)| query.is_in(symbol) || query.is_in(&signature(node)))
            // No file or line to point at: this matched a symbol name, not a line of source.
            // Reporting line 1 of the symbol path as though it were a file sends a caller
            // looking somewhere that does not exist.
            .map(|(symbol, node)| ZoektMatch {
                match_kind: "symbol".to_string(),
                file_path: symbol.clone(),
                line_number: None,
                line_content: node.signature.clone().unwrap_or_else(|| symbol.clone()),
            })
            .take(max_results)
            .collect()
    }

    /// The files that there is no parser for, as far as they are wanted.
    pub(crate) fn without_parser(&self, wanted: impl Fn(&str) -> bool + Sync) -> Vec<Unparsed> {
        let files = self.not_indexed().files;
        let files = files.into_par_iter().filter(|(key, _)| wanted(key));
        files
            .map(|(key, path)| Unparsed {
                stamp: stamp(&path),
                key,
                path,
            })
            .collect()
    }

    /// What there is in the trees this was made from that the trigram index does not have. It is
    /// as at the last look at the tree, which every request begins with.
    fn not_indexed(&self) -> NotIndexed {
        let sources = self.sources.read().unwrap();
        let indexed = self.zoekt_index.read().unwrap();
        let mut found = NotIndexed {
            secrets: indexed.secrets().cloned().collect(),
            ..Default::default()
        };
        let mut passed_over: BTreeMap<String, usize> = BTreeMap::new();
        let trees = sources.iter().flatten().filter(|(_, tree)| !tree.outside);
        for (root, tree) in trees {
            // An indexer other than the parsers here has read what it can, and nobody has
            // looked what else there is.
            let listing = tree.scip.then(|| source_files(root).unwrap_or_default());
            let rest: &Rest = listing.as_ref().map_or(&tree.rest, |listing| &listing.rest);
            let source = listing.iter().flat_map(|listing| &listing.files);
            let source = source
                .map(|file| &file.key)
                .filter(|key| !rest.not_searched.contains(*key));
            // It can have read one that there is no parser for here.
            let others = rest.others.iter().chain(source);
            let others = others.filter(|key| !tree.scip || indexed.text_of(key).is_none());
            let others = others.chain(&rest.unread);
            (found.files).extend(others.map(|key| (key.clone(), root.join(key))));
            found.secrets.extend_from_slice(&rest.secrets);
            for (name, times) in &rest.passed_over {
                *passed_over.entry(name.clone()).or_default() += times;
            }
        }
        found.files.sort();
        found.directories = by_frequency(passed_over).map(|(name, _)| name).collect();
        found
    }
}

/// A file that there is no parser for, with how it looked when it was listed.
#[derive(PartialEq)]
pub(crate) struct Unparsed {
    pub key: String,
    path: PathBuf,
    stamp: Stamp,
}

impl Unparsed {
    /// Its text, or nothing when it is there and cannot be read or may not be. One without a text
    /// says nothing.
    pub fn text(&self) -> Option<String> {
        match text_of_any(&self.key, &self.path) {
            Some(text) => text.ok(),
            None if self.path.exists() && std::fs::File::open(&self.path).is_err() => None,
            None => Some(String::new()),
        }
    }
}

/// What the trigram index does not have.
#[derive(Default)]
struct NotIndexed {
    /// What can be read, by key and in the order of the keys.
    files: Vec<(String, PathBuf)>,
    secrets: Vec<String>,
    directories: Vec<String>,
}

/// These with how often each is there, the most frequent first.
fn by_frequency(counted: BTreeMap<String, usize>) -> impl Iterator<Item = (String, usize)> {
    let mut counted: Vec<(String, usize)> = counted.into_iter().collect();
    counted.sort_by(|(_, a), (_, b)| b.cmp(a));
    counted.into_iter()
}

/// How a query is read, and the pattern that it is when it is one.
fn compiled(query: &str, mode: SearchMode) -> Result<(SearchMode, Option<Regex>), String> {
    let mode = match mode {
        SearchMode::Auto if looks_like_a_pattern(query) && Regex::new(query).is_ok() => {
            SearchMode::Regex
        }
        SearchMode::Auto => SearchMode::Literal,
        explicit => explicit,
    };
    if mode != SearchMode::Regex {
        // It would be found nowhere, and that is no answer about the text.
        if query.contains('\n') {
            return Err("a search goes line by line, and this query has more than one line in it. Search for one of them.".to_string());
        }
        return Ok((mode, None));
    }
    let pattern = Regex::new(query);
    let pattern =
        pattern.map_err(|e| format!("{query:?} is not a valid regular expression: {e}"))?;
    Ok((mode, Some(pattern)))
}

/// A line, or what is around the match in a long one.
fn shown(line: &str, query: &Query) -> String {
    if line.chars().nth(SHOWN).is_none() {
        return line.to_string();
    }
    let before = line[..query.place_in(line).unwrap_or(0)].chars().count();
    let from = before.saturating_sub(SHOWN / 3);
    let part: String = line.chars().skip(from).take(SHOWN).collect();
    let start = if from > 0 { "…" } else { "" };
    let end = if line.chars().nth(from + SHOWN).is_some() {
        "…"
    } else {
        ""
    };
    format!("{start}{part}{end}")
}

/// How many of these files there are of each kind, the most frequent first: by extension, and
/// one without any by its name.
pub(crate) fn kinds(files: &[String]) -> Vec<(String, usize)> {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    // One with a parser is here because of the directory it is in, and is no other kind.
    for file in files.iter().map(Path::new).filter(|file| !is_source(file)) {
        let kind = match file.extension() {
            Some(extension) => format!(".{}", extension.to_string_lossy()),
            None => file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
        };
        *kinds.entry(kind).or_default() += 1;
    }
    by_frequency(kinds).collect()
}
