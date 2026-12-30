//! What code says by name, read from its words and not from a parse of it.
//!
//! Two changes can be merged line by line and still not belong together: one renames a
//! variable, and the other uses it on a line of its own. The words are enough to see that,
//! in every language that is read here.

use axiom_ast::AstIndex;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

/// How far to look from a word for what it is a part of. A line that somebody made to be slow
/// is given up on.
const NEAR: usize = 200;

/// Words that name nothing. A type that every language has is one of them.
static RESERVED: LazyLock<HashSet<&str>> =
    LazyLock::new(|| RESERVED_WORDS.split_ascii_whitespace().collect());

const RESERVED_WORDS: &str = " abstract and as assert async auto await bool boolean break byte case catch char class \
const constexpr continue crate def default defer del delete do double dyn elif else enum except export extends extern \
f32 f64 false False final finally float fn for from fun func function global go goto i128 i16 i32 i64 i8 if impl \
implements import in instanceof int interface is isize lambda let long loop match mod mut namespace new nil None \
nonlocal not null of operator or override package pass private protected pub public raise range readonly ref return \
self Self short signed sizeof static str string struct super suspend switch template this throw throws trait True true \
try type typeof u128 u16 u32 u64 u8 undefined union unsafe unsigned use usize using val var void volatile when where \
while with yield ";

/// After these comes a value, and never the name of what is declared.
const BEFORE_A_VALUE: &str =
    " and assert await case else in is new not or raise return throw yield ";

fn is_in(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|one| one == word)
}

fn is_script(ext: &str) -> bool {
    ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"].contains(&ext)
}

fn is_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
}

fn is_name(word: &str) -> bool {
    is_word(word) && word != "_" && !RESERVED.contains(word)
}

/// A word or a sign of some code.
struct Word<'a> {
    text: &'a str,
    line: usize,
    is_name: bool,
}

struct Words<'a>(Vec<Word<'a>>);

impl<'a> Words<'a> {
    fn of(code: &'a str) -> Self {
        const SIGNS: &[&str] = &[
            "::", "->", "=>", "==", ":=", "<=", ">=", "!=", "?.", "+=", "-=",
        ];
        let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let mut words = Vec::new();
        for (line, mut rest) in code.lines().enumerate() {
            while let Some(first) = rest.chars().next() {
                let long = if is_part(first) {
                    rest.find(|c| !is_part(c)).unwrap_or(rest.len())
                } else if SIGNS.iter().any(|sign| rest.starts_with(sign)) {
                    2
                } else {
                    first.len_utf8()
                };
                if !first.is_whitespace() {
                    let text = &rest[..long];
                    let is_name = is_name(text);
                    words.push(Word {
                        text,
                        line,
                        is_name,
                    });
                }
                rest = &rest[long..];
            }
        }
        Self(words)
    }

