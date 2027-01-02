//! What is different between two texts of one file, by symbol.
//!
//! A file is cut up into the lines of each symbol and those of none, so that every line
//! that changed belongs to something. The hash of a node does not do for that: it says
//! nothing about a line between two declarations, and `register(Gate)` at the end of a
//! Python file runs for everyone who loads it.

use crate::AstIndex;
use crate::extents::Owner;
use crate::strip;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What an edit of a file is an edit of.
#[derive(Debug, Default)]
pub struct FileChange {
    /// The symbols of the file as it is now that are new or have another text.
    pub now: BTreeSet<String>,
    /// Those that it no longer has.
    pub gone: BTreeSet<String>,
    /// What an import or the head of an `impl` names that changed, where that can matter
    /// to other files, each with the line.
    pub names: Vec<(BTreeSet<String>, String)>,
    /// Whether an import changed in a language where the graph says what a name means, so
    /// that the graph from before is needed to see whom that concerns.
    pub resolved: bool,
    /// A line that is in no symbol and changed, for which `now` has all of the file.
    pub loose: Option<String>,
    /// Those in `now` that are methods in Java and have the same declaration as before, with
    /// the lines they were on, counted from one. Nobody notices such a change without running
    /// the method, so a record of who ran it says more than the graph.
    pub bodies: BTreeMap<String, Vec<(usize, usize)>>,
    /// Whether nothing is different but what is written for people: a comment in Java or Kotlin,
    /// an empty line, or the description of a package. Only who reads the file as a text can
    /// tell.
    pub is_for_people: bool,
}

/// The lines of one symbol, from what is written above it. The end is exclusive.
struct Span<'a> {
    key: &'a str,
    above: usize,
    start: usize,
    end: usize,
}

/// What a line that is in no symbol is.
#[derive(Clone, Copy, PartialEq)]
enum Loose {
    /// A bracket that something else opened.
    Closing,
    /// A part of the import that starts on this line.
    Import(usize),
    /// The head of an `impl`.
    Head,
    Code,
}

/// A file cut up.
pub(crate) struct Parts<'a> {
    pub(crate) raw: Vec<&'a str>,
    /// The digest of each symbol's own lines.
    own: BTreeMap<String, blake3::Hash>,
    /// Which symbols each line belongs to.
    pub(crate) of_line: Vec<Vec<usize>>,
    pub(crate) keys: Vec<String>,
    /// The first and the last line of each symbol, counted from one.
    pub(crate) lines: Vec<(usize, usize)>,
    /// What each says before its body, where it is a method in Java.
    heads: Vec<Option<String>>,
    /// The lines of no symbol that have something on them.
    loose: Vec<(usize, Loose)>,
}

