//! Which types the strings of a Java, Kotlin or Scala file name.
//!
//! `Class.forName("a.Gate")` and `@MethodSource("a.Gate#cases")` load one, and a string in
//! which a class file is written calls it. So each that has a path of a type in it leads
//! there, but for those of which the file shows that nothing is loaded by them: what is said
//! in an annotation for people or for the compiler, and what a name is only compared with.

use crate::AstIndex;
use crate::jvm_names::{Language, STRING};
use crate::jvm_uses::{Import, MOST_PARTS, Reading, in_name, is_upper};
use crate::tokens::{Kind, Text};
use std::collections::{HashMap, HashSet};

/// The annotations of VibeTags. Each of the 44 has the retention SOURCE, from the first
/// version to 1.5.0.
const FOR_THE_COMPILER: &str = "se.deversity.vibetags.annotations.";
/// Those of which nothing loads what they say: SpotBugs reads the first in the class file, and
/// the others are for the report of the tests.
const FOR_PEOPLE: [&str; 3] = [
    "edu.umd.cs.findbugs.annotations.SuppressFBWarnings",
    "org.junit.jupiter.api.Disabled",
    "org.junit.jupiter.api.DisplayName",
];
const COMPARES: [&str; 6] = [
    "contains",
    "contentEquals",
    "endsWith",
    "equals",
    "equalsIgnoreCase",
    "startsWith",
];
/// What says no more of a string or a list than how long it is.
const MEASURES: [&str; 3] = ["isEmpty", "length", "size"];
/// With one of these in a word of the file, a name can be loaded once it was compared.
const LOADS: [&str; 7] = [
    "defineclass",
    "findclass",
    "forname",
    "load",
    "lookup",
    "newinstance",
    "resource",
];
/// What makes a list of strings, and what type one has.
const OF_A_LIST: [&str; 10] = [
    "Arrays", "List", "Set", "String", "arrayOf", "asList", "listOf", "new", "of", "setOf",
];

/// The types that the strings of a file name, with where each string is: `a.Gate`, and
/// `a/Gate` or `La/Gate;` as bytecode has it, wherever that is in a string. A type without
/// its package is one where it is put together with something, as in `ROOT + "Gate"`. Any
/// other word in a string is a word.
pub(crate) fn named_in_strings(
    text: &Text,
    imports: &[Import],
    reading: Reading,
) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (i, token) in text.tokens.iter().enumerate() {
        if token.kind != Kind::Literal {
            continue;
        }
        let raw = &text.raw[token.start..token.end];
        let in_path = |c: &char| in_name(*c) || matches!(c, '.' | '/' | '$');
        for path in raw.split(|c| !in_path(c)).filter(|path| !path.is_empty()) {
            let is_all = path.len() + 2 == raw.len() && !path.ends_with(&['.']);
            let path: String = path.iter().collect();
            let is_descriptor = path.contains('/');
            let path = path.replace(['/', '$'], ".");
            let path = path.trim_matches('.');
            let parts = path.split('.').count();
            if parts > MOST_PARTS || path.len() > AstIndex::LONGEST_NAME {
                continue;
            }
            if parts == 1 {
                let is_added = i > 0 && text.tokens[i - 1].kind == Kind::Mark('+');
                if is_all && is_added && is_upper(path) {
                    found.push((i, format!("{STRING}{path}")));
                }
            } else if path.split('.').skip(1).any(is_upper) {
                found.push((i, format!("{STRING}{path}")));
                // Of `(ILa/Gate;)V` this has `ILa/Gate`.
                if is_descriptor && let Some(start) = path.find('L') {
                    found.push((i, format!("{STRING}{}", &path[start + 1..])));
                }
            }
        }
    }
    if !found.is_empty() {
        let nothing = Strings::of(text, reading).that_load_nothing(imports);
        found.retain(|(i, _)| !nothing.contains(i));
    }
    let start = |(i, name): (usize, String)| (text.tokens[i].start, name);
    found.into_iter().map(start).collect()
}

/// A constant that only its file can use, with the strings that are its value.
struct Constant {
    /// Where its name is declared.
    at: usize,
    is_list: bool,
    strings: Vec<usize>,
}