    fn at(&self, i: usize) -> &'a str {
        self.0.get(i).map_or("", |word| word.text)
    }

    /// The word this many before `i`.
    fn back(&self, i: usize, by: usize) -> &'a str {
        i.checked_sub(by).map_or("", |i| self.at(i))
    }

    /// Whether the word at `i` says something of its own, and is not a part of something else.
    fn stands_alone(&self, i: usize) -> bool {
        let is_name = self.0.get(i).is_some_and(|word| word.is_name);
        is_name && ![".", "::", "->", "?."].contains(&self.back(i, 1))
    }

    /// The names from `i` on, up to the first sign that `ends` it.
    fn names_until(&self, i: usize, ends: impl Fn(&str, i32) -> bool) -> Vec<&'a str> {
        let found = self.found_until(i, ends).into_iter();
        found.map(|at| self.at(at)).collect()
    }

    /// Where those names are.
    fn found_until(&self, i: usize, ends: impl Fn(&str, i32) -> bool) -> Vec<usize> {
        let mut depth = 0;
        let mut names = Vec::new();
        for at in i..self.0.len().min(i + NEAR) {
            let word = self.at(at);
            if ends(word, depth) {
                break;
            }
            match word {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                // What is after a colon is its type.
                _ if self.stands_alone(at) && self.back(at, 1) != ":" => names.push(at),
                _ => {}
            }
        }
        names
    }

    /// The names right before `i`: one, or several with commas or in brackets.
    fn names_before(&self, i: usize) -> Vec<&'a str> {
        let mut names = Vec::new();
        let mut depth = 0;
        for by in 1..=NEAR.min(i) {
            let Word {
                text: word,
                line,
                is_name,
            } = self.0[i - by];
            // On its own line: a colon at the end of the one before opens a block.
            let is_type = i > by && self.0[i - by - 1].line == line && self.at(i - by - 1) == ":";
            match word {
                ")" | "]" => depth += 1,
                "(" | "[" if depth > 0 => depth -= 1,
                "," => {}
                // Two words beside each other are not a list, except where types are said.
                _ if is_name && (depth > 0 || self.back(i, by - 1) == "," || by == 1) => {
                    if !is_type {
                        names.push(word);
                    }
                }
                _ if depth > 0 => {}
                _ => break,
            }
        }
        names
    }

    /// Whether the word at `i` is one that a type is written before, as in Java and in C.
    fn has_a_type(&self, i: usize) -> bool {
        let before = self.back(i, 1);
        let ends_a_list = || {
            let mut depth = 0;
            for by in 1..=NEAR.min(i) {
                match self.back(i, by) {
                    ">" => depth += 1,
                    "<" if depth == 1 => return is_word(self.back(i, by + 1)),
                    "<" => depth -= 1,
                    "," | "." | "?" | "[" | "]" | "&" | "*" | "::" => {}
                    word if is_word(word) => {}
                    _ => return false,
                }
            }
            false
        };
        match before {
            "]" => self.back(i, 2) == "[",
            "*" | "&" => is_word(self.back(i, 2)) && !is_in(BEFORE_A_VALUE, self.back(i, 2)),
            ">" => ends_a_list(),
            _ => is_word(before) && !is_in(BEFORE_A_VALUE, before),
        }
    }

    /// Whether what is before the colon at `i` is the name of a parameter.
    fn is_parameter(&self, i: usize) -> bool {
        let by = if self.back(i, 1) == "?" { 2 } else { 1 };
        let starts = [
            "(",
            ",",
            "mut",
            "private",
            "protected",
            "public",
            "readonly",
        ];
        i > by && self.stands_alone(i - by) && starts.contains(&self.back(i, by + 1))
    }

    /// The names that this code gives to something: variables and parameters.
    fn given(&self, ext: &str) -> BTreeSet<&'a str> {
        let is_python = ext == "py";
        let mut given = BTreeSet::new();
        let mut inside: Vec<&str> = Vec::new();
        for i in 0..self.0.len() {
            let Word {
                text: word, line, ..
            } = self.0[i];
            let is_typed = |name: usize| self.stands_alone(name) && self.has_a_type(name);
            match word {
                "(" | "[" | "{" => inside.push(word),
                ")" | "]" | "}" => drop(inside.pop()),
                _ => {}
            }
            match word {
                "let" | "const" | "var" | "val" | "for" => {
                    given.extend(self.names_until(i + 1, |word, depth| {
                        ["=", ":=", "in", "of", ";"].contains(&word) || (word == ":" && depth < 1)
                    }))
                }
                "def" | "fn" | "fun" | "func" | "function" | "lambda" => {
                    given.extend(self.names_until(i + 1, |word, depth| {
                        word == ";" || (depth < 1 && ["{", ":", "=", "->", "=>"].contains(&word))
                    }));
                }
                "=>" | "->" | ":=" => given.extend(self.names_before(i)),
                "as" if self.stands_alone(i + 1) => {
                    given.insert(self.at(i + 1));
                }
                // Between two of them: what a closure of Rust is given.
                "|" => {
                    let is_part = |word: &str| {
                        is_word(word) || [",", "&", "(", ")", ":", "::", "<", ">"].contains(&word)
                    };
                    let ends =
                        (i + 1..self.0.len().min(i + NEAR)).find(|at| !is_part(self.at(*at)));
                    if ends.is_some_and(|at| self.at(at) == "|") {
                        given.extend(self.names_until(i + 1, |word, _| word == "|"));
                    }
                }
                "=" if is_python => {
                    // Not an argument of a call, and not made from what it was.
                    let names = self.names_before(i);
                    let after = self.0[i + 1..].iter().take(NEAR);
                    let after: Vec<&str> = after
                        .take_while(|word| word.line == line)
                        .map(|word| word.text)
                        .collect();
                    let is_new = |name: &&&str| inside.is_empty() && !after.contains(*name);
                    given.extend(names.iter().filter(is_new));
                }
                // A parameter with its type after it, which can be one that may be left out.
                ":" if inside.last() == Some(&"(") && self.is_parameter(i) => {
                    let by = if self.back(i, 1) == "?" { 2 } else { 1 };
                    given.insert(self.back(i, by));
                }
                "=" | ";" | "," | ")" | ":" if !is_python && i > 0 && is_typed(i - 1) => {
                    given.insert(self.at(i - 1));
                }
                _ => {}
            }
        }
        given
    }

    /// The variables that a statement of this code declares, by name and by the block that
    /// they are in: where the line of each starts, and whether the language lets another one follow it there.
    /// What a loop, a condition or a function declares is in a block of its own.
    fn declared(&self, ext: &str) -> BTreeMap<(&'a str, usize), Vec<(usize, bool)>> {
        let (is_rust, is_python, is_script) = (ext == "rs", ext == "py", is_script(ext));
        // Here it is said by the type, and in the others by a word.
        let is_typed = ["java", "c", "cc", "cpp", "cxx", "h", "hpp"].contains(&ext);
        let mut declared: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut inside: Vec<(&str, usize)> = Vec::new();
        let (mut starts, mut function) = (0, 0);
        for i in 0..self.0.len() {
            let Word {
                text: word, line, ..
            } = self.0[i];
            if i > 0 && self.0[i - 1].line != line {
                starts = i;
            }
            match word {
                "(" | "[" | "{" => inside.push((word, i)),
                ")" | "]" | "}" => drop(inside.pop()),
                "def" => function = i,
                _ => {}
            }
            let block = match inside.last() {
                _ if is_python => function,
                Some(("{", at)) => *at,
                Some(_) => continue,
                None => 0,
            };
            let first = self.at(starts).trim_start_matches('}');
            if ["if", "for", "while", "switch", "case", "select", "else"].contains(&first) {
                continue;
            }
            let is_at_an_end = |at: usize| self.stands_alone(at) && self.has_a_type(at);
            let names = match word {
                "let" | "const" | "var" | "val" if !is_python => {
                    let found = self.found_until(i + 1, |word, depth| {
                        ["=", ";"].contains(&word) || (word == ":" && depth < 1)
                    });
                    let is_one = |at: &usize| {
                        let is_first = *at == i + 1 || self.back(*at, 1) == "mut";
                        let is_listed = ["(", "[", "{", ","].contains(&self.back(*at, 1));
                        let word = self.at(*at);
                        let is_kind = is_rust && word.starts_with(char::is_uppercase);
                        self.0[*at].line == line
                            && (is_first || is_listed)
                            && !is_kind
                            && self.at(*at + 1) != ":"
                            || (is_first && self.at(*at + 1) == ":")
                    };
                    let found = found.into_iter().filter(is_one);
                    found.map(|at| self.at(at)).collect()
                }
                ":=" => self.names_before(i),
                "=" if is_python && inside.is_empty() && i > 0 && self.stands_alone(i - 1) => {
                    let after = self.0[i + 1..].iter().take(NEAR);
                    let after: Vec<&str> = after
                        .take_while(|word| word.line == line)
                        .map(|word| word.text)
                        .collect();
                    let names = self.names_before(i).into_iter();
                    names.filter(|name| !after.contains(name)).collect()
                }
                "=" | ";" if is_typed && i > 0 && is_at_an_end(i - 1) => vec![self.at(i - 1)],
                _ => continue,
            };
            // `x, err := ..` declares only what is not there yet.
            if word == ":=" && names.len() > 1 {
                continue;
            }
            let may_repeat = is_rust || is_python || (is_script && word == "var");
            for name in names {
                let all = declared.entry((name, block)).or_default();
                all.push((starts, may_repeat));
            }
        }
        declared
    }

    /// The words of the line that has the word at `i`.
    fn line_of(&self, i: usize) -> Vec<&'a str> {
        let line = self.0[i].line;
        let from = self.0.partition_point(|word| word.line < line);
        let words = self.0[from..].iter().take_while(|word| word.line == line);
        words.map(|word| word.text).collect()
    }

    /// How often `name` is used between two words.
    fn uses(&self, name: &str, between: std::ops::Range<usize>) -> usize {
        let used = between.filter(|i| self.at(*i) == name && self.stands_alone(*i));
        used.count()
    }

    /// The names that this code uses, other than as a part of something else.
    fn alone(&self) -> BTreeSet<&'a str> {
        let alone = (0..self.0.len()).filter(|i| self.stands_alone(*i));
        alone.map(|i| self.at(i)).collect()
    }
}

