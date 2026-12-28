//! A source file as words, strings and marks, with its brackets matched.
//!
//! What the readers that go by structure and not by lines have in common. A file
//! is anything a repository can hold, so nothing here calls itself for each
//! bracket or reads to the end of the file for each of them.

use crate::AstIndex;
use std::cell::{Cell, RefCell};

/// How the strings of a language are written.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Strings {
    /// In JavaScript, with templates in backticks and regular expressions.
    Script,
    /// In Java, and three quotes hold a text of several lines.
    Plain,
    /// In Kotlin and Scala, where any string can hold `${code}` and three quotes
    /// take a backslash for what it is.
    Template,
    /// In Python, with either quote, and code in the braces of an f-string.
    Python,
    /// In Go, where a backslash in backticks is one.
    Go,
    /// In Rust, with `r#"..."#`, and comments in comments.
    Rust,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Word,
    /// A string, a template or a regular expression.
    Literal,
    /// `=>`
    Arrow,
    Mark(char),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token {
    pub(crate) kind: Kind,
    /// Where it is in the text, end-exclusive.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) line: usize,
    /// Whether it is the first on its line.
    pub(crate) fresh: bool,
}

/// A file as tokens. `code` has comments and strings blanked, `raw` does not, and
/// both are the same length.
pub(crate) struct Text {
    pub(crate) code: Vec<char>,
    pub(crate) raw: Vec<char>,
    pub(crate) tokens: Vec<Token>,
    /// For each token that opens a bracket, the one that closes it.
    pub(crate) closes: Vec<Option<usize>>,
    /// How many more tokens may be looked at to find where something ends.
    steps: Cell<usize>,
    strings: Strings,
    /// The last long body that was asked for, by where it is.
    digest: RefCell<Option<(usize, usize, String)>>,
}

pub(crate) fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub(crate) fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| in_name(c) && !c.is_numeric())
}

/// How far declarations in declarations are followed. Nobody nests that deep, and
/// a file that does would otherwise take the stack with it.
pub(crate) const DEEPEST: usize = 48;

/// Where a statement ends is looked for from where it starts, so a token is looked
/// at once for each statement it is in. In a file whose brackets do not close that
/// is every statement above it, and this is what stops it.
pub(crate) const STEPS_PER_TOKEN: usize = 100;

impl Text {
    pub(crate) fn of(structure: &[&str], raw_lines: &[&str], strings: Strings) -> Self {
        let (mut code, mut raw) = (Vec::new(), Vec::new());
        for (no, line) in raw_lines.iter().enumerate() {
            let mut stripped = structure.get(no).copied().unwrap_or("").chars();
            for c in line.chars() {
                // What a line lost at its end was a comment.
                let kept = stripped.next();
                code.push(kept.unwrap_or(' '));
                raw.push(kept.map_or(' ', |_| c));
            }
            code.push('\n');
            raw.push('\n');
        }
        let mut text = Self {
            code,
            raw,
            tokens: Vec::new(),
            closes: Vec::new(),
            steps: Cell::new(0),
            strings,
            digest: RefCell::new(None),
        };
        text.tokenize();
        text.match_brackets();
        text.steps
            .set(text.tokens.len() * STEPS_PER_TOKEN + STEPS_PER_TOKEN);
        text
    }

    fn tokenize(&mut self) {
        let (mut at, mut line, mut fresh) = (0, 0, true);
        while at < self.code.len() {
            let (code, raw) = (self.code[at], self.raw[at]);
            let start = at;
            let kind = if in_name(code) {
                while self.code.get(at).copied().is_some_and(in_name) {
                    at += 1;
                }
                Kind::Word
            } else if !code.is_whitespace() {
                at += 1;
                if code == '=' && self.code.get(at) == Some(&'>') {
                    at += 1;
                    Kind::Arrow
                } else {
                    Kind::Mark(code)
                }
            } else if raw.is_whitespace() {
                at += 1;
                if raw == '\n' {
                    line += 1;
                    fresh = true;
                }
                continue;
            } else if raw == '/' && self.raw.get(at + 1) == Some(&'*') {
                let past = self.past_comment(at);
                let lines = self.raw[at..past].iter().filter(|c| **c == '\n').count();
                line += lines;
                fresh |= lines > 0;
                at = past;
                continue;
            } else {
                at = self.literal_end(at, 0);
                Kind::Literal
            };
            self.tokens.push(Token {
                kind,
                start,
                end: at,
                line,
                fresh,
            });
            fresh = false;
            line += self.raw[start..at].iter().filter(|c| **c == '\n').count();
        }
    }

