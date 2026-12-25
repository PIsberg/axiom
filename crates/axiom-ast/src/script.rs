//! What a JavaScript or TypeScript file declares, and what it tests.
//!
//! The parser used to go line by line and knew the lines that a few keywords
//! start. A test in these languages is a call, `it('adds up', () => ...)`, so no
//! test written for Jest, Vitest, Mocha, Playwright or node:test was in the index
//! and every blast radius in such a project was empty. This one reads tokens with
//! their brackets matched, which is what it takes to tell where a test, a method
//! or a wrapped parameter list ends.

use crate::AstIndex;
use crate::extents::{Extent, Owner};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Word,
    /// A string, a template or a regular expression.
    Literal,
    /// `=>`
    Arrow,
    Mark(char),
}

#[derive(Clone, Copy, Debug)]
struct Token {
    kind: Kind,
    /// Where it is in the text, end-exclusive.
    start: usize,
    end: usize,
    line: usize,
    /// Whether it is the first on its line.
    fresh: bool,
}

/// A file as tokens. `code` has comments and strings blanked, `raw` does not, and
/// both are the same length.
struct Text {
    code: Vec<char>,
    raw: Vec<char>,
    tokens: Vec<Token>,
    /// For each token that opens a bracket, the one that closes it.
    closes: Vec<Option<usize>>,
    /// How many more tokens may be looked at to find where something ends.
    steps: Cell<usize>,
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| in_name(c) && !c.is_numeric())
}

/// How far declarations in declarations are followed. Nobody nests that deep, and
/// a file that does would otherwise take the stack with it.
const DEEPEST: usize = 48;

/// Where a statement ends is looked for from where it starts, so a token is looked
/// at once for each statement it is in. In a file whose brackets do not close that
/// is every statement above it, and this is what stops it.
const STEPS_PER_TOKEN: usize = 100;

/// A word after which an expression goes on, whatever line it goes on.
const UNFINISHED: [&str; 22] = [
    "typeof",
    "new",
    "await",
    "extends",
    "implements",
    "in",
    "of",
    "instanceof",
    "as",
    "async",
    "const",
    "let",
    "var",
    "export",
    "default",
    "function",
    "class",
    "delete",
    "void",
    "static",
    "keyof",
    "satisfies",
];

/// What can stand in front of a declaration.
const BEFORE_DECLARATION: [&str; 6] =
    ["export", "default", "async", "declare", "abstract", "const"];

const CASES: [&str; 8] = [
    "it", "test", "specify", "bench", "fit", "xit", "xtest", "xspecify",
];

const SUITES: [&str; 6] = [
    "describe",
    "context",
    "suite",
    "fdescribe",
    "xdescribe",
    "xcontext",
];

/// What can come between `test` and its parentheses, and leave it a test.
const VARIANTS: [&str; 17] = [
    "only",
    "skip",
    "todo",
    "concurrent",
    "failing",
    "fails",
    "each",
    "for",
    "sequential",
    "serial",
    "parallel",
    "fixme",
    "slow",
    "shuffle",
    "runIf",
    "skipIf",
    "if",
];