struct Strings<'a> {
    text: &'a Text,
    reading: Reading,
    /// For each token the bracket that it is in.
    around: Vec<Option<usize>>,
    /// For each token that closes a bracket, the one that opens it.
    opens: HashMap<usize, usize>,
    /// Where each word is.
    words: HashMap<String, Vec<usize>>,
}

impl<'a> Strings<'a> {
    fn of(text: &'a Text, reading: Reading) -> Self {
        let mut around = Vec::with_capacity(text.tokens.len());
        let mut opens = HashMap::new();
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut words: HashMap<String, Vec<usize>> = HashMap::new();
        for i in 0..text.tokens.len() {
            while open.last().is_some_and(|(_, close)| *close <= i) {
                open.pop();
            }
            around.push(open.last().map(|(open, _)| *open));
            if let Some(close) = text.closes[i] {
                opens.insert(close, i);
                open.push((i, close));
            }
            if let Some(word) = text.word(i) {
                words.entry(word).or_default().push(i);
            }
        }
        Self {
            text,
            reading,
            around,
            opens,
            words,
        }
    }

    /// The strings by which nothing is loaded, by their tokens.
    fn that_load_nothing(&self, imports: &[Import]) -> HashSet<usize> {
        let mut found = self.in_annotations(imports);
        let loads = |word: &String| {
            let word = word.to_lowercase();
            LOADS.iter().any(|loads| word.contains(loads))
        };
        // A test compares with what has just run, and that is a reason to run it.
        if self.reading.in_test_file
            || self.reading.language == Language::Scala
            || self.words.keys().any(loads)
        {
            return found;
        }
        let is_string = |i: &usize| self.text.kind(*i) == Some(Kind::Literal);
        let strings = (0..self.text.tokens.len()).filter(is_string);
        found.extend(strings.filter(|i| self.is_compared(*i, *i + 1)));

        let in_strings = self.in_templates();
        let mut constants: HashMap<String, Vec<Constant>> = HashMap::new();
        for i in self.words.get("private").into_iter().flatten() {
            if let Some((name, constant)) = self.constant(*i)
                && !in_strings.contains(&name)
            {
                constants.entry(name).or_default().push(constant);
            }
        }
        for (name, all) in constants {
            let is_list = all[0].is_list;
            // They are in the order of the file, and there can be as many as it has classes.
            let is_compared = |i: &usize| {
                all.binary_search_by_key(i, |one| one.at).is_ok()
                    || match is_list {
                        true => self.is_looked_through(*i, &in_strings),
                        false => self.is_only_compared(*i),
                    }
            };
            // Two classes of a file can each have one.
            if all.iter().all(|one| one.is_list == is_list)
                && self.words[&name].iter().all(is_compared)
            {
                found.extend(all.into_iter().flat_map(|one| one.strings));
            }
        }
        found
    }

    /// The strings that an annotation has which nothing reads to load something.
    fn in_annotations(&self, imports: &[Import]) -> HashSet<usize> {
        let is_known = |path: &str| {
            let of_vibetags = path.strip_prefix(FOR_THE_COMPILER);
            of_vibetags.is_some_and(|name| !name.contains('.')) || FOR_PEOPLE.contains(&path)
        };
        let known = imports.iter().filter(|import| is_known(&import.path));
        let known: HashSet<&str> = known.filter_map(|import| import.name.as_deref()).collect();
        let text = self.text;
        let mut found = HashSet::new();
        let mut end = 0;
        for i in 0..text.tokens.len() {
            if i < end {
                if text.kind(i) == Some(Kind::Literal) {
                    found.insert(i);
                }
                continue;
            }
            if !text.is(i, '@') {
                continue;
            }
            // `@field:Name` in Kotlin.
            let mut at = if text.is(i + 2, ':') { i + 3 } else { i + 1 };
            let Some(mut path) = text.word(at) else {
                continue;
            };
            for _ in 1..MOST_PARTS {
                let Some(word) = text.word(at + 2).filter(|_| text.is(at + 1, '.')) else {
                    break;
                };
                path = format!("{path}.{word}");
                at += 2;
            }
            if text.is(at + 1, '(') && (known.contains(path.as_str()) || is_known(&path)) {
                end = text.closes[at + 1].unwrap_or(0);
            }
        }
        found
    }

