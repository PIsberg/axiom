//! What a C or C++ file declares.
//!
//! The parser used to go line by line, and took a line with a parenthesis that
//! ended in `;` for a function. A call looks like that too. So every call made a
//! symbol, which stood where the call should have been, and nothing led from a
//! function to what it calls. This one follows the braces: it reads declarations
//! where they can be, and passes over a function's body.

use crate::AstIndex;

/// One declaration of a file.
pub(crate) struct Declared {
    /// With the namespaces and types it is in.
    pub name: String,
    pub kind: Kind,
    /// Zero-based lines, from the name to the end of the header.
    pub first: usize,
    pub last: usize,
    pub signature: String,
    pub bases: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Function,
    /// A function that is declared here and has no body here.
    Prototype,
    /// A test that a framework's macro declares.
    Test,
    Class,
    Struct,
    Union,
    Enum,
    Type,
}

/// What a file holds.
#[derive(Default)]
pub(crate) struct Read {
    pub declared: Vec<Declared>,
    pub includes: Vec<String>,
}

const TYPES: [(&str, Kind); 4] = [
    ("class", Kind::Class),
    ("struct", Kind::Struct),
    ("union", Kind::Union),
    ("enum", Kind::Enum),
];

/// Words that come before a parenthesis and are not the name of a function.
const NO_NAMES: [&str; 25] = [
    "if", "else", "while", "for", "do", "switch", "case", "catch", "return", "sizeof", "new",
    "delete", "throw", "void", "bool", "char", "short", "int", "long", "float", "double", "signed",
    "unsigned", "const", "auto",
];

/// What takes an argument in parentheses beside a declaration's own.
const ATTRIBUTES: [&str; 11] = [
    "__attribute__",
    "__declspec",
    "alignas",
    "_Alignas",
    "noexcept",
    "throw",
    "explicit",
    "requires",
    "__asm__",
    "asm",
    "decltype",
];

/// Longer than any header of a declaration. What a header is made of is looked for
/// from each bracket in it, which must not be all of a file that has no other.
const LONGEST_HEADER: usize = 10_000;

/// The text of a declaration up to its brace or semicolon, as code and as it was
/// written. The two are the same length: stripping keeps every column.
#[derive(Clone, Default)]
struct Head {
    code: Vec<char>,
    raw: Vec<char>,
    /// Where in the text each line of it starts, and which line that is.
    lines: Vec<(usize, usize)>,
}

impl Head {
    fn push(&mut self, line: usize, code: char, raw: char) {
        if self.code.len() == LONGEST_HEADER {
            // A long list of macros has no semicolon. What comes after it counts.
            *self = Self::default();
        }
        if self.code.is_empty() && code.is_whitespace() {
            return;
        }
        if self.lines.last().is_none_or(|(_, last)| *last != line) {
            self.lines.push((self.code.len(), line));
        }
        self.code.push(code);
        self.raw.push(raw);
    }

    fn line_of(&self, at: usize) -> usize {
        let after = self.lines.partition_point(|(start, _)| *start <= at);
        self.lines[after.saturating_sub(1)].1
    }

    fn last_line(&self) -> usize {
        let end = self.code.iter().rposition(|c| !c.is_whitespace());
        self.line_of(end.unwrap_or(0))
    }