impl<'a> Parts<'a> {
    pub(crate) fn of(file: &str, ext: &str, content: &'a str) -> Self {
        let now = AstIndex::new();
        now.parse_file_content(file, ext, content, &mut 0);
        let raw: Vec<&str> = content.lines().collect();
        let clean = AstIndex::strip_comments_and_strings(content, ext);
        let mut structure: Vec<&str> = clean.lines().collect();
        structure.resize(raw.len(), "");

        let declared = now.symbol_lines.read().unwrap();
        let extents = now.extents.read().unwrap();
        let spans = spans(
            &declared,
            extents.get(file).map_or(&[], Vec::as_slice),
            &structure,
            ext,
        );

        // The innermost symbol of each line. One that starts or ends on the line has it too,
        // and so do all that are made by the same statement.
        let mut inside: Vec<Option<usize>> = vec![None; raw.len()];
        let mut first_of: Vec<usize> = Vec::new();
        for (i, span) in spans.iter().enumerate() {
            let before = i.checked_sub(1).map(|b| (&spans[b], first_of[b]));
            let same = before.filter(|(b, _)| (b.above, b.end) == (span.above, span.end));
            first_of.push(same.map_or(i, |(_, first)| first));
            if same.is_none() {
                inside[span.above..span.end].fill(Some(i));
            }
        }
        let mut of_line: Vec<Vec<usize>> =
            inside.iter().map(|i| i.iter().copied().collect()).collect();
        for (i, span) in spans.iter().enumerate() {
            for line in [span.start, span.end - 1] {
                // The last line of a Python class is one of its last method.
                let is_inner = |i: usize| spans[i].start > span.start && spans[i].start < line;
                if inside[line].is_some_and(is_inner) {
                    continue;
                }
                if !of_line[line].contains(&first_of[i]) {
                    of_line[line].push(first_of[i]);
                }
            }
        }

        let mut digests = vec![blake3::Hasher::new(); spans.len()];
        for (line, symbols) in of_line.iter().enumerate() {
            let text = raw[line].trim_end();
            if text.is_empty() || symbols.is_empty() {
                continue;
            }
            let text = blake3::hash(text.as_bytes());
            for symbol in symbols {
                digests[*symbol].update(text.as_bytes());
            }
        }
        let mut of_key: BTreeMap<String, blake3::Hasher> = BTreeMap::new();
        for (i, span) in spans.iter().enumerate() {
            let own = digests[first_of[i]].finalize();
            of_key
                .entry(span.key.to_string())
                .or_default()
                .update(own.as_bytes());
        }

        // Those that share all their lines are only listed now, or a statement that makes
        // 3,000 names would have a list of them on each of its lines.
        let mut shared: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, first) in first_of.iter().enumerate().filter(|(i, first)| i != *first) {
            shared.entry(*first).or_default().push(i);
        }
        let first_line: HashMap<usize, usize> = shared
            .keys()
            .map(|first| (spans[*first].above, *first))
            .collect();
        for (line, first) in first_line {
            of_line[line].extend(&shared[&first]);
        }

        let loose = loose_lines(&raw, &structure, &inside, &of_line, ext);
        let nodes = now.nodes.read().unwrap();
        let is_method = |key: &str| {
            let node = nodes.get(key).filter(|_| ext == "java");
            node.is_some_and(|node| matches!(node.kind.as_str(), "method" | "test"))
        };
        let heads = spans.iter().map(|span| {
            let is_method = is_method(span.key);
            is_method.then(|| method_head(&raw, &structure, span))?
        });
        Self {
            heads: heads.collect(),
            lines: spans
                .iter()
                .map(|span| (span.above + 1, span.end))
                .collect(),
            own: of_key
                .into_iter()
                .map(|(key, all)| (key, all.finalize()))
                .collect(),
            keys: spans.iter().map(|span| span.key.to_string()).collect(),
            raw,
            of_line,
            loose,
        }
    }

    /// What runs without being in a symbol.
    fn code(&self) -> impl Iterator<Item = &str> {
        let code = self.loose.iter().filter(|(_, kind)| *kind == Loose::Code);
        code.map(|(line, _)| self.raw[*line].trim_end())
    }

    /// Where the declarations of a key are and what each says before its body, or `None` when
    /// one of them is no method.
    fn methods(&self, key: &str) -> Option<Vec<(&str, (usize, usize))>> {
        let of_key = (0..self.keys.len()).filter(|i| self.keys[*i] == key);
        let of_key = of_key.map(|i| Some((self.heads[i].as_deref()?, self.lines[i])));
        of_key.collect()
    }

    /// The symbols that have one of these words in their own lines.
    fn that_mention(&self, words: &BTreeSet<String>) -> BTreeSet<String> {
        let of_lines = self.of_line.iter().zip(&self.raw);
        let with_one = of_lines.filter(|(symbols, line)| {
            !symbols.is_empty() && words_of(line).any(|word| words.contains(word))
        });
        with_one
            .flat_map(|(symbols, _)| symbols.iter().map(|i| self.keys[*i].clone()))
            .collect()
    }
}