/// The names in the strings of `text` that are put in there: `"{name}"` and `${name}`.
fn put_in_strings(text: &str) -> BTreeSet<&str> {
    let parts = text.split('{').skip(1);
    let names = parts.map(|part| {
        let end = part.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
        &part[..end.unwrap_or(part.len())]
    });
    names.filter(|name| is_name(name)).collect()
}

/// Every name in some code, whatever it is a part of, and those in its strings.
pub(crate) fn names_in(text: &str, ext: &str) -> BTreeSet<String> {
    let code = AstIndex::strip_comments_and_strings(text, ext);
    let words = Words::of(&code).0.into_iter();
    let names = words.filter(|word| word.is_name).map(|word| word.text);
    names
        .chain(put_in_strings(text))
        .map(str::to_string)
        .collect()
}

/// What whoever uses a symbol goes by: its declaration, without what it does or is.
pub(crate) fn promised(signature: &str, kind: &str, ext: &str) -> String {
    let is_value = ["const", "field", "property", "static", "variable"].contains(&kind);
    let (mut depth, mut has_arguments, mut is_quoted, mut before) = (0, false, false, ' ');
    let is_script = is_script(ext);
    // `(a, b) => ..`, `a => ..` or `function (a) ..`, and not what a call returns.
    let is_function = |value: &str| {
        let value = value.trim_start();
        let value = value.strip_prefix("async").unwrap_or(value).trim_start();
        let named = value.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$');
        value.starts_with(['(', '<'])
            || value.starts_with("function")
            || named.trim_start().starts_with("=>")
    };
    let end = signature.char_indices().find(|(at, c)| {
        let last = std::mem::replace(&mut before, *c);
        if *c == '"' && last != '\\' {
            is_quoted = !is_quoted;
        }
        if is_quoted {
            return false;
        }
        match c {
            '{' | ';' if depth == 0 => return true,
            ':' if depth == 0 && ext == "py" => return true,
            // The arrow of a function too, and not the name that it is given to.
            '=' if depth == 0 && (is_value || has_arguments) => return true,
            '=' if depth == 0 && is_script && !is_function(&signature[at + 1..]) => return true,
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if last == '-' || last == '=' => {}
            ')' | ']' | '}' | '>' => {
                depth = (depth - 1).max(0);
                has_arguments |= *c == ')' && depth == 0;
            }
            _ => {}
        }
        false
    });
    let text = &signature[..end.map_or(signature.len(), |(at, _)| at)];
    // As it is written on one line, so that how it is laid out makes no difference.
    let mut out = String::new();
    for word in text.split_whitespace() {
        let is_apart =
            !out.is_empty() && !out.ends_with(['(', '[']) && !word.starts_with([')', ']']);
        if word.starts_with([')', ']']) && out.ends_with(',') {
            out.pop();
        }
        out.push_str(if is_apart { " " } else { "" });
        out.push_str(word);
    }
    out
}

