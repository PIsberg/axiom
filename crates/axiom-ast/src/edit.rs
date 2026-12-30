//! What a file reads once some of its lines are replaced, when that leaves the
//! rest of it alone.
//!
//! An edit names one symbol, and the answer to it says that symbol was changed.
//! Text with a bracket too many, or one that never closes, changes what the code
//! below it belongs to, and the first to notice would be whoever builds next.

use crate::AstIndex;
use axiom_proto::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

pub struct Edited {
    pub text: String,
    /// The symbols declared in the new lines, in the order they are declared.
    pub declares: Vec<AstNode>,
    /// The symbols that were declared in the lines they replace.
    pub replaced: Vec<AstNode>,
}

impl AstIndex {
    /// `text`, which is what `symbol`'s file reads, with `lines` replaced by `new`.
    pub fn replace_lines(
        &self,
        symbol: &str,
        text: &str,
        lines: Range<usize>,
        new: &str,
    ) -> Result<Edited, String> {
        let (file, ext) = self.file_and_language(symbol)?;
        let old: Vec<&str> = text.lines().collect();
        let mut out = old[..lines.start].to_vec();
        out.extend(new.lines());
        let now = lines.start..out.len();
        out.extend(&old[lines.end..]);
        let mut edited = out.join("\n");
        if text.ends_with('\n') && !out.is_empty() {
            edited.push('\n');
        }

        let (code, code_now) = (
            Self::strip_comments_and_strings(text, &ext),
            Self::strip_comments_and_strings(&edited, &ext),
        );
        let ((old, around), (new, around_now)) = (split(&code, &lines), split(&code_now, &now));
        if around != around_now {
            return Err(format!(
                "a comment or string in the new text does not end in it, so it would take in the code after it. {file} was not written"
            ));
        }
        if brackets(&old) != brackets(&new) {
            return Err(format!(
                "the brackets in the new text do not close each other, so the code after it would belong to something else. {file} was not written"
            ));
        }
        let (kept_before, replaced) = Self::declared(&file, &ext, text, &lines);
        let (kept, declares) = Self::declared(&file, &ext, &edited, &now);
        let lost: Vec<&str> = kept_before
            .iter()
            .filter(|(key, count)| kept.get(*key) < Some(*count))
            .map(|(key, _)| key.as_str())
            .collect();
        if !lost.is_empty() {
            return Err(format!(
                "with the new text, {file} would no longer declare {}, which is outside the lines it replaces. {file} was not written",
                lost.join(", ")
            ));
        }
        let was_there: BTreeSet<&str> = replaced.iter().map(|n| n.symbol_path.as_str()).collect();
        if let Some(twice) = declares
            .iter()
            .map(|n| n.symbol_path.as_str())
            .find(|key| kept.contains_key(*key) && !was_there.contains(key))
        {
            return Err(format!(
                "{file} already declares {twice} somewhere else, and was not written. If it was not there when you read the file, somebody else added it: read it with axiom_query_symbol and use it, or give yours another name. An overload has to go into the text of the symbol it is an overload of"
            ));
        }
        Ok(Edited {
            text: edited,
            declares,
            replaced,
        })
    }

    /// The file a symbol is in, as the index names it, and its extension.
    pub(crate) fn file_and_language(&self, symbol: &str) -> Result<(String, String), String> {
        let file = self
            .symbol_to_file
            .read()
            .unwrap()
            .get(symbol)
            .cloned()
            .ok_or_else(|| format!("{symbol} was not indexed from a file"))?;
        let ext = Path::new(&file)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        Ok((file, ext))
    }

    /// What `text` declares: how many times each key outside `lines`, and the
    /// symbols inside them.
    fn declared(
        file: &str,
        ext: &str,
        text: &str,
        lines: &Range<usize>,
    ) -> (BTreeMap<String, usize>, Vec<AstNode>) {
        let index = AstIndex::new();
        index.parse_file_content(file, ext, text, &mut 0);
        let mut outside = BTreeMap::new();
        let mut inside = Vec::new();
        for (key, at) in index.symbol_lines.read().unwrap().iter() {
            for line in at {
                if lines.contains(line) {
                    inside.push((*line, key.clone()));
                } else {
                    *outside.entry(key.clone()).or_insert(0) += 1;
                }
            }
        }
        inside.sort();
        let nodes = index.nodes.read().unwrap();
        let inside = inside.iter().filter_map(|(_, key)| nodes.get(key).cloned());
        (outside, inside.collect())
    }
}

/// The lines of `text` that are in `lines`, and the ones around them.
fn split<'a>(text: &'a str, lines: &Range<usize>) -> (Vec<&'a str>, Vec<&'a str>) {
    let (inside, around): (Vec<_>, Vec<_>) = text
        .lines()
        .enumerate()
        .partition(|(i, _)| lines.contains(i));
    let text = |part: Vec<(usize, &'a str)>| part.into_iter().map(|(_, line)| line).collect();
    (text(inside), text(around))
}

/// How many more of each bracket `code` opens than it closes.
fn brackets(code: &[&str]) -> [i64; 3] {
    let count = |open: char, close: char| {
        code.iter()
            .flat_map(|line| line.chars())
            .map(|c| i64::from(c == open) - i64::from(c == close))
            .sum()
    };
    [count('(', ')'), count('[', ']'), count('{', '}')]
}