/// Every symbol with its lines, an outer one before an inner.
fn spans<'a>(
    declared: &'a HashMap<String, Vec<usize>>,
    extents: &[crate::extents::Extent],
    structure: &[&str],
    ext: &str,
) -> Vec<Span<'a>> {
    let mut said: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    for extent in extents {
        let (Owner::Symbol { key, .. }
        | Owner::SetUp {
            symbol: Some(key), ..
        }) = &extent.owner
        else {
            continue;
        };
        said.entry(key)
            .or_default()
            .push((extent.first, extent.last));
    }
    let starts = declared
        .iter()
        .flat_map(|(key, lines)| lines.iter().map(move |line| (*line, key)));
    let mut starts: Vec<(usize, &String)> =
        starts.filter(|(line, _)| *line < structure.len()).collect();
    starts.sort();

    let mut spans: Vec<Span> = Vec::new();
    for (n, (start, key)) in starts.iter().enumerate() {
        let of_key = said.get(key.as_str()).into_iter().flatten();
        let said = of_key
            .filter(|(first, last)| first <= start && start <= last)
            .max();
        let end = said.map(|(_, last)| last + 1);
        let end = end.or_else(|| AstIndex::source_span(structure, *start, ext == "py"));
        // Where that cannot be told it goes on until the next one starts.
        let next = starts[n..]
            .iter()
            .map(|(line, _)| *line)
            .find(|line| line > start);
        let end = end
            .or(next)
            .unwrap_or(structure.len())
            .clamp(start + 1, structure.len());
        // What is written above, but not what another one has already.
        let taken = spans.iter().rev().take(FEW).map(|span: &Span| {
            if span.end <= *start {
                span.end
            } else {
                (span.start + 1).min(*start)
            }
        });
        let floor = taken.max().unwrap_or(0);
        let above = floor + AstIndex::above_start(&structure[floor..], start - floor);
        spans.push(Span {
            key,
            above,
            start: *start,
            end,
        });
    }
    // The comment that a file starts with can be for the compiler or the runner.
    let first = structure.iter().position(|line| !line.trim().is_empty());
    for span in &mut spans {
        if Some(span.start) == first || Some(span.above) < first {
            span.above = span.above.max(first.unwrap_or(0));
        }
    }
    spans.sort_by_key(|span| (span.above, std::cmp::Reverse(span.end)));
    spans
}

/// What a Java method says before its body, without the comments. `None` when it has no body,
/// is a type after all, or has a line that is hard to tell apart.
fn method_head(raw: &[&str], structure: &[&str], span: &Span) -> Option<String> {
    let mut head = String::new();
    let mut code = String::new();
    let mut depth = 0i64;
    for line in span.above..span.end {
        let is_in_brackets = depth > 0;
        let mut open = None;
        for (at, c) in structure[line].char_indices() {
            depth += i64::from("([".contains(c)) - i64::from(")]".contains(c));
            if c == '{' && depth == 0 {
                open = Some(at);
                break;
            }
        }
        let Some(open) = open else {
            // In brackets a line can be part of a string.
            if is_in_brackets || !structure[line].trim().is_empty() {
                head.push_str(raw[line].trim());
                head.push('\n');
                code.push_str(structure[line]);
                code.push(' ');
            }
            continue;
        };
        let before = &structure[line][..open];
        if raw[line].get(..=open) != structure[line].get(..=open) {
            return None;
        }
        head.push_str(before.trim());
        code.push_str(before);
        let (parameters, throws) = code.rsplit_once(')')?;
        let throws = throws.trim();
        let mut words = words_of(parameters);
        let is_type = words.any(|w| matches!(w, "class" | "interface" | "enum" | "record" | "new"));
        let is_method = throws.is_empty() || throws.starts_with("throws ");
        return (is_method && !is_type).then_some(head);
    }
    None
}

/// How many symbols before one can have what is written above it.
const FEW: usize = 8;