/// A name that one of two changes takes away and the other goes on using.
#[derive(Debug, PartialEq)]
struct Lost {
    name: String,
    /// Whether the caller's own change took it away, and not one that was made meanwhile.
    by_the_caller: bool,
}

/// A variable or a parameter of `base` that is in only one of the two texts made from it, and
/// that `merged` uses without declaring it.
fn lost_in_merge([base, current, content, merged]: [&str; 4], ext: &str) -> Option<Lost> {
    let strip = |text| AstIndex::strip_comments_and_strings(text, ext);
    let (base, merged_code) = (strip(base), strip(merged));
    let given = Words::of(&base).given(ext);
    if given.is_empty() {
        return None;
    }
    let merged_words = Words::of(&merged_code);
    let mut used = merged_words.alone();
    used.extend(put_in_strings(merged));
    let again = merged_words.given(ext);
    let used: Vec<&str> = given
        .into_iter()
        .filter(|name| used.contains(name) && !again.contains(name))
        .collect();

    [(current, false), (content, true)]
        .into_iter()
        .find_map(|(side, by_the_caller)| {
            let code = strip(side);
            let words = Words::of(&code);
            let has: BTreeSet<&str> = words.0.iter().map(|word| word.text).collect();
            let in_strings = put_in_strings(side);
            let gone = |name: &&&str| !has.contains(**name) && !in_strings.contains(**name);
            used.iter().find(gone).map(|name| Lost {
                name: name.to_string(),
                by_the_caller,
            })
        })
}