impl Text {
    fn of(structure: &[&str], raw_lines: &[&str]) -> Self {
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
                // From past the opening, whose star is not the closing one's.
                at += 3;
                while at < self.raw.len() && !(self.raw[at - 1] == '*' && self.raw[at] == '/') {
                    if self.raw[at] == '\n' {
                        line += 1;
                        fresh = true;
                    }
                    at += 1;
                }
                at += 1;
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

    /// The end of the literal that starts at `at`, in `depth` others.
    fn literal_end(&self, at: usize, depth: usize) -> usize {
        let quote = self.raw[at];
        let mut i = at + 1;
        if !matches!(quote, '"' | '\'' | '`') {
            // A regular expression, up to the next thing that is code.
            while i < self.raw.len() && self.code[i] == ' ' && self.raw[i] != '\n' {
                i += 1;
            }
            return i;
        }
        while i < self.raw.len() {
            match self.raw[i] {
                '\\' => i += 1,
                c if c == quote => return i + 1,
                '$' if quote == '`' && self.raw.get(i + 1) == Some(&'{') => {
                    // Stripping blanks the braces around an expression and
                    // keeps those in it.
                    i += 2;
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
    fn step(&self) -> bool {
        let left = self.steps.get();
        self.steps.set(left.saturating_sub(1));
        left > 0
    }

    fn kind(&self, i: usize) -> Option<Kind> {
        self.tokens.get(i).map(|t| t.kind)
    }

    fn is(&self, i: usize, mark: char) -> bool {
        self.kind(i) == Some(Kind::Mark(mark))
    }

    fn word(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i).filter(|t| t.kind == Kind::Word)?;
        Some(self.code[token.start..token.end].iter().collect())
    }

    fn is_word(&self, i: usize, word: &str) -> bool {
        self.word(i).is_some_and(|w| w == word)
    }

    fn name(&self, i: usize) -> Option<String> {
        self.word(i).filter(|w| is_name(w))
    }

    fn is_fresh(&self, i: usize) -> bool {
        self.tokens.get(i).is_none_or(|t| t.fresh)
    }

    /// The token after the bracket that opens at `i`.
    fn past(&self, i: usize) -> Option<usize> {
        self.closes.get(i).copied().flatten().map(|close| close + 1)
    }

    fn line(&self, i: usize) -> usize {
        self.tokens[i.min(self.tokens.len() - 1)].line
    }

    /// The line that token `i` ends on.
    fn last_line(&self, i: usize) -> usize {
        let token = &self.tokens[i.min(self.tokens.len() - 1)];
        let within = &self.raw[token.start..token.end];
        token.line + within.iter().filter(|c| **c == '\n').count()
    }

    /// Whether what is there from token `from` up to token `to` can stand for the
    /// declaration as it is: it is on one line, and that line is not a whole file
    /// that a minifier wrote.
    fn is_short(&self, from: usize, to: usize) -> bool {
        let last = &self.tokens[to.max(from + 1).min(self.tokens.len()) - 1];
        self.last_line(from) == self.line(to.max(from + 1) - 1)
            && last.end - self.tokens[from].start <= 300
    }

    /// What was written from token `from` up to token `to`, on one line.
    fn written(&self, from: usize, to: usize) -> String {
        let Some(first) = self.tokens.get(from) else {
            return String::new();
        };
        let end = to.checked_sub(1).map_or(first.start, |i| {
            self.tokens[i.min(self.tokens.len() - 1)].end
        });
        let text: String = self.raw[first.start..end.max(first.start)].iter().collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Whether the expression that token `i - 1` belongs to goes on with token
    /// `i`, on the next line.
    fn goes_on(&self, i: usize) -> bool {
        let Some(before) = i.checked_sub(1) else {
            return false;
        };
        match self.kind(i) {
            Some(Kind::Arrow) => return true,
            Some(Kind::Mark(c)) if ".,)]?:+-*/%&|^=<>([".contains(c) => return true,
            Some(Kind::Word)
                if self.word(i).is_some_and(|w| {
                    matches!(w.as_str(), "instanceof" | "in" | "of" | "as" | "satisfies")
                }) =>
            {
                return true;
            }
            _ => {}
        }
        match self.kind(before) {
            Some(Kind::Arrow) => true,
            // `count++` ends, and so does `found!`.
            Some(Kind::Mark(c @ ('+' | '-'))) => !(before > 0 && self.is(before - 1, c)),
            Some(Kind::Mark('!')) => {
                !(before > 0
                    && matches!(
                        self.kind(before - 1),
                        Some(Kind::Word | Kind::Mark(')' | ']'))
                    ))
            }
            Some(Kind::Mark(c)) => "=,(<?:&|.~*%[".contains(c),
            Some(Kind::Word) => {
                !self.is_as_const(before)
                    && self
                        .word(before)
                        .is_some_and(|w| UNFINISHED.contains(&w.as_str()))
            }
            _ => false,
        }
    }

    /// Whether token `i` is the end of `as const`, which says something of what
    /// is before it and declares nothing.
    fn is_as_const(&self, i: usize) -> bool {
        i > 0 && self.is_word(i, "const") && self.is_word(i - 1, "as")
    }

    /// Whether a statement can start with token `i`.
    fn starts_statement(&self, i: usize) -> bool {
        let Some(before) = i.checked_sub(1) else {
            return true;
        };
        matches!(self.kind(before), Some(Kind::Mark(';' | '{' | '}' | ')')))
            || (self.is_fresh(i) && !self.goes_on(i))
    }

    /// Where the declaration whose keyword is token `i` starts, with its
    /// `export` and the like, if that is where a statement does.
    fn start_of_declaration(&self, i: usize) -> Option<usize> {
        let mut start = i;
        while start > 0
            && !self.is_as_const(start - 1)
            && self
                .word(start - 1)
                .is_some_and(|w| BEFORE_DECLARATION.contains(&w.as_str()))
        {
            start -= 1;
        }
        self.starts_statement(start).then_some(start)
    }

    /// The token after the type arguments that open at `i`.
    fn past_angle(&self, i: usize) -> Option<usize> {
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

    /// The token after the type that starts at `i`. A brace that comes where a
    /// type is expected is an object's, and one that comes after it is a body's.
    fn past_type(&self, i: usize) -> usize {
        let mut at = i;
        let (mut expected, mut conditions, mut function) = (true, 0usize, false);
        while self.step()
            && let Some(kind) = self.kind(at)
        {
            let was_function = std::mem::take(&mut function);
            match kind {
                Kind::Word => {
                    let word = self.word(at).unwrap_or_default();
                    if expected {
                        expected = matches!(
                            word.as_str(),
                            "keyof"
                                | "typeof"
                                | "readonly"
                                | "unique"
                                | "infer"
                                | "new"
                                | "abstract"
                        );
                    } else if matches!(word.as_str(), "is" | "extends" | "in") {
                        expected = true;
                    } else if !self.is_word(at - 1, "asserts") {
                        return at;
                    }
                }
                Kind::Literal if expected => expected = false,
                Kind::Mark('{' | '(') if expected => {
                    function = kind == Kind::Mark('(');
                    expected = false;
                    let Some(past) = self.past(at) else { return at };
                    at = past;
                    continue;
                }
                Kind::Mark('[') if expected || !self.is_fresh(at) => {
                    expected = false;
                    let Some(past) = self.past(at) else { return at };
                    at = past;
                    continue;
                }
                Kind::Mark('<') => {
                    let Some(past) = self.past_angle(at) else {
                        return at;
                    };
                    at = past;
                    continue;
                }
                Kind::Arrow if was_function => expected = true,
                Kind::Mark('.' | '|' | '&') => expected = true,
                Kind::Mark('-') if expected => {}
                Kind::Mark('?') if !expected => {
                    conditions += 1;
                    expected = true;
                }
                Kind::Mark(':') if conditions > 0 => {
                    conditions -= 1;
                    expected = true;
                }
                _ => return at,
            }
            at += 1;
        }
        at
    }

    /// The token after the expression that starts at `i`: a semicolon, the
    /// bracket around it, the start of the next statement, or a comma where
    /// `commas` separate.
    fn past_expression(&self, i: usize, commas: bool) -> usize {
        let mut at = i;
        while self.step()
            && let Some(kind) = self.kind(at)
        {
            match kind {
                Kind::Mark(';' | ')' | ']' | '}') => return at,
                Kind::Mark(',') if commas => return at,
                _ if at > i && self.is_fresh(at) && !self.goes_on(at) => return at,
                Kind::Mark('(' | '[' | '{') => match self.past(at) {
                    Some(past) => at = past,
                    None => at += 1,
                },
                _ => at += 1,
            }
        }
        at
    }

    /// The function that the expression from `i` up to `end` is, or that it hands
    /// to a wrapper such as `React.memo`.
    fn function_in(&self, i: usize, end: usize) -> Option<Function> {
        let (mut at, mut end) = (i, end);
        loop {
            if self.is_word(at, "async")
                && !self.is(at + 1, '.')
                && self.kind(at + 1) != Some(Kind::Arrow)
            {
                at += 1;
            }
            if self.is_word(at, "function") {
                at += 1;
                if self.is(at, '*') {
                    at += 1;
                }
                if self.name(at).is_some() {
                    at += 1;
                }
                return self.function_from(at);
            }
            if self.name(at).is_some() && self.kind(at + 1) == Some(Kind::Arrow) {
                return Some(self.arrow(at + 1, end));
            }
            if self.is(at, '<') {
                at = self.past_angle(at)?;
            }
            if self.is(at, '(') {
                let mut after = self.past(at)?;
                if self.is(after, ':') {
                    after = self.past_type(after + 1);
                }
                return (self.kind(after) == Some(Kind::Arrow)).then(|| self.arrow(after, end));
            }

            let callee = self.name(at)?;
            let mut after = at + 1;
            let mut dotted = false;
            while self.is(after, '.') && self.name(after + 1).is_some() {
                dotted = true;
                after += 2;
            }
            // `items.map((item) => ...)` makes no function.
            if dotted && !callee.starts_with(|c: char| c.is_uppercase() || c == '_') {
                return None;
            }
            if self.is(after, '<') {
                after = self.past_angle(after)?;
            }
            // What it wraps is its first argument.
            let past = self.is(after, '(').then(|| self.past(after))??;
            (at, end) = (after + 1, past - 1);
        }
    }

    /// A function from its parameters, or its type parameters, on.
    fn function_from(&self, i: usize) -> Option<Function> {
        let mut at = i;
        if self.is(at, '<') {
            at = self.past_angle(at)?;
        }
        at = self.is(at, '(').then(|| self.past(at))??;
        if self.is(at, ':') {
            at = self.past_type(at + 1);
        }
        let past = self.is(at, '{').then(|| self.past(at))??;
        Some(Function {
            header: at,
            body: at + 1,
            end: past,
        })
    }

    fn arrow(&self, arrow: usize, end: usize) -> Function {
        let block = self
            .is(arrow + 1, '{')
            .then(|| self.past(arrow + 1))
            .flatten();
        Function {
            header: arrow + 1,
            body: arrow + 1,
            end: block.unwrap_or_else(|| self.past_expression(arrow + 1, true).min(end)),
        }
    }

    /// The text of the string at token `i`.
    fn string(&self, i: usize) -> Option<String> {
        let token = self.tokens.get(i).filter(|t| t.kind == Kind::Literal)?;
        let quoted = &self.raw[token.start..token.end];
        if !matches!(quoted[0], '"' | '\'' | '`') || quoted.len() < 2 {
            return None;
        }
        let mut text = String::new();
        let mut inside = quoted[1..quoted.len() - 1].iter();
        while let Some(c) = inside.next() {
            match c {
                '\\' => match inside.next() {
                    Some('n' | 't' | 'r' | '\n') => text.push(' '),
                    Some(c) => text.push(*c),
                    None => {}
                },
                c => text.push(*c),
            }
        }
        Some(AstIndex::title_in_key(&text))
    }
}

/// Where the parts of a function are, as tokens.
struct Function {
    /// The brace or the expression after its header.
    header: usize,
    body: usize,
    /// The token after it.
    end: usize,
}

/// A test, or a suite of them, that a call declares.
struct Call {
    is_suite: bool,
    title: String,
    open: usize,
    close: usize,
}

struct Import {
    written: String,
    /// What it is called in this file. Nothing when it is imported to be run.
    names: Vec<String>,
}

struct Declared {
    name: Vec<String>,
    kind: &'static str,
    /// Lines counted from zero: of the declaration, and of the whole.
    first: usize,
    header: usize,
    last: usize,
    /// Where it is in the text.
    span: (usize, usize),
    signature: String,
    bases: Vec<String>,
    /// An overload's signature, or a method without a body.
    is_header: bool,
}

/// What the tokens being read are inside of.
#[derive(Clone, Default)]
struct Around {
    names: Vec<String>,
    /// The key of the function, or of the constant, this is part of.
    part_of: Option<String>,
}

impl Around {
    fn with(&self, name: &str) -> Vec<String> {
        let names = self.names.iter().map(String::as_str);
        names.chain([name]).map(str::to_string).collect()
    }
}

struct Reader<'a> {
    file: &'a str,
    text: Text,
    /// Whether `test(...)` here declares one.
    has_runner: bool,
    /// Whether the file declares its tests by calls. A function in it is then a
    /// helper, and what is outside of the tests sets them up.
    has_cases: bool,
    declared: Vec<Declared>,
    extents: Vec<Extent>,
    imports: Vec<Import>,
    /// What a bare name in this file stands for, by the name written.
    means: HashMap<String, String>,
    constants: HashMap<String, String>,
    /// How many declarations are being read, one in the other.
    depth: usize,
}

impl Reader<'_> {
    fn key(&self, names: &[String]) -> String {
        format!("{}::{}", self.file, names.join("::"))
    }

    /// Find what is imported, before anything else is read: a runner can be.
    fn read_imports(&mut self) {
        for i in 0..self.text.tokens.len() {
            let Some((end, names)) = self.import_at(i) else {
                continue;
            };
            self.means.extend(names.iter().cloned());
            // What is exported from elsewhere is not used here.
            if !self.text.is_word(i, "export") {
                self.imports.push(Import {
                    written: self.text.written(i, end),
                    names: names.into_iter().map(|(name, _)| name).collect(),
                });
            }
            self.extents.push(Extent {
                first: self.text.line(i),
                last: self.text.last_line(end - 1),
                owner: Owner::Nobody,
            });
        }
        let runs = |name: &str| CASES.contains(&name) || SUITES.contains(&name);
        self.has_runner = self.means.keys().any(|name| runs(name));
    }

    /// The token after the import that starts at `i`, and the names it binds with
    /// what each is called where it comes from.
    fn import_at(&self, i: usize) -> Option<(usize, Vec<(String, String)>)> {
        let text = &self.text;
        match text.word(i)?.as_str() {
            "import" if text.starts_statement(i) => {
                if text.is(i + 1, '(') || text.is(i + 1, '.') {
                    return None;
                }
                let mut from = i + 1;
                while text.kind(from)? != Kind::Literal {
                    if text.is(from, ';') || text.is(from, '=') {
                        return None;
                    }
                    from += 1;
                }
                Some((from + 1, imported(text, i + 1, from)))
            }
            "export" if text.starts_statement(i) => {
                let mut at = i + 1;
                if text.is_word(at, "type") {
                    at += 1;
                }
                at = match text.kind(at)? {
                    Kind::Mark('{') => text.past(at)?,
                    Kind::Mark('*') if text.is_word(at + 1, "as") => at + 3,
                    Kind::Mark('*') => at + 1,
                    _ => return None,
                };
                let end = if text.is_word(at, "from") { at + 2 } else { at };
                Some((end, Vec::new()))
            }
            "const" | "let" | "var" if text.starts_statement(i) => {
                let bound = i + 1;
                let equals = match text.kind(bound)? {
                    Kind::Mark('{') => text.past(bound)?,
                    _ => bound + 1,
                };
                if !text.is(equals, '=')
                    || !text.is_word(equals + 1, "require")
                    || text.kind(equals + 3) != Some(Kind::Literal)
                {
                    return None;
                }
                let mut end = text.is(equals + 2, '(').then(|| text.past(equals + 2))??;
                while text.is(end, '.') {
                    end += 2;
                }
                // `require('express')()` makes something.
                if !text.is(end, ';') && !text.is_fresh(end) {
                    return None;
                }
                Some((end, imported(text, bound, equals)))
            }
            _ => None,
        }
    }

    /// The test or suite that the call at `i` declares.
    fn call_at(&self, i: usize) -> Option<Call> {
        let text = &self.text;
        let word = text.word(i)?;
        let mut at = i + 1;
        let mut is_suite = SUITES.contains(&word.as_str());
        if word == "Deno" {
            at += 2;
            if !text.is(i + 1, '.') || !matches!(text.word(i + 2)?.as_str(), "test" | "bench") {
                return None;
            }
        } else if !self.has_runner || !(is_suite || CASES.contains(&word.as_str())) {
            return None;
        }
        // One that is part of a condition or a value is something else's.
        let before = i.checked_sub(1);
        let on_its_own = text.starts_statement(i)
            || before.is_some_and(|b| {
                text.kind(b) == Some(Kind::Arrow)
                    || text
                        .word(b)
                        .is_some_and(|w| matches!(w.as_str(), "await" | "return" | "void"))
            });
        if !on_its_own {
            return None;
        }
        while text.is(at, '.') {
            let variant = text.word(at + 1)?;
            at += 2;
            if SUITES.contains(&variant.as_str()) {
                is_suite = true;
            } else if !VARIANTS.contains(&variant.as_str()) {
                return None;
            }
            // A table of cases, or a condition.
            if matches!(variant.as_str(), "each" | "for" | "runIf" | "skipIf" | "if") {
                if text.is(at, '<') {
                    at = text.past_angle(at)?;
                }
                at = match text.kind(at)? {
                    Kind::Literal => at + 1,
                    _ => text.past(at)?,
                };
            }
        }
        if text.is(at, '<') {
            at = text.past_angle(at)?;
        }
        let close = text.is(at, '(').then(|| text.closes[at])??;

        // The title, or what stands for it.
        let end = text.past_expression(at + 1, true).min(close);
        let title = match text.kind(at + 1)? {
            Kind::Literal => text.string(at + 1)?,
            Kind::Word if self.has_callback(at + 1, close) => {
                AstIndex::title_in_key(&text.written(at + 1, end))
            }
            _ => return None,
        };
        let is_function = text.function_in(at + 1, close).is_some();
        (!title.is_empty() && !is_function).then_some(Call {
            is_suite,
            title,
            open: at,
            close,
        })
    }

    /// Whether one of the arguments from `i` up to `close`, after the first, is or
    /// has a function.
    fn has_callback(&self, i: usize, close: usize) -> bool {
        let first = self.text.past_expression(i, true);
        let mut arguments = (first..close).take_while(|_| self.text.step());
        arguments
            .any(|at| self.text.kind(at) == Some(Kind::Arrow) || self.text.is_word(at, "function"))
    }

    /// Read what is declared from token `from` up to token `to`.
    fn walk(&mut self, from: usize, to: usize, around: &Around) {
        if self.depth == DEEPEST {
            return;
        }
        self.depth += 1;
        let mut at = from;
        while at < to {
            at = self
                .item(at, to, around)
                .map_or(at + 1, |next| next.max(at + 1));
        }
        self.depth -= 1;
    }

    /// What starts at token `i`, if it is read as a whole, and the token after it.
    fn item(&mut self, i: usize, to: usize, around: &Around) -> Option<usize> {
        let word = self.text.word(i)?;
        if i > 0 && self.text.is(i - 1, '.') {
            return None;
        }
        if let Some(call) = self.call_at(i) {
            return Some(self.call(i, call, around));
        }
        let next = i + 1;
        match word.as_str() {
            "import" | "export" => self.import_at(i).map(|(end, _)| end),
            "function" => self.function(i, around),
            "class" => {
                let before = i.checked_sub(1);
                let start = self.text.start_of_declaration(i).or_else(|| {
                    let assigned = before.is_some_and(|b| {
                        self.text.is(b, '=')
                            || self.text.is(b, '(')
                            || self.text.is_word(b, "return")
                    });
                    assigned.then_some(i)
                })?;
                let name = self
                    .text
                    .name(next)
                    .filter(|n| !matches!(n.as_str(), "extends" | "implements"))?;
                self.class(start, next + 1, &around.with(&name))
            }
            "interface" => {
                let start = self.text.start_of_declaration(i)?;
                let name = self.text.name(next)?;
                let open = self.end_of_header(next + 1)?;
                let bases = self.supertypes(next + 1, open);
                let end = self.text.past(open)?;
                self.declare(around.with(&name), "interface", start, open, end, bases);
                Some(end)
            }
            "enum" => {
                let start = self.text.start_of_declaration(i)?;
                let name = self.text.name(next)?;
                let end = self
                    .text
                    .is(next + 1, '{')
                    .then(|| self.text.past(next + 1))??;
                self.declare(around.with(&name), "enum", start, next + 1, end, vec![]);
                Some(end)
            }
            "type" => {
                let start = self.text.start_of_declaration(i)?;
                let name = self.text.name(next)?;
                let mut equals = next + 1;
                if self.text.is(equals, '<') {
                    equals = self.text.past_angle(equals)?;
                }
                if !self.text.is(equals, '=') {
                    return None;
                }
                let end = self.text.past_type(equals + 1);
                self.declare(around.with(&name), "type", start, end, end, vec![]);
                Some(end)
            }
            "namespace" | "module" | "global"
                if !self.text.is(next, '.') && !self.text.is(next, '=') =>
            {
                self.text.start_of_declaration(i)?;
                let mut names = around.names.clone();
                let mut at = if word == "global" { i } else { next };
                match self.text.kind(at)? {
                    Kind::Literal => {}
                    _ => {
                        names.extend(self.text.name(at));
                        while self.text.is(at + 1, '.') {
                            at += 2;
                            names.extend(self.text.name(at));
                        }
                    }
                }
                let end = self
                    .text
                    .is(at + 1, '{')
                    .then(|| self.text.past(at + 1))??;
                let inside = Around {
                    names,
                    ..around.clone()
                };
                self.walk(at + 2, end - 1, &inside);
                Some(end)
            }
            "const" | "let" | "var" => {
                if let Some((end, _)) = self.import_at(i) {
                    return Some(end);
                }
                let start = self.text.start_of_declaration(i)?;
                // `const enum` is an enum.
                if self.text.is_word(next, "enum") {
                    return None;
                }
                Some(self.variables(start, next, to, word == "const", around))
            }
            _ => self.assigned(i, around),
        }
    }

    fn call(&mut self, i: usize, call: Call, around: &Around) -> usize {
        let names = around.with(&call.title);
        let key = self.key(&names);
        let (first, last) = (self.text.line(i), self.text.line(call.close));
        if call.is_suite {
            self.extents.push(Extent {
                first,
                last,
                owner: Owner::SetUp {
                    tests: format!("{key}::"),
                    symbol: None,
                },
            });
            let inside = Around {
                names,
                part_of: None,
            };
            self.walk(call.open + 1, call.close, &inside);
            return call.close + 1;
        }
        // Its body is its own, whatever is nested in it.
        let mut header = call.open + 1;
        while header < call.close && self.text.kind(header) != Some(Kind::Arrow) {
            if self.text.is(header, '{') && self.text.line(header) == first {
                break;
            }
            header += 1;
        }
        let header = if self.text.is_short(i, call.close + 1) {
            call.close
        } else {
            header
        };
        self.extents.push(Extent {
            first,
            last,
            owner: Owner::Symbol { key, part_of: None },
        });
        self.declared.push(Declared {
            name: names,
            kind: "test",
            first,
            header: self.text.line(header).min(last),
            last,
            span: (self.text.tokens[i].start, self.text.tokens[call.close].end),
            signature: self.text.written(i, header + 1),
            bases: Vec::new(),
            is_header: false,
        });
        call.close + 1
    }

    fn function(&mut self, i: usize, around: &Around) -> Option<usize> {
        let start = self.text.start_of_declaration(i);
        // One handed to a hook is no declaration.
        if start.is_none() && self.has_cases {
            return None;
        }
        let mut at = i + 1;
        if self.text.is(at, '*') {
            at += 1;
        }
        let name = self.text.name(at)?;
        let names = around.with(&name);
        let begin = start.unwrap_or(i);
        let Some(function) = self.text.function_from(at + 1) else {
            // An overload, or a declaration of something defined elsewhere.
            start?;
            let mut open = at + 1;
            if self.text.is(open, '<') {
                open = self.text.past_angle(open)?;
            }
            let mut end = self.text.is(open, '(').then(|| self.text.past(open))??;
            if self.text.is(end, ':') {
                end = self.text.past_type(end + 1);
            }
            self.declare(names, "function", begin, end, end, vec![]);
            self.declared.last_mut()?.is_header = true;
            return Some(end);
        };
        self.with_body(names, "function", begin, &function, function.end, around);
        Some(function.end)
    }

    /// Declare a function and read what is in it. `end` is the token after the
    /// statement it is the value of.
    fn with_body(
        &mut self,
        names: Vec<String>,
        kind: &'static str,
        start: usize,
        function: &Function,
        end: usize,
        around: &Around,
    ) {
        let key = self.key(&names);
        self.declare(names.clone(), kind, start, function.header, end, vec![]);
        if let Some(Extent {
            owner: Owner::Symbol { part_of, .. },
            ..
        }) = self.extents.last_mut()
        {
            part_of.clone_from(&around.part_of);
        }
        let inside = Around {
            names,
            part_of: Some(key),
        };
        self.walk(function.body, function.end, &inside);
    }

    /// Add a declaration from token `start` to before `end`, whose header ends before
    /// `header`.
    fn declare(
        &mut self,
        name: Vec<String>,
        kind: &'static str,
        start: usize,
        header: usize,
        end: usize,
        bases: Vec<String>,
    ) {
        let text = &self.text;
        let (first, last) = (text.line(start), text.last_line(end.max(start + 1) - 1));
        let header = if text.is_short(start, end) {
            end
        } else {
            header
        };
        let signature = text.written(start, header);
        let header = text.line(header.max(start + 1) - 1);
        let ends = end.max(start + 1).min(text.tokens.len()) - 1;
        let span = (text.tokens[start].start, text.tokens[ends].end);
        self.extents.push(Extent {
            first,
            last,
            owner: Owner::Symbol {
                key: self.key(&name),
                part_of: None,
            },
        });
        self.declared.push(Declared {
            name,
            kind,
            first,
            header,
            last,
            span,
            signature,
            bases,
            is_header: false,
        });
    }

    /// The brace that opens the body of a type, whose header goes on at `i`.
    fn end_of_header(&self, i: usize) -> Option<usize> {
        let mut at = i;
        while self.text.step() {
            match self.text.kind(at)? {
                Kind::Mark('{') => return Some(at),
                Kind::Mark('<') => at = self.text.past_angle(at)?,
                Kind::Mark('(' | '[') => at = self.text.past(at)?,
                Kind::Mark(';' | ')' | ']' | '}') => return None,
                _ => at += 1,
            }
        }
        None
    }

    /// The types that a header from `i` up to `open` extends or implements.
    fn supertypes(&self, i: usize, open: usize) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut at = i;
        let mut listed = false;
        while at < open {
            if self.text.is(at, '<') {
                match self.text.past_angle(at) {
                    Some(past) => at = past,
                    None => break,
                }
                continue;
            }
            match self.text.word(at).as_deref() {
                Some("extends" | "implements") => listed = true,
                Some(word) if listed => match found.last_mut() {
                    Some(last) if self.text.is(at - 1, '.') => {
                        last.push('.');
                        last.push_str(word);
                    }
                    _ => found.push(word.to_string()),
                },
                _ => {}
            }
            at += 1;
        }
        found
    }

    /// A class from token `start`, whose header goes on at `i`.
    fn class(&mut self, start: usize, i: usize, names: &[String]) -> Option<usize> {
        let open = self.end_of_header(i)?;
        let end = self.text.past(open)?;
        let bases = self.supertypes(i, open);
        self.declare(names.to_vec(), "class", start, open, end, bases);
        self.members(open, names, true);
        Some(end)
    }

    /// The methods in the body of a class, or in an object, that opens at `open`.
    fn members(&mut self, open: usize, of: &[String], is_class: bool) {
        let Some(end) = self.text.closes[open].filter(|_| self.depth < DEEPEST) else {
            return;
        };
        self.depth += 1;
        let type_key = self.key(of);
        let inside = Around {
            names: of.to_vec(),
            part_of: None,
        };
        let mut at = open + 1;
        while at < end {
            let next = self.member(at, end, &inside, &type_key, is_class);
            at = next.unwrap_or(at + 1).max(at + 1);
        }
        self.depth -= 1;
    }

    fn member(
        &mut self,
        i: usize,
        end: usize,
        of: &Around,
        type_key: &str,
        is_class: bool,
    ) -> Option<usize> {
        let text = &self.text;
        let mut at = i;
        while text.is(at, '@') {
            at += 2;
            while text.is(at, '.') {
                at += 2;
            }
            if text.is(at, '(') {
                at = text.past(at)?;
            }
        }
        let start = at;
        let mut is_accessor = false;
        loop {
            let modifies = !matches!(
                text.kind(at + 1)?,
                Kind::Mark('(' | '=' | ':' | ';' | '?' | '!' | '<' | ',' | '}')
            );
            match text.word(at).as_deref() {
                Some("static") if text.is(at + 1, '{') => return text.past(at + 1),
                Some("get" | "set") if modifies => is_accessor = true,
                Some(
                    "public" | "private" | "protected" | "static" | "readonly" | "abstract"
                    | "async" | "override" | "declare" | "accessor",
                ) if modifies => {}
                _ if text.is(at, '*') => {}
                _ => break,
            }
            at += 1;
        }
        if text.is(at, '#') {
            at += 1;
        }
        let name = match text.kind(at)? {
            Kind::Word => text.name(at),
            Kind::Literal => text.string(at).filter(|name| !name.is_empty()),
            Kind::Mark('[') => {
                at = text.past(at)? - 1;
                None
            }
            _ if is_class => return Some(at + 1),
            _ => return Some(text.past_expression(at, true) + 1),
        };
        at += 1;
        while text.is(at, '?') || text.is(at, '!') {
            at += 1;
        }

        if text.is(at, '(') || text.is(at, '<') {
            let function = text.function_from(at);
            let past = function.as_ref().map(|function| function.end);
            let Some(name) = name else {
                return past;
            };
            match function {
                Some(function) => {
                    self.method(of.with(&name), start, &function, function.end, of);
                    if is_accessor {
                        self.runs_with(type_key);
                    }
                }
                None => {
                    let mut stop = at;
                    if text.is(stop, '<') {
                        stop = text.past_angle(stop)?;
                    }
                    stop = text.past(stop)?;
                    if text.is(stop, ':') {
                        stop = text.past_type(stop + 1);
                    }
                    self.declare(of.with(&name), "method", start, stop, stop, vec![]);
                    self.declared.last_mut()?.is_header = true;
                    return Some(stop);
                }
            }
            return past;
        }

        // A field, or a property.
        if is_class && text.is(at, ':') {
            at = text.past_type(at + 1);
        }
        let gives = if is_class { '=' } else { ':' };
        if !text.is(at, gives) {
            return Some(if is_class {
                at
            } else {
                text.past_expression(at, true) + 1
            });
        }
        let stop = text.past_expression(at + 1, true).min(end);
        let function = text.function_in(at + 1, stop);
        let is_object = !is_class && text.is(at + 1, '{');
        if let Some(name) = name {
            if let Some(function) = function {
                self.method(of.with(&name), start, &function, stop, of);
            } else if is_object {
                self.members(at + 1, &of.with(&name), false);
            }
        }
        Some(stop)
    }

    fn method(
        &mut self,
        names: Vec<String>,
        start: usize,
        function: &Function,
        end: usize,
        of: &Around,
    ) {
        let is_constructor = names.last().is_some_and(|name| name == "constructor");
        let kind = if is_constructor {
            "constructor"
        } else {
            "method"
        };
        self.with_body(names, kind, start, function, end, of);
    }

    /// Say of the method declared last that whoever uses the type runs it.
    fn runs_with(&mut self, type_key: &str) {
        let Some(key) = self
            .declared
            .iter()
            .rev()
            .find(|d| d.kind == "method")
            .map(|d| self.key(&d.name))
        else {
            return;
        };
        let of_it = |e: &&mut Extent| matches!(&e.owner, Owner::Symbol { key: k, .. } if *k == key);
        if let Some(extent) = self.extents.iter_mut().rev().find(of_it)
            && let Owner::Symbol { part_of, .. } = &mut extent.owner
        {
            *part_of = Some(type_key.to_string());
        }
    }

    /// The variables that a statement from `start` declares, the first at `i`.
    fn variables(
        &mut self,
        start: usize,
        i: usize,
        to: usize,
        is_const: bool,
        around: &Around,
    ) -> usize {
        let mut at = i;
        let mut begin = start;
        loop {
            let name = self.text.name(at);
            let mut after = match self.text.past(at) {
                Some(past) if name.is_none() => past,
                _ => at + 1,
            };
            if self.text.is(after, '!') {
                after += 1;
            }
            if self.text.is(after, ':') {
                after = self.text.past_type(after + 1);
            }
            let mut end = after;
            if self.text.is(after, '=') {
                end = self
                    .text
                    .past_expression(after + 1, true)
                    .min(to.max(after + 1));
                self.variable(begin, after + 1, end, name, is_const, around);
            }
            if !self.text.is(end, ',') || end >= to {
                return end;
            }
            at = end + 1;
            begin = at;
        }
    }

    /// A variable with the value from token `value` up to `end`.
    fn variable(
        &mut self,
        start: usize,
        value: usize,
        end: usize,
        name: Option<String>,
        is_const: bool,
        around: &Around,
    ) {
        let Some(name) = name else {
            return self.walk(value, end, around);
        };
        let names = around.with(&name);
        let direct = !self.has_cases
            || self.text.is(value, '(')
            || self.text.is(value, '<')
            || self.text.is_word(value, "async")
            || self.text.is_word(value, "function")
            || self.text.kind(value + 1) == Some(Kind::Arrow);
        if direct && let Some(function) = self.text.function_in(value, end) {
            return self.with_body(names, "function", start, &function, end, around);
        }
        if self.text.is_word(value, "class") {
            let mut header = value + 1;
            if self.text.name(header).is_some_and(|n| n != "extends") {
                header += 1;
            }
            self.class(start, header, &names);
            return;
        }
        // Set-up code in a file of tests, and a local in a function.
        if self.has_cases || around.part_of.is_some() {
            return self.walk(value, end, around);
        }
        let key = self.key(&names);
        self.constants.insert(name, key.clone());
        let kind = if is_const { "const" } else { "variable" };
        let header = value.max(start + 1);
        self.declare(names.clone(), kind, start, header, end, vec![]);
        if self.text.is(value, '{') {
            return self.members(value, &names, false);
        }
        let inside = Around {
            names,
            part_of: Some(key),
        };
        self.walk(value, end, &inside);
    }

    /// `exports.a = function`, `Gate.prototype.open = ...` and `module.exports = {`,
    /// or a statement about a constant, `app.use(...)`, which is part of making it.
    fn assigned(&mut self, i: usize, around: &Around) -> Option<usize> {
        if around.part_of.is_some() || !self.text.starts_statement(i) {
            return None;
        }
        let mut path = vec![self.text.name(i)?];
        let mut at = i + 1;
        while self.text.is(at, '.') {
            path.push(self.text.name(at + 1)?);
            at += 2;
        }
        let root = path[0].clone();
        if path.first().is_some_and(|w| w == "module")
            && path.get(1).is_some_and(|w| w == "exports")
        {
            path.drain(..2);
        } else if matches!(
            root.as_str(),
            "exports" | "window" | "globalThis" | "self" | "global" | "this"
        ) {
            path.remove(0);
        }

        let is_assignment = self.text.is(at, '=') && !self.text.is(at + 1, '=');
        if !is_assignment {
            if !self.has_cases
                && at > i + 1
                && let Some(key) = self.constants.get(&root).cloned()
            {
                let end = self.text.past_expression(i, false);
                self.extents.push(Extent {
                    first: self.text.line(i),
                    last: self.text.last_line(end - 1),
                    owner: Owner::Symbol { key, part_of: None },
                });
            }
            return None;
        }
        let value = at + 1;
        let end = self.text.past_expression(value, true);
        if path.is_empty() {
            if self.text.is(value, '{') && !self.has_cases {
                let of = around.names.clone();
                self.members(value, &of, false);
                return Some(end);
            }
            return None;
        }
        let is_method = path.iter().any(|part| part == "prototype")
            || (path.len() > 1 && path[0].starts_with(char::is_uppercase));
        path.retain(|part| part != "prototype");
        let names: Vec<String> = around.names.iter().cloned().chain(path).collect();
        if self.text.is_word(value, "class") {
            let mut header = value + 1;
            if self.text.name(header).is_some_and(|n| n != "extends") {
                header += 1;
            }
            return self.class(i, header, &names);
        }
        if self.has_cases {
            return None;
        }
        let function = self.text.function_in(value, end)?;
        let kind = if is_method { "method" } else { "function" };
        self.with_body(names, kind, i, &function, end, around);
        Some(end)
    }

    /// The lines that mention each name that is imported, in order.
    fn mentioned(&self) -> HashMap<String, Vec<usize>> {
        let mut lines: HashMap<String, Vec<usize>> = HashMap::new();
        for name in self.imports.iter().flat_map(|import| &import.names) {
            lines.insert(name.clone(), Vec::new());
        }
        for (i, token) in self.text.tokens.iter().enumerate() {
            if let Some(word) = self.text.word(i)
                && let Some(lines) = lines.get_mut(&word)
            {
                lines.push(token.line);
            }
        }
        lines
    }

    /// Every use of a bare name that means something this file declares or
    /// imports, by what it means. Calls and capitalised names are found by
    /// `record_references`. This adds what is handed on without being called,
    /// `app.get('/', handler)`, and what goes by another name here.
    fn uses(&mut self) -> Vec<(usize, String)> {
        for one in self.declared.iter().filter(|d| d.name.len() == 1) {
            let name = &one.name[0];
            self.means.insert(name.clone(), name.clone());
        }
        let text = &self.text;
        let mut uses = Vec::new();
        for (i, token) in text.tokens.iter().enumerate() {
            let Some(real) = text.word(i).and_then(|word| self.means.get(&word)) else {
                continue;
            };
            let after = |mark| i > 0 && text.is(i - 1, mark);
            let is_member = after('.') && !(i > 1 && text.is(i - 2, '.'));
            let is_property = text.is(i + 1, ':') && (after('{') || after(','));
            if !is_member && !is_property {
                uses.push((token.line, real.clone()));
            }
        }
        uses
    }
}

/// The names bound from token `from` up to `to` of an import or of what a
/// `require` is assigned to, each with the name it has where it comes from.
fn imported(text: &Text, from: usize, to: usize) -> Vec<(String, String)> {
    let mut names = Vec::new();
    let mut at = from;
    while at < to {
        if let Some(word) = text.name(at) {
            let renamed = text.is_word(at + 1, "as") || text.is(at + 1, ':');
            if renamed && let Some(local) = text.name(at + 2).filter(|_| at + 2 < to) {
                let real = if word == "default" { &local } else { &word };
                names.push((local.clone(), real.clone()));
                at += 3;
                continue;
            }
            if !matches!(word.as_str(), "from" | "type" | "typeof" | "as") {
                names.push((word.clone(), word));
            }
        }
        at += 1;
    }
    names
}

impl AstIndex {
    pub(crate) fn parse_ts_js_content(
        &self,
        file_path: &str,
        content: &str,
        nodes_count: &mut usize,
    ) {
        let clean = Self::strip_comments_and_strings(content, Self::extension_of(file_path));
        let structure: Vec<&str> = clean.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let text = Text::of(&structure, &raw);
        if text.tokens.is_empty() {
            return;
        }
        let mut reader = Reader {
            file: file_path,
            text,
            has_runner: false,
            has_cases: false,
            declared: Vec::new(),
            extents: Vec::new(),
            imports: Vec::new(),
            means: HashMap::new(),
            constants: HashMap::new(),
            depth: 0,
        };
        reader.read_imports();
        reader.has_runner |= Self::is_test_path_or_file(file_path);
        let tokens = reader.text.tokens.len();
        reader.has_cases = (0..tokens).any(|i| {
            let is_member = i > 0 && reader.text.is(i - 1, '.');
            !is_member && reader.call_at(i).is_some_and(|call| !call.is_suite)
        });
        if reader.has_cases {
            reader.extents.push(Extent {
                first: 0,
                last: raw.len(),
                owner: Owner::SetUp {
                    tests: format!("{file_path}::"),
                    symbol: None,
                },
            });
        }
        reader.walk(0, tokens, &Around::default());
        let uses = reader.uses();

        // Where no call declares a test, a framework may still run functions: all
        // in a file that is named a test, and those named one where tests are.
        let name = file_path.rsplit('/').next().unwrap_or(file_path);
        let in_a_test = !reader.has_cases && Self::is_test_path_or_file(name);
        let near_tests = !reader.has_cases && Self::is_test_path_or_file(file_path);
        let named_test = |name: &str| {
            name.strip_prefix("test")
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_lowercase()))
        };

        let mentioned = reader.mentioned();
        let Reader {
            text,
            declared,
            extents,
            imports,
            ..
        } = reader;
        // Of the imports, those it uses, and those that are there to be run. All of
        // them on every test were 3.7 MB of one project's index of 13.
        let imports_of = |one: &Declared| -> Vec<String> {
            let uses = |name: &String| {
                mentioned.get(name).is_some_and(|lines| {
                    let next = lines.partition_point(|line| *line < one.first);
                    lines.get(next).is_some_and(|line| *line <= one.last)
                })
            };
            let used = |import: &&Import| import.names.is_empty() || import.names.iter().any(uses);
            let used = imports.iter().filter(used);
            used.map(|import| import.written.clone()).collect()
        };
        let defined: HashSet<(&[String], &str)> = declared
            .iter()
            .filter(|d| !d.is_header)
            .map(|d| (d.name.as_slice(), d.kind))
            .collect();
        let mut headers: HashSet<&[String]> = HashSet::new();
        for one in &declared {
            // The signatures of an overload say how to call the one that has a
            // body, and are no functions of their own.
            if one.is_header
                && (defined.contains(&(one.name.as_slice(), one.kind))
                    || !headers.insert(&one.name))
            {
                continue;
            }
            let short = one.name.last().map_or("", String::as_str);
            let is_test = one.kind == "function"
                && one.name.len() == 1
                && (in_a_test || (near_tests && named_test(short)));
            let symbol = format!("{file_path}::{}", one.name.join("::"));
            for base in &one.bases {
                let base_name = base.rsplit('.').next().unwrap_or(base);
                for child in [symbol.as_str(), short] {
                    self.register_inheritance(child, base);
                    self.register_inheritance(child, base_name);
                }
            }
            self.index_node_at(
                &symbol,
                if is_test { "test" } else { one.kind },
                &one.signature,
                // Its own text and not its lines, of which a minified file has one.
                &text.raw[one.span.0..one.span.1].iter().collect::<String>(),
                imports_of(one),
                Some((one.first, one.header)),
            );
            *nodes_count += 1;
        }
        self.record_extents(file_path, extents);
        self.mention(file_path, uses);
    }
}