/// The lines that have something on them and are in no symbol.
fn loose_lines(
    raw: &[&str],
    structure: &[&str],
    inside: &[Option<usize>],
    of_line: &[Vec<usize>],
    ext: &str,
) -> Vec<(usize, Loose)> {
    let mut loose = Vec::new();
    let mut line = 0;
    while line < raw.len() {
        if raw[line].trim().is_empty() || !of_line[line].is_empty() || inside[line].is_some() {
            line += 1;
            continue;
        }
        let code = structure[line].trim();
        let is_import = starts_import(code, ext);
        if !is_import {
            let is_head = ext == "rs" && (code.starts_with("impl ") || code.starts_with("impl<"));
            let is_closing = !code.is_empty() && code.chars().all(|c| "()[]{};,".contains(c));
            // A module holds symbols, and only the tests are only there for a test.
            let is_module = ext == "rs"
                && (raw[line].trim() == "#[cfg(test)]"
                    || (code.ends_with('{') && words_of(code).next() == Some("mod")));
            let kind = match () {
                () if is_closing || is_module => Loose::Closing,
                () if is_head => Loose::Head,
                () => Loose::Code,
            };
            loose.push((line, kind));
            line += 1;
            continue;
        }
        let first = line;
        let mut depth = 0i64;
        loop {
            for c in structure[line].chars() {
                depth += i64::from("([{".contains(c)) - i64::from(")]}".contains(c));
            }
            if !raw[line].trim().is_empty() {
                loose.push((line, Loose::Import(first)));
            }
            line += 1;
            if depth <= 0 || line >= raw.len() || inside[line].is_some() {
                break;
            }
        }
    }
    loose
}

fn starts_import(code: &str, ext: &str) -> bool {
    let mut words = words_of(code);
    let mut first = words.next().unwrap_or("");
    if ext == "rs" && first == "pub" {
        first = words
            .find(|w| !matches!(*w, "crate" | "super" | "in" | "self"))
            .unwrap_or("");
    }
    match ext {
        "rs" => matches!(first, "use" | "extern") || (first == "mod" && code.ends_with(';')),
        "go" | "java" | "kt" | "scala" => first == "import",
        "py" => first == "import" || first == "from",
        _ if AstIndex::SCRIPT.contains(&ext) => {
            first == "import" || (first == "export" && (code.contains('*') || code.contains('{')))
        }
        _ => code.starts_with("#include"),
    }
}

/// What a compiler makes of a text. A comment is for people in Java and in Kotlin, where one in
/// Python or JavaScript can be for a tool that runs the code. What is there to be read by a test
/// is a text, whatever is in it.
fn code_in<'a>(file: &str, ext: &str, content: &'a str) -> Cow<'a, str> {
    let mut directories = file.split('/').rev().skip(1);
    let is_data = directories.any(|name| matches!(name, "resources" | "testdata" | "fixtures"));
    if is_data || !matches!(ext, "java" | "kt") || can_end_early(content) {
        return Cow::Borrowed(content);
    }
    let code = strip::without_comments(content, ext);
    if !file.ends_with("package-info.java") {
        return Cow::Owned(code);
    }
    // What says here that nothing is null is for the compiler and for tools, and an import is
    // there for it. A framework can look for anything else.
    let is_for_tools = |line: &str| {
        let name = line.strip_prefix('@').unwrap_or("");
        let is_alone = line.find(';') == Some(line.len().saturating_sub(1));
        NULL_MARKS.contains(&name.rsplit('.').next().unwrap_or(name))
            || is_alone && (line.starts_with("package ") || line.starts_with("import "))
    };
    let mut lines = code.lines().map(str::trim);
    let has_more = lines.any(|line| !line.is_empty() && !is_for_tools(line));
    Cow::Owned(if has_more { code } else { String::new() })
}