/// A variable that both changes to `base` declare, in one block of what they were merged to.
///
/// Where a language lets a second one follow, it is a clash only if something that was written
/// for the first one is after the second and would get that.
fn declared_twice([base, current, content, merged]: [&str; 4], ext: &str) -> Option<String> {
    let code = [base, current, content, merged];
    let code = code.map(|text| AstIndex::strip_comments_and_strings(text, ext));
    let [base, current, content, merged] = code.each_ref().map(|text| Words::of(text));
    let in_merged = merged.declared(ext);
    if in_merged.values().all(|all| all.len() < 2) {
        return None;
    }
    // Of each name: how often it is declared in one block at most, and where it is.
    let by_name = |words: &Words<'_>| {
        let mut names: BTreeMap<String, (usize, Vec<usize>)> = BTreeMap::new();
        for ((name, _), all) in words.declared(ext) {
            let (most, places) = names.entry(name.to_string()).or_default();
            *most = all.len().max(*most);
            places.extend(all.iter().map(|(at, _)| *at));
        }
        names
    };
    let sides = [&base, &current, &content].map(|words| (words, by_name(words)));
    let is_mixed_up = |name: &str, first: usize, second: usize| {
        let line = merged.line_of(first);
        sides[1..].iter().any(|(side, names)| {
            let mut places = names.get(name).into_iter().flat_map(|(_, places)| places);
            let same = places.find(|at| side.line_of(**at) == line);
            // From the declaration on, which is the same line on both sides.
            same.is_some_and(|at| {
                side.uses(name, *at..side.0.len()) > merged.uses(name, first..second)
            })
        })
    };
    let is_new = |name: &str, times: usize| {
        let mut most = sides.iter().filter_map(|(_, names)| names.get(name));
        times > 1 && most.all(|(most, _)| *most < times)
    };
    let twice = in_merged
        .iter()
        .filter(|((name, _), all)| is_new(name, all.len()));
    // Nobody declares this many things twice.
    let twice = twice.take(NEAR).find(|((name, _), all)| {
        all.windows(2).any(|pair| {
            let [(first, _), (second, may_repeat)] = pair else {
                return false;
            };
            !may_repeat || is_mixed_up(name, *first, *second)
        })
    });
    twice.map(|((name, _), _)| name.to_string())
}