    /// The names that are written in the strings of Kotlin, as in `"$ROOT.Gate"`.
    fn in_templates(&self) -> HashSet<String> {
        let mut found = HashSet::new();
        for token in self.text.tokens.iter() {
            let raw = &self.text.raw[token.start..token.end];
            if token.kind == Kind::Literal
                && self.reading.language != Language::Java
                && raw.contains(&'$')
            {
                let names = raw.split(|c| !in_name(*c)).filter(|name| !name.is_empty());
                found.extend(names.map(|name| name.iter().collect::<String>()));
            }
        }
        found
    }

    /// The constant that `private` at `i` declares: `private static final String[] ALL = {"a.B"};`
    /// or `private val all = listOf("a.B")`. Nothing where a framework can give it a value.
    fn constant(&self, i: usize) -> Option<(String, Constant)> {
        let text = self.text;
        let is_java = self.reading.language == Language::Java;
        if !self.is_first(i) {
            return None;
        }
        let mut at = i + 1;
        let mut is_final = false;
        while ["static", "final", "const", "val"]
            .iter()
            .any(|word| text.is_word(at, word))
        {
            is_final |= !text.is_word(at, "static") && !text.is_word(at, "const");
            at += 1;
        }
        if !is_final {
            return None;
        }
        let of_a_list = |i: usize| OF_A_LIST.iter().any(|word| text.is_word(i, word));
        let mut is_list = false;
        // The type of a list, `String[]` or `List<String>`, and the token after it.
        let mut past_type = |mut at: usize| {
            if !of_a_list(at) {
                return None;
            }
            is_list |= !text.is_word(at, "String");
            at += 1;
            if text.is(at, '<') {
                at = text.past_angle(at)?;
            }
            while text.is(at, '[') && text.is(at + 1, ']') {
                is_list = true;
                at += 2;
            }
            Some(at)
        };
        if is_java {
            at = past_type(at)?;
        }
        let (name, declared) = (text.name(at)?, at);
        at += 1;
        if !is_java && text.is(at, ':') {
            at = past_type(at + 1)?;
        }
        if !text.is(at, '=') {
            return None;
        }
        let mut strings = Vec::new();
        let mut is_one = true;
        for i in at + 1.. {
            match text.kind(i)? {
                Kind::Literal => strings.push(i),
                Kind::Mark(';') => break,
                // In Kotlin the line ends it, unless the next one goes on.
                kind if !is_java && i > at + 1 && text.is_fresh(i) && self.is_after(i, at) => {
                    match kind {
                        Kind::Mark('.' | '?' | ':') => return None,
                        _ => break,
                    }
                }
                Kind::Mark('(' | ')' | '{' | '}' | '[' | ']' | ',' | '.') => is_one = false,
                Kind::Word if of_a_list(i) => is_one = false,
                _ => return None,
            }
        }
        let is_list = is_list || !is_one;
        if strings.is_empty() || (is_list && is_one) || (!is_list && strings.len() > 1) {
            return None;
        }
        let constant = Constant {
            at: declared,
            is_list,
            strings,
        };
        Some((name, constant))
    }

    /// Whether token `i` is in no bracket that opened since `from`.
    fn is_after(&self, i: usize, from: usize) -> bool {
        self.around[i].is_none_or(|open| open < from)
    }

    /// Whether a declaration starts at `i`, with no annotation in front of it.
    fn is_first(&self, i: usize) -> bool {
        let text = self.text;
        let Some(before) = i.checked_sub(1) else {
            return true;
        };
        if matches!(text.kind(before), Some(Kind::Mark(';' | '{' | '}'))) {
            return true;
        }
        if self.reading.language == Language::Java || !text.is_fresh(i) {
            return false;
        }
        // `@Value("x")` or `@field:Value` on the line above it.
        let name = match self.opens.get(&before) {
            Some(open) => open.checked_sub(1),
            None => Some(before),
        };
        let Some(first) = name.map(|name| self.path_from(name)) else {
            return true;
        };
        let is_mark = |back: usize, mark: char| first >= back && text.is(first - back, mark);
        !is_mark(1, '@') && !(is_mark(1, ':') && is_mark(3, '@'))
    }