/// Whether a comment in this can end where it does not look like that. Java takes a carriage return
/// alone for the end of a line, and an escape of four digits is there the character that it
/// stands for, in a comment too.
fn can_end_early(content: &str) -> bool {
    let is_lone = |(at, _): (usize, &str)| !content[at + 1..].starts_with('\n');
    let is_of_a_mark = |(at, _): (usize, &str)| {
        let code = content[at + 1..].trim_start_matches('u');
        let code = code.strip_prefix("00");
        code.is_some_and(|code| code.starts_with(|c: char| ('0'..='7').contains(&c)))
    };
    content.match_indices('\r').any(is_lone) || content.match_indices("\\u").any(is_of_a_mark)
}

/// What a package is marked with to say what can be null.
const NULL_MARKS: [&str; 5] = [
    "NonNullApi",
    "NonNullFields",
    "NullMarked",
    "NullUnmarked",
    "ParametersAreNonnullByDefault",
];

/// The names on a line, without the words that say what kind of line it is.
fn words_of(line: &str) -> impl Iterator<Item = &str> {
    let words = line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
    words.filter(|word| !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()))
}

const NOT_NAMES: &[&str] = &[
    "import", "from", "use", "pub", "crate", "self", "super", "as", "static", "export", "type",
    "include", "default", "impl", "for", "dyn", "where", "mod", "extern", "in",
];

fn names_on(line: &str) -> impl Iterator<Item = String> {
    words_of(line)
        .filter(|word| !NOT_NAMES.contains(word))
        .map(str::to_string)
}