/// Why two changes to `base` that were merged without a conflict do not fit together, if they
/// do not: `current` is there already, and `content` is what the caller sent.
pub(crate) fn apart(texts: [&str; 4], ext: &str) -> Option<String> {
    if let Some(Lost {
        name,
        by_the_caller,
    }) = lost_in_merge(texts, ext)
    {
        return Some(if by_the_caller {
            format!("your change takes `{name}` away, and what was added since uses it")
        } else {
            format!("`{name}` is not there any more, and your change adds something that uses it")
        });
    }
    declared_twice(texts, ext).map(|name| {
        format!(
            "your change declares `{name}`, and so does what was added since, in the same block"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first line that differs is what the other change adds.
    fn lost(ext: &str, base: &str, renamed: &str, adds: &str) -> Option<(String, bool)> {
        let merged = |a: &str, b: &str| {
            let (merged, conflicts) = axiom_crdt::merge_statements_3way(base, a, b);
            assert!(!conflicts, "{merged}");
            merged
        };
        let first = lost_in_merge([base, renamed, adds, &merged(renamed, adds)], ext);
        let second = lost_in_merge([base, adds, renamed, &merged(adds, renamed)], ext);
        assert_eq!(
            first.as_ref().map(|l| &l.name),
            second.as_ref().map(|l| &l.name)
        );
        assert!(second.is_none_or(|l| l.by_the_caller));
        first.map(|l| (l.name, l.by_the_caller))
    }

    /// In each language: a function, the name in it that one change replaces, and a line that
    /// the other puts before its last but one.
    const FUNCTIONS: &[(&str, &str, &str, &str)] = &[
        (
            "rs",
            "total",
            "    log(total);",
            "fn f(n: u32) -> u32 {\n    let total = n + 1;\n    step();\n    more();\n    stop();\n    0\n}",
        ),
        (
            "rs",
            "n",
            "    log(\"{n}\");",
            "fn f(n: u32) -> u32 {\n    step();\n    more();\n    stop();\n    0\n}",
        ),
        (
            "rs",
            "one",
            "    log(one);",
            "fn f(all: &[u32]) {\n    for (at, one) in all {\n    step();\n    more();\n    stop();\n    }\n}",
        ),
        (
            "rs",
            "one",
            "    log(one);",
            "fn f(all: X) {\n    if let Some(one) = all {\n    step();\n    more();\n    stop();\n    }\n}",
        ),
        (
            "rs",
            "one",
            "    log(one);",
            "fn f(all: X) {\n    match all { Some(one) => {\n    step();\n    more();\n    stop();\n    }}\n}",
        ),
        (
            "rs",
            "one",
            "    log(one);",
            "fn f(all: X) {\n    all.map(|one| {\n    step();\n    more();\n    stop();\n    });\n}",
        ),
        (
            "py",
            "total",
            "    log(total)",
            "def f(n):\n    total = n + 1\n    step()\n    more()\n    stop()\n    return 0",
        ),
        (
            "py",
            "b",
            "    log(f\"{b}\")",
            "def f(n):\n    a, b = n\n    step()\n    more()\n    stop()\n    return 0",
        ),
        (
            "py",
            "limit",
            "    log(limit)",
            "def f(n, limit=3):\n    step()\n    more()\n    stop()\n    return 0",
        ),
        (
            "py",
            "out",
            "    log(out)",
            "def f(n):\n    with open(n) as out:\n        step()\n    more()\n    stop()\n    return 0",
        ),
        (
            "ts",
            "total",
            "  log(total);",
            "function f(n: number) {\n  const total = n + 1;\n  step();\n  more();\n  stop();\n  return 0;\n}",
        ),
        (
            "ts",
            "b",
            "  log(`${b}`);",
            "function f(n: X) {\n  const { a, b } = n;\n  step();\n  more();\n  stop();\n  return 0;\n}",
        ),
        (
            "ts",
            "by",
            "  log(by);",
            "  open(at: number, by?: X<Y>): void {\n  step();\n  more();\n  stop();\n  }",
        ),
        (
            "js",
            "one",
            "  log(one);",
            "const f = (one, two) => {\n  step();\n  more();\n  stop();\n  return 0;\n}",
        ),
        (
            "java",
            "total",
            "    log(total);",
            "int f(int n) {\n    int total = n + 1;\n    step();\n    more();\n    stop();\n    return 0;\n}",
        ),
        (
            "java",
            "by",
            "    log(by);",
            "int f(Map<String, List<X>> by, int n) {\n    step();\n    more();\n    stop();\n    return 0;\n}",
        ),
        (
            "java",
            "one",
            "    log(one);",
            "int f(List<X> all) {\n    for (X one : all) {\n    step();\n    more();\n    stop();\n    }\n}",
        ),
        (
            "java",
            "e",
            "    log(e);",
            "int f() {\n    try { go(); } catch (IOException e) {\n    step();\n    more();\n    stop();\n    }\n}",
        ),
        (
            "kt",
            "total",
            "    log(total)",
            "fun f(n: Int): Int {\n    val total = n + 1\n    step()\n    more()\n    stop()\n    return 0\n}",
        ),
        (
            "go",
            "err",
            "\tlog(err)",
            "func f(n int) int {\n\tout, err := do(n)\n\tstep()\n\tmore()\n\tstop()\n\treturn 0\n}",
        ),
        (
            "go",
            "by",
            "\tlog(by)",
            "func (g *Gate) f(by int) int {\n\tstep()\n\tmore()\n\tstop()\n\treturn 0\n}",
        ),
        (
            "cpp",
            "total",
            "    log(total);",
            "int f(int n) {\n    std::vector<int> total = n;\n    step();\n    more();\n    stop();\n    return 0;\n}",
        ),
    ];

    fn with_line(base: &str, line: &str) -> String {
        base.replace("stop()", &format!("{}\n    stop()", line.trim()))
    }

    #[test]
    fn a_name_that_one_change_replaces_and_the_other_uses_is_lost() {
        for (ext, name, line, base) in FUNCTIONS {
            let renamed: String = {
                let code = Words::of(base);
                assert!(
                    code.given(ext).contains(name),
                    "{ext}: {base}: {:?}",
                    code.given(ext)
                );
                let is_part = |c: char| c.is_alphanumeric() || c == '_';
                let mut out = String::new();
                for part in base.split_inclusive(|c| !is_part(c)) {
                    let word = part.trim_end_matches(|c| !is_part(c));
                    let to = if word == *name { "renamed" } else { word };
                    out += to;
                    out += &part[word.len()..];
                }
                out
            };
            let found = lost(ext, base, &renamed, &with_line(base, line));
            assert_eq!(found, Some((name.to_string(), false)), "{ext}: {base}");
        }
    }

    #[test]
    fn what_both_leave_alone_or_what_is_declared_again_is_not_lost() {
        for (ext, name, line, base) in FUNCTIONS {
            // The other change is somewhere else.
            let other = base.replace("step()", "step(1)");
            assert_eq!(
                lost(ext, base, &other, &with_line(base, line)),
                None,
                "{ext}: {name}"
            );
        }
        // The one moves a variable, and the merge has all of it.
        let base = "fn f() {\n    let a = 1;\n    step();\n    more();\n    stop();\n}";
        let without = base.replace("    let a = 1;\n", "");
        let with = base.replace("stop()", "let a = 2;\n    log(a);\n    stop()");
        assert_eq!(lost("rs", base, &without, &with), None);
        // A function that is called is no variable, and neither is a part of something.
        let base = "fn f() {\n    old(1);\n    x.size = 2;\n    more();\n    stop();\n}";
        let without = base
            .replace("old(1)", "new(1)")
            .replace("x.size", "x.length");
        let with = base.replace("stop()", "old(2);\n    log(x.size);\n    stop()");
        assert_eq!(lost("rs", base, &without, &with), None);
    }

    /// What is reported when `one` and `two` are put in after the first line of a function and
    /// before its last.
    fn twice(ext: &str, function: &str, one: &str, two: &str) -> Option<String> {
        let lines: Vec<&str> = function.lines().collect();
        let [first, rest @ .., last] = lines.as_slice() else {
            panic!("{function}")
        };
        let rest = rest.join("\n");
        let of = |one: &str, two: &str| format!("{first}\n{one}{rest}\n{two}{last}");
        let (base, a, b) = (of("", ""), of(one, ""), of("", two));
        let there_and_back = [[&a, &b], [&b, &a]].map(|[current, content]| {
            let (merged, conflicts) = axiom_crdt::merge_statements_3way(&base, current, content);
            assert!(!conflicts, "{merged}");
            assert_eq!(merged, of(one, two));
            declared_twice([&base, current, content, &merged], ext)
        });
        assert_eq!(there_and_back[0], there_and_back[1]);
        there_and_back[0].clone()
    }

    #[test]
    fn a_variable_that_both_declare_in_one_block_is_seen() {
        for (ext, function, one, two) in [
            (
                "js",
                "function f(x) {\n  step();\n  more();\n}",
                "  const n = 3;\n  step(n);\n",
                "  const n = x * 2;\n",
            ),
            (
                "ts",
                "function f(x) {\n  step();\n  more();\n}",
                "  let n: number = 3;\n",
                "  const { n, m } = x;\n",
            ),
            (
                "tsx",
                "function F(x) {\n  step();\n  more();\n}",
                "  const [n, setN] = useState(1);\n",
                "  const [n, setAll] = useState(2);\n",
            ),
            (
                "java",
                "void f(int x) {\n  step();\n  more();\n}",
                "  int n = 3;\n",
                "  final Map<String, Long> n = all();\n",
            ),
            (
                "java",
                "class F {\n  step();\n  more();\n}",
                "  private int n;\n",
                "  private long n = 3;\n",
            ),
            (
                "kt",
                "fun f(x: Int) {\n  step()\n  more()\n}",
                "  val n = 3\n",
                "  var n: Int = 4\n",
            ),
            (
                "go",
                "func f(x int) {\n\tstep()\n\tmore()\n}",
                "\tn := 3\n\tstep(n)\n",
                "\tvar n int\n",
            ),
            (
                "cpp",
                "void f(int x) {\n  step();\n  more();\n}",
                "  auto n = 3;\n",
                "  int n;\n",
            ),
        ] {
            let found = twice(ext, function, one, two);
            assert_eq!(found.as_deref(), Some("n"), "{ext}: {one}{two}");
        }
    }

    /// The one adds a value and, further down, a use of it. In between the other adds one of
    /// the same name.
    #[test]
    fn a_use_that_would_get_the_value_of_the_other_is_seen() {
        for (ext, base, one, two) in [
            (
                "rs",
                "fn f() {\n    a();\n    b();\n    c();\n    d();\n    e();\n}",
                "    let n = 3;",
                "    let n = 4;",
            ),
            (
                "py",
                "def f():\n    a()\n    b()\n    c()\n    d()\n    e()",
                "    n = 3",
                "    n = 4",
            ),
        ] {
            let merge = |one: &str, two: &str| {
                let (merged, conflicts) = axiom_crdt::merge_statements_3way(base, one, two);
                assert!(!conflicts, "{merged}");
                [
                    declared_twice([base, one, two, &merged], ext),
                    declared_twice([base, two, one, &merged], ext),
                ]
            };
            let uses = |text: &str| text.replace("    e()", "    log(n)\n    e()");
            let first = base.replace("    a()", &format!("{one}\n    a()"));
            let second = base.replace("    c()", &format!("{two}\n    log(n)\n    c()"));
            let seen = Some("n".to_string());
            assert_eq!(merge(&uses(&first), &second), [seen.clone(), seen], "{ext}");
            // Each used where it was put is only the same name again.
            let first = first.replace("    b()", "    log(n)\n    b()");
            assert_eq!(merge(&first, &second), [None, None], "{ext}");
        }
    }

    #[test]
    fn a_name_that_each_has_for_itself_is_not() {
        let js = "function f(x) {\n  step();\n  more();\n}";
        let go = "func f(x int) {\n\tstep()\n\tmore()\n}";
        let java = "void f(int x) {\n  step();\n  more();\n}";
        for (ext, function, one, two) in [
            ("js", js, "  { const n = 1; }\n", "  { const n = 2; }\n"),
            (
                "js",
                js,
                "  for (const n of x) step(n);\n",
                "  for (const n of x) more(n);\n",
            ),
            (
                "js",
                js,
                "  x.map((n) => {\n    const m = n;\n  });\n",
                "  x.map((n) => {\n    const m = n;\n  });\n  step();\n",
            ),
            (
                "ts",
                js,
                "  const { data: rows } = x;\n",
                "  const { data: users } = x;\n",
            ),
            ("js", js, "  const a = x.n;\n", "  const b = x.n;\n"),
            (
                "go",
                go,
                "\tif err := a(); err != nil {\n\t\treturn\n\t}\n",
                "\tif err := b(); err != nil {\n\t\treturn\n\t}\n",
            ),
            ("go", go, "\ta, err := a()\n", "\tb, err := b()\n"),
            (
                "java",
                java,
                "  for (int i = 0; i < 3; i++) step();\n",
                "  for (int i = 0; i < 4; i++) more();\n",
            ),
            (
                "java",
                java,
                "  this.n = 3;\n  n = 4;\n",
                "  n = 5;\n  this.n = 6;\n",
            ),
            ("java", java, "  return n;\n", "  throw n;\n"),
            (
                "rs",
                "fn f() {\n    step();\n    more();\n}",
                "    if let Some(n) = x {\n    }\n",
                "    if let Some(n) = y {\n    }\n",
            ),
            (
                "rs",
                "fn f() {\n    step();\n    more();\n}",
                "    let Some(a) = x else { return };\n    log(a);\n",
                "    let Some(b) = y else { return };\n    log(b);\n",
            ),
            (
                "py",
                "def f(x):\n    step()\n    more()\n    return 1",
                "    x.n = 3\n    log(x.n)\n",
                "    x.n = 4\n",
            ),
        ] {
            assert_eq!(twice(ext, function, one, two), None, "{ext}: {one}{two}");
        }
    }

    #[test]
    fn what_is_promised_is_the_declaration_without_what_it_does() {
        for (ext, kind, signature, promise) in [
            (
                "rs",
                "function",
                "pub fn open( &self, by: u32, ) -> u32 {",
                "pub fn open(&self, by: u32) -> u32",
            ),
            (
                "rs",
                "function",
                "fn all() -> impl Iterator<Item = u32> { x }",
                "fn all() -> impl Iterator<Item = u32>",
            ),
            (
                "rs",
                "const",
                "pub const MOST: u32 = 3;",
                "pub const MOST: u32",
            ),
            ("rs", "struct", "pub struct Gate {", "pub struct Gate"),
            (
                "py",
                "method",
                "def open(self, by: int, sep=\":\") -> int:",
                "def open(self, by: int, sep=\":\") -> int",
            ),
            ("py", "variable", "LIMIT = 3", "LIMIT"),
            (
                "ts",
                "function",
                "export const go = (a: number) => a",
                "export const go = (a: number)",
            ),
            (
                "ts",
                "function",
                "const go = useMemo(() => a, [a])",
                "const go",
            ),
            (
                "ts",
                "method",
                "open(by: { a: number }): number { return by; }",
                "open(by: { a: number }): number",
            ),
            (
                "kt",
                "method",
                "fun open(by: Int = 1): Int = by",
                "fun open(by: Int = 1): Int",
            ),
            (
                "java",
                "method",
                "<T> T open(Map<String, T> by) throws X",
                "<T> T open(Map<String, T> by) throws X",
            ),
            (
                "go",
                "method",
                "func (g *Gate) Open(by int) int { return by }",
                "func (g *Gate) Open(by int) int",
            ),
        ] {
            assert_eq!(promised(signature, kind, ext), promise);
        }
    }

    #[test]
    fn a_line_that_was_made_to_be_slow_is_not() {
        for unit in [
            "a|", "a,", "(", "a<", "a>", "a b,", "let ", "{a", "->", "a=",
        ] {
            let text = unit.repeat(200_000 / unit.len());
            let start = std::time::Instant::now();
            // Every name in there again, by both of them.
            let names: String = (0..5_000)
                .map(|n| format!("let a{n} = {unit};\n"))
                .collect();
            let twice = names.repeat(2);
            declared_twice(["", &names, &names, &twice], "rs");
            for ext in ["rs", "py", "java"] {
                Words::of(&text).given(ext);
                Words::of(&text).declared(ext);
                declared_twice([&text; 4], ext);
            }
            assert!(
                start.elapsed().as_secs() < 5,
                "{unit}: {:?}",
                start.elapsed()
            );
        }
    }
}