    /// Where the path starts that ends with the word at `i`.
    fn path_from(&self, mut i: usize) -> usize {
        for _ in 1..MOST_PARTS {
            let is_in_path = i >= 2 && self.text.is(i - 1, '.');
            if !is_in_path || self.text.kind(i - 2) != Some(Kind::Word) {
                break;
            }
            i -= 2;
        }
        i
    }

    fn is_one_of(&self, i: usize, words: &[&str]) -> bool {
        words.iter().any(|word| self.text.is_word(i, word))
    }

    /// Whether the string or the path of a constant from token `from` up to `to` is compared
    /// with something, and nothing else.
    fn is_compared(&self, from: usize, to: usize) -> bool {
        let text = self.text;
        if text.is(to, '.') && text.is(to + 2, '(') {
            return self.is_one_of(to + 1, &COMPARES) || self.is_one_of(to + 1, &MEASURES);
        }
        let Some(before) = from.checked_sub(1) else {
            return false;
        };
        // `name.startsWith("a.Gate", 2)`
        let is_argument = self.around[from].is_some_and(|open| {
            let is_whole = (before == open || text.is(before, ','))
                && (text.is(to, ',') || text.closes[open] == Some(to));
            is_whole && open >= 2 && text.is(open - 2, '.') && self.is_one_of(open - 1, &COMPARES)
        });
        let is_equals = |i: usize| (text.is(i, '=') || text.is(i, '!')) && text.is(i + 1, '=');
        // `name == "a.Gate"`
        let ends = matches!(
            text.kind(to),
            None | Some(Kind::Arrow | Kind::Mark(')' | '&' | '|' | ',' | ';' | '}'))
        ) || (text.is_fresh(to) && !text.is(to, '+') && !text.is(to, '.'));
        let starts = matches!(text.kind(before), Some(Kind::Mark('(' | '&' | '|')))
            || self.is_one_of(before, &["return"]);
        is_argument || (before >= 1 && is_equals(before - 1) && ends) || (is_equals(to) && starts)
    }

    /// Whether that goes for the name at token `i`, with what is in front of it.
    fn is_only_compared(&self, i: usize) -> bool {
        let from = self.path_from(i);
        let is_path = from == 0 || !self.text.is(from - 1, '.');
        self.text.step() && is_path && self.is_compared(from, i + 1)
    }

    /// Whether the list with its name at token `i` is asked for a string, or gone through by a
    /// loop that compares each.
    fn is_looked_through(&self, i: usize, in_strings: &HashSet<String>) -> bool {
        let text = self.text;
        if text.is(i + 1, '.') {
            return self.is_one_of(i + 2, &["contains"]) || self.is_one_of(i + 2, &MEASURES);
        }
        let from = self.path_from(i);
        let Some(open) = self.around[i].filter(|open| *open > 0 && from > open + 2) else {
            return false;
        };
        let is_loop = text.is_word(open - 1, "for") && text.closes[open] == Some(i + 1);
        let is_each = text.is(from - 1, ':') || text.is_word(from - 1, "in");
        let Some(each) = text.word(from - 2).filter(|_| is_loop && is_each) else {
            return false;
        };
        // Without braces it is looked at up to the end of the block that the loop is in.
        let block = match text.is(i + 2, '{') {
            true => Some(i + 2),
            false => self.around[open],
        };
        let end = block.map_or(Some(text.tokens.len()), |block| text.closes[block]);
        let Some(end) = end.filter(|_| !in_strings.contains(&each)) else {
            return false;
        };
        let uses = &self.words[&each];
        let uses = &uses[uses.partition_point(|at| *at < i)..];
        let mut uses = uses.iter().take_while(|at| **at < end);
        uses.all(|at| self.is_only_compared(*at))
    }
}