/// The lines of `these` that `those` has not, as often as they are there.
fn not_in<'a>(
    these: impl Iterator<Item = (usize, &'a str)>,
    those: impl Iterator<Item = (usize, &'a str)>,
) -> Vec<usize> {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for (_, text) in those {
        *left.entry(text).or_default() += 1;
    }
    let mut missing = Vec::new();
    for (line, text) in these {
        match left.get_mut(text) {
            Some(n) if *n > 0 => *n -= 1,
            _ => missing.push(line),
        }
    }
    missing
}

impl AstIndex {
    /// What is different between two texts of a file, or `None` for a language that there is
    /// no parser for. `others` are the files that came or went with it, by their paths.
    pub fn file_change(
        file: &str,
        before: Option<&str>,
        after: Option<&str>,
        others: &[&str],
    ) -> Option<FileChange> {
        let ext = Self::extension_of(file);
        if !Self::indexed_extensions().any(|known| known == ext) {
            return None;
        }
        let text = |text: Option<&str>| text.map_or(0, |text| text.trim().len());
        let has_text = text(before) + text(after) > 0;
        let was = code_in(file, ext, before.unwrap_or(""));
        let is = code_in(file, ext, after.unwrap_or(""));
        fn lines(code: &str) -> impl Iterator<Item = &str> {
            let lines = code.lines().map(str::trim_end);
            lines.filter(|line| !line.is_empty())
        }
        if has_text && lines(&was).eq(lines(&is)) {
            return Some(FileChange {
                is_for_people: true,
                ..FileChange::default()
            });
        }
        let (was, is) = (Parts::of(file, ext, &was), Parts::of(file, ext, &is));
        let mut change = FileChange {
            gone: was
                .own
                .keys()
                .filter(|key| !is.own.contains_key(*key))
                .cloned()
                .collect(),
            ..FileChange::default()
        };
        let other = is
            .own
            .iter()
            .filter(|(key, own)| was.own.get(*key) != Some(own));
        change.now = other.map(|(key, _)| key.clone()).collect();
        if before.is_none() || after.is_none() {
            // All of it came or went, and there is nobody else to ask.
            let mut code = is.code().chain(was.code());
            change.loose = code.next().map(|line| line.trim().to_string());
            return Some(change);
        }

        // Code outside of a symbol runs in the order it is written in.
        let (code_was, code_is): (Vec<&str>, Vec<&str>) =
            (was.code().collect(), is.code().collect());
        if code_was != code_is {
            let first = code_was.iter().zip(&code_is).position(|(a, b)| a != b);
            let first = first.unwrap_or(code_was.len().min(code_is.len()));
            let line = code_is.get(first).or(code_was.get(first));
            return Some(change.all_of(&is, line.unwrap_or(&"")));
        }

        for key in &change.now {
            let (Some(was), Some(is)) = (was.methods(key), is.methods(key)) else {
                continue;
            };
            let is_same = was
                .iter()
                .map(|(head, _)| head)
                .eq(is.iter().map(|(head, _)| head));
            if is_same && !was.is_empty() {
                let lines = was.into_iter().map(|(_, lines)| lines).collect();
                change.bodies.insert(key.clone(), lines);
            }
        }

        fn rest<'p>(parts: &'p Parts<'_>) -> impl Iterator<Item = (usize, &'p str)> {
            let rest = parts.loose.iter().enumerate();
            let rest = rest.filter(|(_, (_, kind))| !matches!(kind, Loose::Code | Loose::Closing));
            rest.map(|(at, (line, _))| (at, parts.raw[*line].trim()))
        }
        let came = not_in(rest(&is), rest(&was));
        let went = not_in(rest(&was), rest(&is));
        for (parts, lines) in [(&is, came), (&was, went)] {
            let mut seen = HashSet::new();
            for at in lines {
                let (line, kind) = parts.loose[at];
                let text = parts.raw[line].trim();
                let first = match kind {
                    Loose::Import(first) => first,
                    _ => {
                        change
                            .names
                            .push((names_on(text).collect(), text.to_string()));
                        continue;
                    }
                };
                let head = parts.raw[first].trim();
                let does_something = ext == "go" && text.starts_with("_ ");
                if matches!(ext, "rs" | "go") && !does_something {
                    change.resolved = true;
                    continue;
                }
                // Its first line says where all of it is from.
                let of_all = parts
                    .loose
                    .iter()
                    .filter(|(_, kind)| *kind == Loose::Import(first));
                let names: BTreeSet<String> = if line == first {
                    if !seen.insert(first) {
                        continue;
                    }
                    of_all
                        .flat_map(|(line, _)| names_on(parts.raw[*line]))
                        .collect()
                } else {
                    names_on(text).collect()
                };
                let is_all = head.contains('*');
                let stem = |path: &&str| {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    name.split('.').next().unwrap_or(name).to_string()
                };
                if is_all && others.iter().any(|path| names.contains(&stem(path))) {
                    continue;
                }
                let mut users = is.that_mention(&names);
                users.extend(was.that_mention(&names));
                let for_others = head.starts_with("export") || file.ends_with("__init__.py");
                if users.is_empty() || for_others {
                    change.names.push((names, text.to_string()));
                }
                for user in users {
                    change.bodies.remove(&user);
                    if is.own.contains_key(&user) {
                        change.now.insert(user);
                    }
                }
            }
        }
        Some(change)
    }

    /// The symbols that a text declares, each with its first and its last line, counted from
    /// one.
    pub fn declared_in(file: &str, content: &str) -> Vec<(String, (usize, usize))> {
        let parts = Parts::of(file, Self::extension_of(file), content);
        parts.keys.into_iter().zip(parts.lines).collect()
    }

    /// The symbols of a file that these lines of it, counted from one, belong to. A line that
    /// is in none of them stands for all.
    pub fn symbols_on_lines(file: &str, content: &str, lines: &[usize]) -> BTreeSet<String> {
        let parts = Parts::of(file, Self::extension_of(file), content);
        let mut found = BTreeSet::new();
        for line in lines {
            match parts.of_line.get(line.wrapping_sub(1)).map(Vec::as_slice) {
                Some([]) | None => return parts.own.into_keys().collect(),
                Some(symbols) => found.extend(symbols.iter().map(|i| parts.keys[*i].clone())),
            }
        }
        found
    }
}

impl FileChange {
    /// The same with everything in the file, because of one line.
    fn all_of(mut self, is: &Parts<'_>, line: &str) -> Self {
        self.now = is.own.keys().cloned().collect();
        self.loose = Some(line.trim().to_string());
        self
    }
}