    /// What was written from `from` on, on one line.
    fn text(&self, from: usize) -> String {
        let raw: String = self.raw[from..].iter().collect();
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// An open brace that declarations are read inside of.
#[derive(Clone)]
struct Scope {
    /// What it puts in front of the names in it. Nothing for `extern "C"` and for
    /// what has no name.
    name: Option<String>,
    is_type: bool,
    typedef: Option<Typedef>,
}

/// A `typedef struct {`, whose name comes after its closing brace.
#[derive(Clone)]
struct Typedef {
    line: usize,
    kind: Kind,
    tag: Option<String>,
}

/// Where the reading is. An `#else` goes back to where its `#if` was.
#[derive(Clone, Default)]
struct State {
    scopes: Vec<Scope>,
    /// Braces open in a body, or in a value when `in_value`.
    body: usize,
    in_value: bool,
    parens: usize,
    head: Head,
    /// Set when the types of an old-style definition's parameters are being read.
    old_style: bool,
    closed: Option<Typedef>,
}

/// How many `#if`s in one another go back to where they were, and how many scopes
/// are told apart. Each `#if` keeps a copy of what was read before it, so without
/// an end to that a file of nothing else takes all the memory there is.
const DEEPEST: usize = 64;

#[derive(Default)]
struct Reader {
    now: State,
    branches: Vec<State>,
    /// The `#if`s that are open beyond those.
    deeper: usize,
    found: Read,
}

/// What an opening brace opens.
enum Opens {
    Scope(Scope),
    Body,
    /// An initialiser, after which the declaration goes on.
    Value,
}

/// The declarations of a file, from its lines with comments and strings blanked,
/// and from the same lines as they were written.
pub(crate) fn read(structure: &[&str], raw: &[&str]) -> Read {
    let mut reader = Reader::default();
    let mut directive = false;
    for (no, line) in structure.iter().enumerate() {
        let continues = directive;
        directive =
            (continues || line.trim_start().starts_with('#')) && line.trim_end().ends_with('\\');
        if continues {
            continue;
        }
        let written = raw.get(no).copied().unwrap_or("");
        if let Some(rest) = line.trim_start().strip_prefix('#') {
            reader.directive(rest.trim_start(), written);
            continue;
        }
        if reader.is_lost_before(structure, no) {
            let scopes = std::mem::take(&mut reader.now.scopes);
            reader.now = State {
                scopes,
                ..State::default()
            };
        }
        let mut written = written.chars();
        for c in line.chars() {
            reader.take(no, c, written.next().unwrap_or(' '));
        }
        reader.take(no, ' ', ' ');
    }
    reader.found
}

impl Reader {
    fn directive(&mut self, directive: &str, written: &str) {
        let word: String = directive.chars().take_while(|c| in_name(*c)).collect();
        match word.as_str() {
            "if" | "ifdef" | "ifndef" if self.branches.len() == DEEPEST => self.deeper += 1,
            "if" | "ifdef" | "ifndef" => self.branches.push(self.now.clone()),
            "endif" if self.deeper > 0 => self.deeper -= 1,
            "else" | "elif" | "elifdef" | "elifndef" => {
                if self.deeper == 0
                    && let Some(before) = self.branches.last()
                {
                    self.now = before.clone();
                }
            }
            "endif" => {
                self.branches.pop();
            }
            "include" => self.found.includes.push(written.trim().to_string()),
            _ => {}
        }
    }

    /// Whether a function starts at the margin of line `no` while something is
    /// still open. A brace that a macro holds is not seen here, and one of those
    /// must not cost the rest of the file.
    fn is_lost_before(&self, structure: &[&str], no: usize) -> bool {
        let line = structure[no];
        if (self.now.body == 0 && self.now.parens == 0)
            || !line.starts_with(in_name)
            || line.contains(['=', ';'])
        {
            return false;
        }
        let Some((before, _)) = line.split_once('(') else {
            return false;
        };
        let words: Vec<&str> = before.split_whitespace().collect();
        if words.len() < 2 || NO_NAMES[..13].contains(&words[0]) {
            return false;
        }
        let next = structure[no + 1..].iter().find(|l| !l.trim().is_empty());
        line.trim_end().ends_with('{')
            || (line.trim_end().ends_with(')') && next.is_some_and(|l| l.starts_with('{')))
    }

    fn take(&mut self, line: usize, c: char, raw: char) {
        let now = &mut self.now;
        if now.body > 0 {
            match c {
                '{' => now.body += 1,
                '}' => now.body -= 1,
                _ => return,
            }
            if now.body == 0 && now.in_value {
                // Stands for the value, so that what comes next is seen to
                // follow one.
                now.head.push(line, '(', ' ');
                now.head.push(line, ')', ' ');
            }
            return;
        }
        match c {
            '(' | '[' => now.parens += 1,
            ')' | ']' => now.parens = now.parens.saturating_sub(1),
            _ if now.parens > 0 => {}
            '{' => return self.open(),
            '}' => {
                let scope = now.scopes.pop();
                now.head = Head::default();
                now.closed = scope.and_then(|scope| scope.typedef);
                return;
            }
            ';' => return self.end(line),
            ':' if ends_in_label(&now.head.code) => {
                now.head = Head::default();
                return;
            }
            _ => {}
        }
        now.head.push(line, c, raw);
    }

    fn open(&mut self) {
        let head = std::mem::take(&mut self.now.head);
        let opens = self.opened_by(&head);
        self.now.old_style = false;
        match opens {
            Opens::Scope(scope) if self.now.scopes.len() < DEEPEST => self.now.scopes.push(scope),
            Opens::Scope(_) | Opens::Body => {
                self.now.body = 1;
                self.now.in_value = false;
            }
            Opens::Value => {
                self.now.body = 1;
                self.now.in_value = true;
                self.now.head = head;
            }
        }
    }

    fn opened_by(&mut self, head: &Head) -> Opens {
        let transparent = |name| {
            Opens::Scope(Scope {
                name,
                is_type: false,
                typedef: None,
            })
        };
        let text = shape(&head.code);
        let whole: String = text.iter().collect();
        match whole.trim() {
            "" => return Opens::Body,
            "extern" => return transparent(None),
            _ => {}
        }
        if let Some((start, name, _)) = operator(&text) {
            self.declare(head, start, &name, Kind::Function, 0);
            return Opens::Body;
        }

        let groups = groups(&text);
        let first = groups.first().map_or(text.len(), |(open, _)| *open);
        if assignment(&text).is_some_and(|at| at < first) {
            return Opens::Value;
        }
        // A macro can stand in front of a type without a semicolon.
        let after = groups.last().map_or(0, |(_, close)| close + 1);
        if let Some(at) = word_at(&text, "namespace", after) {
            let name: String = text[at + "namespace".len()..]
                .iter()
                .filter(|c| !c.is_whitespace())
                .collect();
            let valid = name.split("::").all(AstIndex::is_valid_identifier);
            return transparent(valid.then_some(name));
        }
        if !self.now.old_style
            && let Some((at, word, kind)) = TYPES
                .iter()
                .filter_map(|(word, kind)| Some((word_at(&text, word, after)?, *word, *kind)))
                .min_by_key(|(at, _, _)| *at)
        {
            return self.type_opened(head, &text, at, word, kind);
        }

        let limit = end_of_header(&text, &groups);
        if limit.initialises
            && head
                .code
                .iter()
                .rfind(|c| !c.is_whitespace())
                .is_some_and(|c| in_name(*c) || *c == '>')
        {
            // `: depth{d}`, a member and not the body.
            return Opens::Value;
        }
        let Some(name) = function_name(&text, &groups, limit.at) else {
            return Opens::Value;
        };
        if !name.typed && is_test_macro(&name.text) {
            if name.text.contains("SUITE") {
                return transparent(None);
            }
            if let Some(title) = title_of(head, &text, name.group, &name.text) {
                self.declare(head, name.start, &title, Kind::Test, name.from);
                return Opens::Body;
            }
        }
        self.declare(head, name.start, &name.text, Kind::Function, name.from);
        Opens::Body
    }

    fn type_opened(
        &mut self,
        head: &Head,
        text: &[char],
        at: usize,
        word: &str,
        kind: Kind,
    ) -> Opens {
        let header: String = text[at + word.len()..].iter().collect();
        let (name, bases) = match single_colon(&header) {
            Some(colon) => (&header[..colon], &header[colon + 1..]),
            None => (header.as_str(), ""),
        };
        let name = name
            .split_whitespace()
            .rfind(|w| !matches!(*w, "final" | "sealed" | "abstract" | "class" | "struct"))
            .map(|w| w.trim_start_matches(':').to_string())
            .filter(|w| w.split("::").all(AstIndex::is_valid_identifier));
        let typedef = word_at(text, "typedef", 0).map(|_| Typedef {
            line: head.line_of(0),
            kind,
            tag: name.clone(),
        });

        if let Some(name) = &name {
            self.declare(head, at, name, kind, 0);
            let declared = self.found.declared.last_mut().expect("just declared");
            declared.bases = bases
                .split(',')
                .filter_map(|base| {
                    base.split_whitespace().rfind(|w| {
                        !matches!(*w, "public" | "protected" | "private" | "virtual" | "...")
                    })
                })
                .map(str::to_string)
                .collect();
        }
        if kind == Kind::Enum {
            return Opens::Value;
        }
        Opens::Scope(Scope {
            name,
            is_type: true,
            typedef,
        })
    }

    /// A `;` at the level of declarations.
    fn end(&mut self, line: usize) {
        let head = std::mem::take(&mut self.now.head);
        let old_style = std::mem::take(&mut self.now.old_style);
        if let Some(typedef) = self.now.closed.take() {
            let names: String = head.code.iter().collect();
            let name = names.split(',').next().unwrap_or("").trim();
            let name = name.trim_start_matches(['*', ' ']);
            if AstIndex::is_valid_identifier(name) && typedef.tag.as_deref() != Some(name) {
                self.found.declared.push(Declared {
                    name: self.scoped(name),
                    kind: typedef.kind,
                    first: typedef.line,
                    last: typedef.line,
                    signature: format!("typedef {} {name}", typedef.kind.word()),
                    bases: Vec::new(),
                });
            }
            return;
        }

        let text = shape(&head.code);
        if word_at(&text, "typedef", 0) == Some(0) {
            return self.alias(&head, &text);
        }
        if word_at(&text, "friend", 0).is_some() || word_at(&text, "using", 0).is_some() {
            return;
        }
        if let Some((start, name, _)) = operator(&text) {
            if !is_deleted(&text) {
                self.declare(&head, start, &name, Kind::Prototype, 0);
            }
            return;
        }
        let groups = groups(&text);
        let Some((first, _)) = groups.first() else {
            return;
        };
        if assignment(&text).is_some_and(|at| at < *first) || is_deleted(&text) {
            return;
        }
        if old_style || starts_old_style(&text, &groups) {
            self.now.old_style = true;
            self.now.head = head;
            self.now.head.push(line, ' ', ' ');
            return;
        }
        let limit = end_of_header(&text, &groups).at;
        let Some(name) = function_name(&text, &groups, limit) else {
            return;
        };
        let last = name.text.rsplit("::").next().unwrap_or("");
        let makes_its_type = self.now.scopes.last().is_some_and(|scope| {
            scope.is_type && scope.name.as_deref() == Some(last.trim_start_matches('~'))
        });
        if (name.typed && !is_macro(last)) || makes_its_type {
            self.declare(&head, name.start, &name.text, Kind::Prototype, name.from);
        }
    }

    /// `typedef enum { A } color_t`, `typedef struct node node_t` and
    /// `typedef int (*compare_t)(int)`.
    fn alias(&mut self, head: &Head, text: &[char]) {
        let all: String = text.iter().collect();
        let words = |text: &str| -> Vec<String> {
            text.split(|c: char| !in_name(c))
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        };
        let pointer = all.split_once("(*").map(|(_, rest)| words(rest));
        let name = match pointer {
            Some(rest) => rest.into_iter().next(),
            None => words(all.split('[').next().unwrap_or("")).pop(),
        };
        let Some(name) = name.filter(|name| AstIndex::is_valid_identifier(name)) else {
            return;
        };
        // `typedef struct node node` gives the type no other name than it has.
        if words(&all).iter().filter(|word| **word == name).count() > 1 {
            return;
        }
        let is_enum = word_at(text, "enum", 0).is_some() && all.contains("()");
        let kind = if is_enum { Kind::Enum } else { Kind::Type };
        self.declare(head, 0, &name, kind, 0);
    }

    fn scoped(&self, name: &str) -> String {
        let around = self.now.scopes.iter().filter_map(|s| s.name.as_deref());
        around.chain([name]).collect::<Vec<_>>().join("::")
    }

    /// Add what `head` declares. `start` is where its name is and `from` where
    /// what belongs to it starts.
    fn declare(&mut self, head: &Head, start: usize, name: &str, kind: Kind, from: usize) {
        self.found.declared.push(Declared {
            name: self.scoped(name),
            kind,
            first: head.line_of(start),
            last: head.last_line(),
            signature: head.text(from),
            bases: Vec::new(),
        });
    }
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Function => "function",
            Kind::Prototype => "declaration",
            Kind::Test => "test",
            Kind::Class => "class",
            Kind::Struct => "struct",
            Kind::Union => "union",
            Kind::Enum => "enum",
            Kind::Type => "type",
        }
    }
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `word` is in `text`, on its own, at or after `from`.
fn word_at(text: &[char], word: &str, from: usize) -> Option<usize> {
    let word: Vec<char> = word.chars().collect();
    (from..(text.len() + 1).saturating_sub(word.len())).find(|&i| {
        text[i..i + word.len()] == word[..]
            && !(i > 0 && in_name(text[i - 1]))
            && !text.get(i + word.len()).copied().is_some_and(in_name)
    })
}

/// The end of the bracket that opens at `at`.
fn closing(text: &[char], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.iter().enumerate().skip(at) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `code` with attributes, template headers and template arguments blanked, so
/// that the parentheses left are parameter lists.
fn shape(code: &[char]) -> Vec<char> {
    let mut text = code.to_vec();
    let blank = |text: &mut Vec<char>, from: usize, to: usize| text[from..=to].fill(' ');
    for word in ATTRIBUTES {
        let mut from = 0;
        while let Some(at) = word_at(&text, word, from) {
            from = at + word.len();
            let open = (from..text.len()).find(|&i| !text[i].is_whitespace());
            if let Some(open) = open.filter(|&i| text[i] == '(')
                && let Some(close) = closing(&text, open)
            {
                blank(&mut text, at, close);
            }
        }
    }
    for at in 0..text.len().saturating_sub(1) {
        if text[at] == '[' && text[at + 1] == '[' {
            // One that does not close leaves none after it that does.
            let Some(close) = closing(&text, at) else {
                break;
            };
            blank(&mut text, at, close);
        }
    }
    let mut at = 0;
    while at < text.len() {
        if text[at] == '<'
            && let Some(close) = closing_angle(&text, at)
        {
            let header = word_at(&text[..at], "template", 0).filter(|&word| {
                text[word + "template".len()..at]
                    .iter()
                    .all(|c| c.is_whitespace())
            });
            blank(&mut text, header.unwrap_or(at), close);
            at = close;
        }
        at += 1;
    }
    text
}

/// The end of the template arguments that open at `at`, unless what is there
/// compares or shifts.
fn closing_angle(text: &[char], at: usize) -> Option<usize> {
    let before = text[..at].iter().rposition(|c| !c.is_whitespace())?;
    let word = "operator".len();
    let is_operator =
        before + 1 >= word && word_at(&text[..at], "operator", before + 1 - word).is_some();
    if !in_name(text[before]) || is_operator {
        return None;
    }
    let mut depth = 0usize;
    let mut i = at;
    while i < text.len() {
        match text[i] {
            '(' | '[' => i = closing(text, i)?,
            '<' => depth += 1,
            '>' if text[i - 1] != '-' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            ')' | ']' | '{' | '}' | ';' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

/// The parentheses that are in no other bracket.
fn groups(text: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if matches!(text[at], '(' | '[' | '{') {
            let Some(close) = closing(text, at) else {
                break;
            };
            if text[at] == '(' {
                found.push((at, close));
            }
            at = close;
        }
        at += 1;
    }
    found
}

/// Where a declaration is given a value.
fn assignment(text: &[char]) -> Option<usize> {
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            '(' | '[' | '{' => at = closing(text, at)?,
            '=' => return Some(at),
            _ => {}
        }
        at += 1;
    }
    None
}

fn is_deleted(text: &[char]) -> bool {
    word_at(text, "delete", 0).is_some()
}

/// The first colon that is no part of a `::`.
fn single_colon(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find(|&i| {
        bytes[i] == b':' && bytes.get(i + 1) != Some(&b':') && !(i > 0 && bytes[i - 1] == b':')
    })
}

struct Limit {
    /// Where what follows the parameters starts: a return type, a value, or the
    /// members a constructor initialises.
    at: usize,
    initialises: bool,
}

fn end_of_header(text: &[char], groups: &[(usize, usize)]) -> Limit {
    let mut limit = Limit {
        at: text.len(),
        initialises: false,
    };
    let Some((_, end)) = groups.first() else {
        return limit;
    };
    let mut at = end + 1;
    while at < text.len() {
        match text[at] {
            '(' | '[' | '{' => at = closing(text, at).unwrap_or(text.len()),
            ':' if text.get(at + 1) == Some(&':') => at += 1,
            ':' => {
                limit.initialises = true;
                limit.at = at;
                break;
            }
            '-' if text.get(at + 1) == Some(&'>') => {
                limit.at = at;
                break;
            }
            '=' => {
                limit.at = at;
                break;
            }
            _ => {}
        }
        at += 1;
    }
    limit
}

struct Name {
    text: String,
    start: usize,
    /// Its parameter list.
    group: (usize, usize),
    /// Whether something stands before it, as a return type does.
    typed: bool,
    /// Where what belongs to it starts.
    from: usize,
}

/// The name in front of the parameter list. Macros put parentheses before a
/// declaration and after it, so it is the first name with a type in front, or
/// else, for a constructor or a test, the first there is.
fn function_name(text: &[char], groups: &[(usize, usize)], limit: usize) -> Option<Name> {
    let mut chosen: Option<Name> = None;
    let mut from = 0;
    for group in groups.iter().filter(|(open, _)| *open < limit) {
        if let Some((start, name)) = name_before(text, group.0) {
            let typed = text[from..start].iter().any(|c| !c.is_whitespace());
            if typed || chosen.is_none() {
                chosen = Some(Name {
                    text: name,
                    start,
                    group: *group,
                    typed,
                    from,
                });
            }
            if typed {
                break;
            }
        }
        from = group.1 + 1;
    }
    chosen
}

/// The name that ends before `end`, with the types it is qualified by.
fn name_before(text: &[char], end: usize) -> Option<(usize, String)> {
    let blanks_before = |mut at: usize| {
        while at > 0 && text[at - 1].is_whitespace() {
            at -= 1;
        }
        at
    };
    let mut parts: Vec<String> = Vec::new();
    let mut at = blanks_before(end);
    let mut first = at;
    loop {
        let stop = at;
        while at > 0 && in_name(text[at - 1]) {
            at -= 1;
        }
        if at == stop {
            break;
        }
        if at > 0 && text[at - 1] == '~' {
            at -= 1;
        }
        parts.push(text[at..stop].iter().collect());
        first = at;
        at = blanks_before(at);
        if at < 2 || text[at - 1] != ':' || text[at - 2] != ':' {
            break;
        }
        at = blanks_before(at - 2);
    }
    parts.reverse();
    let last = parts.last()?;
    let valid = parts
        .iter()
        .all(|part| AstIndex::is_valid_identifier(part.trim_start_matches('~')));
    (valid && !NO_NAMES.contains(&last.as_str())).then(|| (first, parts.join("::")))
}

/// An overloaded operator: where it is, its name, and its parameter list.
fn operator(text: &[char]) -> Option<(usize, String, usize)> {
    let at = word_at(text, "operator", 0)?;
    let after = at + "operator".len();
    let mut open = (after..text.len()).find(|&i| text[i] == '(')?;
    let mut symbol: String = text[after..open].iter().collect();
    if symbol.trim().is_empty() {
        let close = closing(text, open)?;
        symbol = "()".to_string();
        open = (close + 1..text.len()).find(|&i| text[i] == '(')?;
    }
    let symbol = symbol.split_whitespace().collect::<Vec<_>>().join(" ");
    let gap = if symbol.starts_with(in_name) { " " } else { "" };
    let name = format!("operator{gap}{symbol}");
    let qualified = at >= 2 && text[at - 1] == ':' && text[at - 2] == ':';
    match qualified.then(|| name_before(text, at - 2)).flatten() {
        Some((start, owner)) => Some((start, format!("{owner}::{name}"), open)),
        None => Some((at, name, open)),
    }
}

/// Whether this is a definition from before prototypes, `int add(a, b) int a;`,
/// at the end of the first of its parameters' types.
fn starts_old_style(text: &[char], groups: &[(usize, usize)]) -> bool {
    let Some(&(open, close)) = groups.last() else {
        return false;
    };
    let named = name_before(text, open).is_some_and(|(_, name)| !is_macro(&name));
    let parameters: String = text[open + 1..close].iter().collect();
    let tail: String = text[close + 1..].iter().collect();
    let tail: Vec<&str> = tail.split_whitespace().collect();
    named
        && parameters
            .split(',')
            .all(|p| AstIndex::is_valid_identifier(p.trim()))
        && !matches!(parameters.trim(), "void" | "int" | "char" | "long")
        && tail.len() >= 2
        && AstIndex::is_valid_identifier(tail[0])
        && !matches!(tail[0], "const" | "override" | "final" | "noexcept")
        && !is_macro(tail[0])
}

/// By the convention that macros are written in capitals.
fn is_macro(name: &str) -> bool {
    name.len() > 1
        && name.chars().any(|c| c.is_ascii_uppercase())
        && !name.chars().any(|c| c.is_ascii_lowercase())
}

/// GoogleTest's TEST_F, Catch2's TEST_CASE, Boost's BOOST_AUTO_TEST_CASE and the
/// others are named alike.
fn is_test_macro(name: &str) -> bool {
    matches!(name, "Test" | "SCENARIO" | "SCENARIO_METHOD")
        || (is_macro(name) && name.contains("TEST"))
}

/// What the framework calls the test that a macro declares: its title, or
/// `Suite.Name`, which is what `--gtest_filter` takes.
fn title_of(head: &Head, text: &[char], group: (usize, usize), macro_name: &str) -> Option<String> {
    let written = &head.raw[group.0 + 1..group.1];
    if let Some(open) = written.iter().position(|c| *c == '"') {
        let rest: String = written[open + 1..].iter().collect();
        let title = AstIndex::title_in_key(rest.split('"').next().unwrap_or(""));
        return (!title.is_empty()).then_some(title);
    }
    let arguments: String = text[group.0 + 1..group.1].iter().collect();
    let mut names = arguments.split(',').map(str::trim);
    let first = names.next().filter(|n| AstIndex::is_valid_identifier(n))?;
    match names.next().filter(|n| AstIndex::is_valid_identifier(n)) {
        // Boost names the test first, and what it runs in after that.
        Some(second) if !macro_name.starts_with("BOOST") => Some(format!("{first}.{second}")),
        _ => Some(first.to_string()),
    }
}

/// Whether what was read so far is `public` or one like it, before its colon.
fn ends_in_label(code: &[char]) -> bool {
    let end = code.iter().rposition(|c| !c.is_whitespace());
    let end = end.map_or(0, |i| i + 1);
    let start = code[..end].iter().rposition(|c| !in_name(*c));
    let word: String = code[start.map_or(0, |i| i + 1)..end].iter().collect();
    matches!(
        word.as_str(),
        "public" | "private" | "protected" | "signals" | "slots" | "Q_SIGNALS" | "Q_SLOTS"
    )
}

impl AstIndex {
    pub(crate) fn parse_c_cpp_content(
        &self,
        file_path: &str,
        content: &str,
        nodes_count: &mut usize,
    ) {
        let clean = Self::strip_comments_and_strings(content, Self::extension_of(file_path));
        let structure: Vec<&str> = clean.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let Read { declared, includes } = read(&structure, &raw);

        // In a file that declares its tests by macro, a function is a helper of
        // theirs. Elsewhere a framework may run any function in a test's file.
        let by_macro = declared.iter().any(|d| d.kind == Kind::Test);
        let in_a_test = Self::is_test_path_or_file(file_path) && !by_macro;
        for one in &declared {
            if one.kind == Kind::Prototype && declared.iter().any(|d| defines(d, one)) {
                continue;
            }
            let short = one.name.rsplit("::").next().unwrap_or("");
            let is_test = one.kind == Kind::Function && (in_a_test || short.starts_with("test_"));
            let kind = if is_test { Kind::Test } else { one.kind };
            let symbol = format!("{file_path}::{}", one.name);
            for base in &one.bases {
                let base_name = base.rsplit("::").next().unwrap_or(base);
                for child in [symbol.as_str(), short] {
                    self.register_inheritance(child, base);
                    self.register_inheritance(child, base_name);
                }
            }
            // The signature stops at the brace, so the line it is on goes into the
            // hash with the rest: a body can be on it.
            let first = raw.get(one.first).copied().unwrap_or_default();
            let body = Self::body_of(&raw, &structure, one.first);
            self.index_node_at(
                &symbol,
                kind.word(),
                &one.signature,
                &format!("{first}\n{body}"),
                includes.clone(),
                Some((one.first, one.last)),
            );
            *nodes_count += 1;
        }
    }

    /// Take out the prototypes of functions that the tree defines. The two are
    /// one function, and a name that stood for both was refused as ambiguous.
    pub(crate) fn drop_prototypes_of_what_is_defined(&self) {
        let name_of = |key: &str| key.split_once("::").map(|(_, name)| name.to_string());
        let short = |name: &str| name.rsplit("::").next().unwrap_or("").to_string();
        let mut nodes = self.nodes.write().unwrap();
        let mut owner = self.symbol_to_file.write().unwrap();
        let mut defined: std::collections::HashMap<String, Vec<String>> = Default::default();
        let mut prototypes = Vec::new();
        for (key, node) in nodes.iter() {
            let in_c = owner
                .get(key)
                .is_some_and(|file| Self::C_FAMILY.contains(&Self::extension_of(file)));
            let Some(name) = name_of(key).filter(|_| in_c) else {
                continue;
            };
            match node.kind.as_str() {
                "declaration" => prototypes.push((key.clone(), name)),
                "function" | "test" => defined.entry(short(&name)).or_default().push(name),
                _ => {}
            }
        }
        let mut files = self.file_to_symbols.write().unwrap();
        for (key, name) in prototypes {
            // A source file can name the namespace of what it defines or be in it.
            let same = |other: &String| is_end_of(other, &name) || is_end_of(&name, other);
            if !defined
                .get(&short(&name))
                .is_some_and(|d| d.iter().any(same))
            {
                continue;
            }
            nodes.remove(&key);
            if let Some(symbols) = owner.remove(&key).and_then(|file| files.get_mut(&file)) {
                symbols.retain(|symbol| *symbol != key);
            }
        }
    }
}

fn is_end_of(name: &str, longer: &str) -> bool {
    longer
        .strip_suffix(name)
        .is_some_and(|before| before.is_empty() || before.ends_with("::"))
}

fn defines(one: &Declared, prototype: &Declared) -> bool {
    one.kind == Kind::Function
        && (is_end_of(&one.name, &prototype.name) || is_end_of(&prototype.name, &one.name))
}