    /// The end of the comment that starts at `at`, by the rule that blanked it:
    /// comments nest in Kotlin and Scala.
    fn past_comment(&self, at: usize) -> usize {
        let nests = matches!(self.strings, Strings::Template | Strings::Rust);
        let mut depth = 1;
        let mut i = at + 2;
        while i < self.raw.len() && depth > 0 {
            match (self.raw[i], self.raw.get(i + 1)) {
                ('*', Some('/')) => {
                    depth -= 1;
                    i += 1;
                }
                ('/', Some('*')) if nests => {
                    depth += 1;
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
        i.min(self.raw.len())
    }

    /// The end of the literal that starts at `at`, in `depth` others.
    fn literal_end(&self, at: usize, depth: usize) -> usize {
        let quote = self.raw[at];
        if self.strings == Strings::Rust && quote == 'r' {
            let after = self.raw[at + 1..].iter();
            let hashes = after.take_while(|c| **c == '#').count();
            let mut i = at + hashes + 2;
            let is_end = |i: usize| {
                self.raw[i] == '"' && (1..=hashes).all(|n| self.raw.get(i + n) == Some(&'#'))
            };
            while i < self.raw.len() && !is_end(i) {
                i += 1;
            }
            return (i + hashes + 1).min(self.raw.len());
        }
        // Three quotes open what only three close.
        let is_python = self.strings == Strings::Python;
        let three = (quote == '"' || (is_python && quote == '\''))
            && !matches!(self.strings, Strings::Script | Strings::Rust)
            && self.raw.get(at + 1) == Some(&quote)
            && self.raw.get(at + 2) == Some(&quote);
        let quotes = if three { 3 } else { 1 };
        let escapes = match self.strings {
            Strings::Template => !(three || quote == '`'),
            Strings::Go => quote != '`',
            _ => true,
        };
        let holes = match self.strings {
            Strings::Script => quote == '`',
            Strings::Template => quote == '"',
            Strings::Plain | Strings::Go | Strings::Rust => false,
            Strings::Python => {
                let prefix = self.raw[..at].iter().rev().take(2);
                let mut prefix = prefix.take_while(|c| in_name(**c));
                prefix.any(|c| "fFtT".contains(*c))
            }
        };
        let mut i = at + quotes;
        if !matches!(quote, '"' | '\'' | '`') {
            // A regular expression, up to the next thing that is code.
            while i < self.raw.len() && self.code[i] == ' ' && self.raw[i] != '\n' {
                i += 1;
            }
            return i;
        }
        while i < self.raw.len() {
            match self.raw[i] {
                '\\' if escapes => i += 1,
                c if c == quote && (0..quotes).all(|n| self.raw.get(i + n) == Some(&quote)) => {
                    i += quotes;
                    // Of a longer run, the last three close it.
                    while three && !is_python && self.raw.get(i) == Some(&quote) {
                        i += 1;
                    }
                    return i;
                }
                '{' if is_python && self.raw.get(i + 1) == Some(&'{') => i += 1,
                c if holes
                    && match is_python {
                        true => c == '{',
                        false => c == '$' && self.raw.get(i + 1) == Some(&'{'),
                    } =>
                {
                    // Stripping blanks the braces around an expression and
                    // keeps those in it.
                    i += if is_python { 1 } else { 2 };
                    while i < self.raw.len() && !(self.raw[i] == '}' && self.code[i] == ' ') {
                        // A regular expression can hold a quote.
                        let nested = depth < DEEPEST
                            && self.code[i] == ' '
                            && matches!(self.raw[i], '"' | '\'' | '`' | '/');
                        i = if nested {
                            self.literal_end(i, depth + 1)
                        } else {
                            i + 1
                        };
                    }
                }
                _ => {}
            }
            i += 1;
        }
        i.min(self.raw.len())
    }

    /// Match the brackets. In JSX, text can hold one that is alone, `:)`. A brace
    /// cannot be, so a brace is never closed or passed over by anything else.
    fn match_brackets(&mut self) {
        /// The brackets open since a brace, and how many of each kind.
        #[derive(Default)]
        struct Since {
            brace: usize,
            open: Vec<(usize, char)>,
            round: usize,
            square: usize,
        }
        impl Since {
            fn count(&mut self, opener: char) -> &mut usize {
                match opener {
                    '(' => &mut self.round,
                    _ => &mut self.square,
                }
            }
        }

        self.closes = vec![None; self.tokens.len()];
        let mut outer: Vec<Since> = Vec::new();
        let mut now = Since::default();
        for (i, token) in self.tokens.iter().enumerate() {
            let Kind::Mark(mark) = token.kind else {
                continue;
            };
            match mark {
                '(' | '[' => {
                    now.open.push((i, mark));
                    *now.count(mark) += 1;
                }
                '{' => {
                    let inside = Since {
                        brace: i,
                        ..Since::default()
                    };
                    outer.push(std::mem::replace(&mut now, inside));
                }
                '}' => {
                    if let Some(around) = outer.pop() {
                        self.closes[now.brace] = Some(i);
                        now = around;
                    }
                }
                ')' | ']' => {
                    let opener = if mark == ')' { '(' } else { '[' };
                    // Counted, so that one without an opener costs nothing.
                    while *now.count(opener) > 0
                        && let Some((at, open)) = now.open.pop()
                    {
                        *now.count(open) -= 1;
                        if open == opener {
                            self.closes[at] = Some(i);
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether one more token may be looked at.
    pub(crate) fn step(&self) -> bool {
        let left = self.steps.get();
        self.steps.set(left.saturating_sub(1));
        left > 0
    }

    pub(crate) fn kind(&self, i: usize) -> Option<Kind> {
        self.tokens.get(i).map(|t| t.kind)
    }

    pub(crate) fn is(&self, i: usize, mark: char) -> bool {
        self.kind(i) == Some(Kind::Mark(mark))
    }

    pub(crate) fn word(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i).filter(|t| t.kind == Kind::Word)?;
        Some(self.code[token.start..token.end].iter().collect())
    }

    pub(crate) fn is_word(&self, i: usize, word: &str) -> bool {
        self.tokens.get(i).is_some_and(|t| {
            let code = &self.code[t.start..t.end];
            t.kind == Kind::Word && code.iter().copied().eq(word.chars())
        })
    }

    pub(crate) fn name(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i)?;
        // One that no key can have is kept by nobody who refers to it.
        let is_settled = matches!(self.strings, Strings::Go | Strings::Rust);
        if is_settled && token.end - token.start > AstIndex::LONGEST_NAME {
            return None;
        }
        self.word(i).filter(|w| is_name(w))
    }

    pub(crate) fn is_fresh(&self, i: usize) -> bool {
        self.tokens.get(i).is_none_or(|t| t.fresh)
    }

    /// The token after the bracket that opens at `i`.
    pub(crate) fn past(&self, i: usize) -> Option<usize> {
        self.closes.get(i).copied().flatten().map(|close| close + 1)
    }

    pub(crate) fn line(&self, i: usize) -> usize {
        self.tokens[i.min(self.tokens.len() - 1)].line
    }

    /// The line that token `i` ends on.
    pub(crate) fn last_line(&self, i: usize) -> usize {
        let token = &self.tokens[i.min(self.tokens.len() - 1)];
        let within = &self.raw[token.start..token.end];
        token.line + within.iter().filter(|c| **c == '\n').count()
    }

    /// Whether what is there from token `from` up to token `to` can stand for the
    /// declaration as it is: it is on one line, and that line is not a whole file
    /// that a minifier wrote.
    pub(crate) fn is_short(&self, from: usize, to: usize) -> bool {
        let last = &self.tokens[to.max(from + 1).min(self.tokens.len()) - 1];
        self.last_line(from) == self.line(to.max(from + 1) - 1)
            && last.end - self.tokens[from].start <= 300
    }

    /// What was written from token `from` up to token `to`, on one line.
    pub(crate) fn written(&self, from: usize, to: usize) -> String {
        let Some(first) = self.tokens.get(from) else {
            return String::new();
        };
        let end = to.checked_sub(1).map_or(first.start, |i| {
            self.tokens[i.min(self.tokens.len() - 1)].end
        });
        let text: String = self.raw[first.start..end.max(first.start)].iter().collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// What an import says, for each declaration that uses it: as it was written, or
    /// both ends of it and a digest when it is long. One that names 3,000 things is
    /// used in 3,000 places.
    pub(crate) fn import(&self, from: usize, to: usize) -> String {
        const END: usize = 50;
        let all = self.written(from, to);
        if all.len() <= 4 * END {
            return all;
        }
        let head = &all[..all.floor_char_boundary(END)];
        let tail = &all[all.ceil_char_boundary(all.len() - END)..];
        let digest = blake3::hash(all.as_bytes()).to_hex();
        format!("{head} ... {tail} [{}]", &digest[..12])
    }

    /// What stands for the text from `start` up to `end` in the hash of a declaration.
    /// Of a long one that is a digest, made once for all that one statement declares.
    pub(crate) fn body(&self, start: usize, end: usize) -> String {
        let text = || self.raw[start..end].iter().collect::<String>();
        if end - start <= 1_000 {
            return text();
        }
        let mut last = self.digest.borrow_mut();
        match &*last {
            Some((from, to, digest)) if (*from, *to) == (start, end) => digest.clone(),
            _ => {
                let digest = blake3::hash(text().as_bytes()).to_hex().to_string();
                *last = Some((start, end, digest.clone()));
                digest
            }
        }
    }

    /// The token after the type arguments that open at `i`.
    pub(crate) fn past_angle(&self, i: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut at = i;
        while self.step() {
            match self.kind(at)? {
                Kind::Mark('<') => depth += 1,
                Kind::Mark('>') => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at + 1);
                    }
                }
                Kind::Mark('(' | '[' | '{') => {
                    at = self.past(at)?;
                    continue;
                }
                Kind::Mark(')' | ']' | '}' | ';') => return None,
                _ => {}
            }
            at += 1;
        }
        None
    }
}
