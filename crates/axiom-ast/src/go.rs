//! What a Go file declares, and what each of it depends on.
//!
//! Go says what a name means more exactly than most languages do. One that stands
//! alone is of the package, which is the directory, and one behind an import is of
//! that package. So what depends on what is worked out here, in `settle`, by key and
//! not by name, once every file is read. Only the method of a value that has no type
//! written next to it goes by its name alone.

use crate::AstIndex;
use crate::extents::share;
use crate::sources::inside;
use crate::tokens::{Kind, Strings, Text};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// A file, as far as other files have a part in what it means.
#[derive(Default)]
pub(crate) struct File {
    package: String,
    /// Whether `go test` compiles it.
    is_test: bool,
    /// The name each is given here, if any, and its path.
    imports: Vec<(Option<String>, String)>,
    declared: Vec<Declared>,
    /// What `var _ = Describe(...)` runs when the package starts, which is in no symbol.
    unnamed: Vec<Declared>,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Type,
    Test,
    Main,
    Init,
    /// A method that the framework of a suite runs before or after its tests.
    SetUp,
    Other,
}

struct Declared {
    key: String,
    name: String,
    /// The type a method is of.
    of: Option<String>,
    what: What,
    /// What `Mention::On` means.
    values: Vec<Value>,
    /// The type of each of its results, where that is a name.
    gives: Vec<Option<Type>>,
    mentions: BTreeSet<Mention>,
    /// The first one of the same statement, which has the mentions of all.
    with: Option<String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Mention {
    /// `name`
    Bare(String),
    /// `gate.name`, where `gate` can be an import.
    Of(String, String),
    /// `.name` of anything else.
    Member(String),
    /// `.name` of something whose type is known, by which of the values it is.
    On(usize, String),
}

/// `*gate.Gate`: a type by its name.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Type {
    import: Option<String>,
    name: String,
    is_pointer: bool,
}

/// What a value is, where that is written next to it.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Value {
    Is(Type),
    /// `Gate{}` or `new(Gate)`, so it is no interface.
    Made(Type),
    /// What a function of this name gives, by its place among the results.
    GivenBy(Type, usize),
}

/// The types of Go's own that are written the most and are no interface.
const MADE_BY_GO: &[(&str, &str)] = &[
    ("bytes", "Buffer"),
    ("strings", "Builder"),
    ("sync", "Mutex"),
    ("sync", "Once"),
    ("sync", "RWMutex"),
    ("sync", "WaitGroup"),
];

/// How many declarations of one name are told apart. There can be one for each system.
const FEW: usize = 4;

/// The methods that Go's own packages call, on whatever they are handed.
const CALLED_BY_GO: &[&str] = &[
    "Close",
    "Error",
    "Format",
    "GoString",
    "Is",
    "As",
    "Len",
    "Less",
    "MarshalBinary",
    "MarshalJSON",
    "MarshalText",
    "Pop",
    "Push",
    "Read",
    "ReadFrom",
    "RoundTrip",
    "Scan",
    "ServeHTTP",
    "Set",
    "String",
    "Swap",
    "UnmarshalBinary",
    "UnmarshalJSON",
    "UnmarshalText",
    "Unwrap",
    "Value",
    "Write",
    "WriteTo",
];

const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// A parameter: its name and its type, where that is a name.
type Parameter = (Option<String>, Option<Type>);

struct Reader<'a> {
    path: &'a str,
    text: Text,
    lines: &'a [&'a str],
    /// Every `func` at the start of a line.
    functions: Vec<usize>,
    file: File,
    index: &'a AstIndex,
    count: usize,
}

/// What the names in a function mean that are its own, block by block.
struct Local {
    values: Vec<Value>,
    /// Where each value is in the list above.
    known: HashMap<Value, usize>,
    /// Which value each name is, if any that is known, and the innermost last.
    names: HashMap<String, Vec<Option<usize>>>,
    /// Those around the place that is read. The first has the parameters.
    blocks: Vec<Block>,
    /// The parameters of a function in this one, by the brace that opens its body.
    closures: HashMap<usize, Vec<Parameter>>,
}

#[derive(Default)]
struct Block {
    /// Of an `if`, a `for` or a `switch`, from its first word to the end of all of it.
    is_header: bool,
    names: Vec<String>,
    /// Those that the statement declares which is read. They mean what they did
    /// until it is over.
    waiting: Vec<(String, Option<Value>)>,
}

/// How far the body of a function in another is looked for.
const LONGEST_RESULT: usize = 64;

impl Text {
    /// Whether what starts on the line after token `i` goes on with it.
    fn is_open_ended(&self, i: usize) -> bool {
        match self.kind(i) {
            Some(Kind::Mark(c @ ('+' | '-'))) => !(i > 0 && self.is(i - 1, c)),
            Some(Kind::Mark(c)) => !")]}".contains(c),
            _ => false,
        }
    }

    /// The end of the statement that starts at `i`, which goes no further than `to`.
    fn end_of_statement(&self, i: usize, to: usize) -> usize {
        let mut at = i;
        while at < to && !self.is(at, ';') {
            if at > i && self.is_fresh(at) && !self.is_open_ended(at - 1) {
                break;
            }
            at = self.past(at).unwrap_or(at + 1);
        }
        at.min(to)
    }

    /// The names that `:=` at `i` binds, and where the first of them is.
    fn bound_before(&self, i: usize) -> (Vec<String>, usize) {
        let (mut names, mut at) = (Vec::new(), i);
        while at > 0
            && let Some(name) = self.name(at - 1)
        {
            names.push(name);
            at -= 1;
            if at < 2 || !self.is(at - 1, ',') {
                break;
            }
            at -= 1;
        }
        (names, at)
    }

    /// Where the result of a function ends whose parameters end before `i`, and whether
    /// a body starts there. Nothing when that is further than `most` tokens away.
    fn past_result(&self, i: usize, most: usize) -> Option<(usize, bool)> {
        let mut at = i;
        for _ in 0..most {
            let is_type = self.is_word(at, "struct") || self.is_word(at, "interface");
            at += usize::from(is_type && self.is(at + 1, '{'));
            // The next line is another statement, and so is what follows these.
            match self.kind(at).filter(|_| !self.is_fresh(at)) {
                None | Some(Kind::Mark(';' | ',' | '=' | ')' | ']' | '}')) => {
                    return Some((at, false));
                }
                Some(Kind::Mark('{')) if !is_type => return Some((at, true)),
                _ => at = self.past(at).unwrap_or(at + 1),
            }
        }
        None
    }

    /// The type of each result, from token `from` up to `to`.
    fn results(&self, from: usize, to: usize) -> Vec<Option<Type>> {
        match self.is(from, '(') {
            true => self
                .parameters(from)
                .into_iter()
                .map(|(_, of)| of)
                .collect(),
            false => vec![self.type_named(from, to)],
        }
    }

    /// Whether a value can end before `i`.
    fn is_past_value(&self, i: usize) -> bool {
        self.is_fresh(i) || matches!(self.kind(i), Some(Kind::Mark(';' | '{' | '}' | ')')))
    }

    fn binds(&self, i: usize) -> bool {
        self.is(i, ':') && self.is(i + 1, '=')
    }

    /// The type from token `from` up to `to`, when it is a name.
    fn type_named(&self, from: usize, to: usize) -> Option<Type> {
        let is_pointer = self.is(from, '*');
        let mut at = from + usize::from(is_pointer);
        let mut name = self.name(at)?;
        let mut import = None;
        at += 1;
        if self.is(at, '.') {
            import = Some(std::mem::replace(&mut name, self.name(at + 1)?));
            at += 2;
        }
        if self.is(at, '[') {
            at = self.past(at)?;
        }
        (at == to && !KEYWORDS.contains(&name.as_str())).then_some(Type {
            import,
            name,
            is_pointer,
        })
    }

    /// The parameters in the bracket that opens at `open`.
    fn parameters(&self, open: usize) -> Vec<Parameter> {
        let Some(past) = self.past(open) else {
            return Vec::new();
        };
        let (mut parts, mut from, mut at) = (Vec::new(), open + 1, open + 1);
        while at < past {
            if self.is(at, ',') || at + 1 == past {
                if at > from {
                    parts.push((from, at));
                }
                from = at + 1;
            }
            at = self.past(at).unwrap_or(at + 1);
        }
        // `a int` has a name, and so has `a [3]int`. `Stack[int]` has none.
        let has_name = |(from, to): &(usize, usize)| {
            let after = from + 1;
            let first = self.name(*from);
            first.is_some_and(|name| !KEYWORDS.contains(&name.as_str()))
                && after < *to
                && !self.is(after, '.')
                && !(self.is(after, '[') && self.past(after) == Some(*to))
        };
        if !parts.iter().any(has_name) {
            let types = parts.iter().map(|(from, to)| self.type_named(*from, *to));
            return types.map(|of| (None, of)).collect();
        }
        // In `a, b int` the first has the type of the second.
        let mut last = None;
        let mut all: Vec<Parameter> = Vec::new();
        for part in parts.iter().rev() {
            if has_name(part) {
                last = self.type_named(part.0 + 1, part.1);
            }
            all.push((self.name(part.0), last.clone()));
        }
        all.reverse();
        all
    }
}

impl Local {
    fn of(given: Vec<Parameter>) -> Self {
        let mut local = Self {
            values: Vec::new(),
            known: HashMap::new(),
            names: HashMap::new(),
            blocks: vec![Block::default()],
            closures: HashMap::new(),
        };
        local.take(given);
        local
    }

    fn has(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|all| !all.is_empty())
    }

    /// The value that `name` is here, when it is known.
    fn value_of(&self, name: &str) -> Option<usize> {
        self.names.get(name)?.last().copied().flatten()
    }

    fn block(&mut self) -> &mut Block {
        self.blocks.last_mut().expect("the first is never closed")
    }

    fn add(&mut self, name: String, value: Option<Value>) {
        let value = value.map(|value| {
            let next = self.values.len();
            let place = *self.known.entry(value.clone()).or_insert(next);
            if place == next {
                self.values.push(value);
            }
            place
        });
        self.block().names.push(name.clone());
        self.names.entry(name).or_default().push(value);
    }

    fn take(&mut self, given: Vec<Parameter>) {
        for (name, of) in given {
            if let Some(name) = name {
                self.add(name, of.map(Value::Is));
            }
        }
    }

    /// The statement is over, so what it declares is there.
    fn settle(&mut self) {
        for (name, value) in std::mem::take(&mut self.block().waiting) {
            self.add(name, value);
        }
    }

    fn open(&mut self, is_header: bool) {
        self.blocks.push(Block {
            is_header,
            ..Block::default()
        });
    }

    /// Forget what the innermost block has.
    fn clear(&mut self) {
        for name in std::mem::take(&mut self.block().names) {
            if let Some(all) = self.names.get_mut(&name) {
                all.pop();
            }
        }
    }

    fn close(&mut self) {
        if self.blocks.len() > 1 {
            self.clear();
            self.blocks.pop();
        }
    }

    fn end_headers(&mut self) {
        while self.block().is_header {
            self.close();
        }
    }
}

impl Reader<'_> {
    fn read(&mut self) {
        let mut at = 0;
        while at < self.text.tokens.len() {
            let word = self.text.word(at).unwrap_or_default();
            let next = match word.as_str() {
                "package" if self.file.package.is_empty() => {
                    self.file.package = self.text.name(at + 1).unwrap_or_default();
                    Some(at + 2)
                }
                "func" => self.function(at),
                "import" | "type" | "var" | "const" => Some(self.group(at, &word)),
                _ => self.text.past(at),
            };
            at = next.unwrap_or(at + 1).max(at + 1);
        }
    }

    /// Where what starts at `at` ends when a bracket in it does not close.
    fn cut_short(&self, at: usize) -> usize {
        let next = self.functions.partition_point(|i| *i <= at);
        let end = self.functions.get(next).copied();
        end.unwrap_or(self.text.tokens.len())
    }

    fn function(&mut self, start: usize) -> Option<usize> {
        let text = &self.text;
        let mut at = start + 1;
        let mut given = Vec::new();
        let mut of = None;
        // The names of types that are any type.
        let mut open_types = HashSet::new();
        if text.is(at, '(') {
            given = text.parameters(at);
            let receiver = given.first().and_then(|(_, of)| of.as_ref())?;
            of = Some(receiver.name.clone());
            let past = text.past(at)?;
            let bracket = (at..past).find(|at| text.is(*at, '['));
            open_types.extend((bracket.unwrap_or(past)..past).filter_map(|at| text.name(at)));
            at = past;
        }
        let name = text.name(at)?;
        at += 1;
        if text.is(at, '[') {
            let names = text.parameters(at).into_iter();
            open_types.extend(names.filter_map(|(name, _)| name));
            at = text.past(at)?;
        }
        if !text.is(at, '(') {
            return None;
        }
        let parameters = text.parameters(at);
        let mut what = self.what(&name, of.is_some(), &parameters);
        given.extend(parameters);
        at = text.past(at)?;
        // The body starts on the line that the result is on. A function in assembly
        // has none.
        let result = at;
        let (past, has_body) = text.past_result(at, usize::MAX)?;
        let body = has_body.then_some(past);
        at = past;
        let mut gives = text.results(result, at);
        if text.is(result, '(') {
            given.extend(text.parameters(result));
        }
        let types = given.iter_mut().map(|(_, of)| of).chain(&mut gives);
        for of in types {
            let is_open = |of: &Type| of.import.is_none() && open_types.contains(&of.name);
            if of.as_ref().is_some_and(is_open) {
                *of = None;
            }
        }
        let end = match body {
            Some(open) => text.past(open).unwrap_or_else(|| self.cut_short(start)),
            None => at,
        };
        if name == "_" {
            return Some(end);
        }
        if name.starts_with("Example") && !self.says_output(start, end) {
            what = What::Other;
        }
        let kind = match (what, &of) {
            (What::Test, _) => "test",
            (_, Some(_)) => "method",
            _ => "function",
        };
        let mut local = Local::of(given);
        let mentions = self.mentions((start + 1, body.unwrap_or(end), end), &mut local, false);
        let one = Declared {
            key: self.key(of.as_deref(), &name),
            name,
            of,
            what,
            values: local.values,
            gives,
            mentions,
            with: None,
        };
        self.declare(one, kind, (start, at.max(start + 1), end), 0);
        Some(end)
    }

    /// What `go test` takes a function for.
    fn what(&self, name: &str, is_method: bool, given: &[Parameter]) -> What {
        if name == "init" && !is_method && given.is_empty() {
            return What::Init;
        }
        let begins = |start: &str| {
            let rest = name.strip_prefix(start);
            rest.is_some_and(|rest| !rest.starts_with(char::is_lowercase))
        };
        if !self.file.is_test {
            return What::Other;
        }
        let takes = |name: &str| match given {
            [(_, Some(of))] => of.is_pointer && of.name == name,
            _ => false,
        };
        let is_test = match is_method {
            // What the test of a suite is handed is up to its framework.
            true => begins("Test") && given.len() <= 1,
            false => {
                (begins("Test") && takes("T"))
                    || (begins("Benchmark") && takes("B"))
                    || (begins("Fuzz") && takes("F"))
                    || (begins("Example") && given.is_empty())
            }
        };
        let sets_up = |name: &str| {
            let name = name.to_lowercase();
            let starts = ["setup", "teardown", "beforetest", "aftertest"];
            starts.iter().any(|start| name.starts_with(start))
        };
        match is_test {
            true => What::Test,
            false if name == "TestMain" && takes("M") => What::Main,
            false if is_method && sets_up(name) => What::SetUp,
            false => What::Other,
        }
    }

    /// Whether an example says what it prints. One that does not is compiled and not
    /// run.
    fn says_output(&self, start: usize, end: usize) -> bool {
        let first = self.text.line(start);
        let last = self.text.line(end.max(start + 1) - 1);
        let lines = self.lines.get(first..=last).unwrap_or_default();
        let mut comments = lines
            .iter()
            .filter_map(|line| line.trim().strip_prefix("//"));
        comments.any(|said| {
            let said = said.trim().to_lowercase();
            said.starts_with("output:") || said.starts_with("unordered output:")
        })
    }

    fn key(&self, of: Option<&str>, name: &str) -> String {
        match of {
            Some(of) => format!("{}::{of}::{name}", self.path),
            None => format!("{}::{name}", self.path),
        }
    }

    /// Read `import`, `type`, `var` or `const` at `at`, with one after it or a bracket
    /// full of them.
    fn group(&mut self, at: usize, word: &str) -> usize {
        if !self.text.is(at + 1, '(') {
            let end = self.text.end_of_statement(at + 1, self.text.tokens.len());
            self.one_of(at, at + 1, end, word, 0);
            return end;
        }
        let close = self.text.closes[at + 1];
        let to = close.unwrap_or_else(|| self.cut_short(at));
        let (mut from, mut place) = (at + 2, 0);
        // A constant without a value has the expression of the one that last had one, and
        // counts from it.
        let mut said: Option<String> = None;
        while from < to {
            let end = self.text.end_of_statement(from, to);
            if end == from {
                from += 1;
                continue;
            }
            place += 1;
            let first = self.file.declared.len();
            let has_value = self.one_of(from, from, end, word, place);
            if let Some(one) = self
                .file
                .declared
                .get_mut(first)
                .filter(|_| word == "const")
            {
                match &said {
                    Some(said) if !has_value => {
                        one.mentions.insert(Mention::Bare(said.clone()));
                    }
                    _ => said = Some(one.name.clone()),
                }
            }
            from = end;
        }
        close.map_or(to, |close| close + 1)
    }

    /// Read one of those, from `start`, whose first name is at `i`. Whether it has a value.
    fn one_of(&mut self, start: usize, i: usize, end: usize, word: &str, place: usize) -> bool {
        let text = &self.text;
        if word == "import" {
            let path = (i..end).find(|at| text.kind(*at) == Some(Kind::Literal));
            if let Some(path) = path {
                let token = &text.tokens[path];
                let written: String = text.raw[token.start..token.end].iter().collect();
                let name = match text.is(i, '.') {
                    true => Some(".".to_string()),
                    false => text.name(i),
                };
                let written = written.trim_matches(['"', '`']).to_string();
                self.file.imports.push((name, written));
            }
            return false;
        }
        let Some(first) = text.name(i) else {
            return false;
        };
        let mut at = i + 1;
        if word == "type" {
            if first == "_" {
                return true;
            }
            // `[T any]`, or the length of an array.
            at = text.past(at).unwrap_or(at);
            at += usize::from(text.is(at, '='));
            let kind = match text.word(at).as_deref() {
                Some("struct") => "struct",
                Some("interface") => "interface",
                _ => "type",
            };
            let header = if kind == "type" { end } else { at + 1 };
            let one = Declared {
                key: self.key(None, &first),
                name: first,
                of: None,
                what: What::Type,
                values: Vec::new(),
                gives: Vec::new(),
                mentions: self.mentions((i + 1, end, end), &mut Local::of(Vec::new()), true),
                with: None,
            };
            self.declare(one, kind, (start, header.min(end), end), place);
            return true;
        }
        let mut names = vec![first];
        while text.is(at, ',')
            && let Some(name) = text.name(at + 1)
        {
            names.push(name);
            at += 2;
        }
        let has_value = (at..end).any(|at| text.is(at, '='));
        let mut local = Local::of(Vec::new());
        let mut mentions = self.mentions((at, at, end), &mut local, false);
        let kind = if word == "const" { "const" } else { "variable" };
        names.retain(|name| name != "_");
        // `(*Gate)(nil)` says that a type is what it should be, and runs nothing.
        let value = at + 1;
        let called = value + if text.is(value + 1, '.') { 3 } else { 1 };
        if names.is_empty() && self.file.is_test && text.is(at, '=') && text.is(called, '(') {
            self.file.unnamed.push(Declared {
                key: self.key(None, "_"),
                name: String::new(),
                of: None,
                what: What::Other,
                values: local.values,
                gives: Vec::new(),
                mentions,
                with: None,
            });
            return has_value;
        }
        let with = names
            .first()
            .map(|name| format!("{}::", self.key(None, name)));
        for (n, name) in names.into_iter().enumerate() {
            let one = Declared {
                key: self.key(None, &name),
                name,
                of: None,
                what: What::Other,
                values: std::mem::take(&mut local.values),
                gives: Vec::new(),
                mentions: std::mem::take(&mut mentions),
                with: with.clone().filter(|_| n > 0),
            };
            self.declare(one, kind, (start, i + 1, end), place);
        }
        has_value
    }

    /// The names from token `from` up to `to` that can mean something outside of it.
    /// What is before `body` says what the parameters are, and does not use them.
    fn mentions(
        &self,
        (from, body, to): (usize, usize, usize),
        local: &mut Local,
        is_type: bool,
    ) -> BTreeSet<Mention> {
        let text = &self.text;
        let mut found = BTreeSet::new();
        let mut i = from;
        while i < to {
            if i >= body {
                self.follow(i, local);
            }
            let Some(name) = text.name(i).filter(|n| !KEYWORDS.contains(&n.as_str())) else {
                i += 1;
                continue;
            };
            i += 1;
            // `a.b` is a member, and `...b` is not.
            if i > 1 && text.is(i - 2, '.') && !(i > 2 && text.is(i - 3, '.')) {
                found.insert(Mention::Member(name));
                continue;
            }
            if text.is(i, '.')
                && let Some(member) = text.name(i + 1)
            {
                let is_own = i > body && local.has(&name);
                i += 2;
                found.insert(match local.value_of(&name).filter(|_| is_own) {
                    Some(value) => Mention::On(value, member),
                    None if is_own => Mention::Member(member),
                    None => Mention::Of(name, member),
                });
                continue;
            }
            // The name of a field, which has its type after it.
            let is_before = |marks: &str| marks.chars().any(|mark| text.is(i, mark));
            let starts =
                i > 1 && (text.is_fresh(i - 1) || text.is(i - 2, '{') || text.is(i - 2, ';'));
            let is_field = is_type
                && (starts || (i > 1 && text.is(i - 2, ',')))
                && !text.is_fresh(i)
                && (is_before(",*[(") || text.kind(i) == Some(Kind::Word));
            if !is_field && !local.has(&name) {
                found.insert(Mention::Bare(name));
            }
        }
        found
    }

    /// Keep up with what is declared where, up to token `i`.
    fn follow(&self, i: usize, local: &mut Local) {
        let text = &self.text;
        let is_over = i > 0 && text.is_fresh(i) && !text.is_open_ended(i - 1);
        if is_over || (text.is(i, ';') && text.is(i - 1, '}')) {
            local.end_headers();
        }
        if is_over || text.is(i, ';') {
            local.settle();
        }
        if text.is(i, '{') {
            if local.block().is_header {
                local.settle();
            }
            local.open(false);
            let given = local.closures.remove(&i).unwrap_or_default();
            local.take(given);
            return;
        }
        if text.is(i, '}') {
            local.end_headers();
            local.close();
            return;
        }
        if text.binds(i) {
            let (names, _) = text.bound_before(i);
            let is_header = local.block().is_header;
            let mut value = self.value(i + 2, local, is_header);
            let many = names.len();
            for (n, name) in names.into_iter().enumerate() {
                // They are read from the last to the first.
                let value = match &mut value {
                    Some(Value::GivenBy(_, place)) => {
                        *place = many - 1 - n;
                        value.clone()
                    }
                    _ => value.clone().filter(|_| many == 1),
                };
                local.block().waiting.push((name, value));
            }
            return;
        }
        let Some(word) = text.word(i) else {
            return;
        };
        let starts = is_over || (i > 0 && [';', '{', ':'].iter().any(|c| text.is(i - 1, *c)));
        match word.as_str() {
            "if" | "for" | "switch" | "select" if starts && !local.block().is_header => {
                local.open(true);
            }
            "case" | "default" if starts => local.clear(),
            "func" if text.is(i + 1, '(') => {
                let given = text.parameters(i + 1);
                let past = text.past(i + 1).unwrap_or(i + 2);
                match text.past_result(past, LONGEST_RESULT) {
                    Some((body, true)) => {
                        let mut given = given;
                        if text.is(past, '(') {
                            given.extend(text.parameters(past));
                        }
                        local.closures.insert(body, given);
                    }
                    Some(_) => {}
                    // From here on they can be these.
                    None => local.take(given.into_iter().map(|(name, _)| (name, None)).collect()),
                }
            }
            "var" | "const" | "type" if starts => self.declares(i, &word, local),
            _ => {}
        }
    }

    /// Take the names that `var`, `const` or `type` at `at` declares in a function.
    fn declares(&self, at: usize, word: &str, local: &mut Local) {
        let text = &self.text;
        let past = text.past(at + 1);
        let (mut from, to) = match past {
            Some(past) => (at + 2, past - 1),
            None => (at + 1, at + 2),
        };
        while from < to {
            let first = local.block().waiting.len();
            let mut i = from;
            while let Some(name) = text.name(i) {
                local.block().waiting.push((name, None));
                i += 1;
                if !text.is(i, ',') || word == "type" {
                    break;
                }
                i += 1;
            }
            if word == "var" && i > from {
                let ends = |i: &usize| "=;)".contains(|c| text.is(*i, c)) || text.is_fresh(*i);
                let end = (i..i + LONGEST_RESULT).find(ends).unwrap_or(i);
                let value = match text.is(i, '=') {
                    true if i == from + 1 => self.value(i + 1, local, false),
                    true => None,
                    false => text.type_named(i, end).map(Value::Is),
                };
                for (_, of) in &mut local.block().waiting[first..] {
                    *of = value.clone();
                }
            }
            if past.is_none() {
                break;
            }
            from = text.end_of_statement(from, to).max(from + 1);
        }
    }

    /// What the value that starts at `at` is, when it says so itself. In a header a
    /// brace opens the block.
    fn value(&self, at: usize, local: &Local, is_header: bool) -> Option<Value> {
        let text = &self.text;
        if text.is_word(at, "new") && text.is(at + 1, '(') && !local.has("new") {
            let past = text.past(at + 1)?;
            let of = text.type_named(at + 2, past - 1)?;
            return text.is_past_value(past).then_some(Value::Made(of));
        }
        let is_address = text.is(at, '&');
        let first = at + usize::from(is_address);
        let mut to = first + 1;
        if text.is(to, '.') {
            to += 2;
        }
        if text.is(to, '[') {
            to = text.past(to)?;
        }
        let of = text.type_named(first, to)?;
        let whole = text.past(to).is_some_and(|past| text.is_past_value(past));
        if !whole || local.has(of.import.as_ref().unwrap_or(&of.name)) {
            return None;
        }
        match text.is(to, '{') {
            true if !is_header => Some(Value::Made(of)),
            false if !is_address && text.is(to, '(') => Some(Value::GivenBy(of, 0)),
            _ => None,
        }
    }

    /// Add a declaration by its first token, the end of its header and its own end.
    fn declare(
        &mut self,
        one: Declared,
        kind: &str,
        (start, header, end): (usize, usize, usize),
        place: usize,
    ) {
        let text = &self.text;
        let end = end.max(start + 1);
        let shown = match text.is_short(start, end) {
            true => end,
            false => header.clamp(start + 1, end),
        };
        // A constant can be what it is by its place among others.
        let mut body = text.body(text.tokens[start].start, text.tokens[end - 1].end);
        if kind == "const" && place > 0 {
            body.push_str(&format!(" #{place}"));
        }
        self.index.index_node_at(
            &one.key,
            kind,
            &text.written(start, shown),
            &body,
            Vec::new(),
            Some((text.line(start), text.line(shown - 1))),
        );
        self.count += 1;
        self.file.declared.push(one);
    }
}

/// The directory that a file or a directory is in, which for one at the root is `""`.
fn above(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

/// What an import is called where it is given no name, going by its path alone.
fn last_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let mut last = parts.next().unwrap_or(path);
    let is_version = |part: &str| {
        let number = part.strip_prefix('v');
        number.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    if is_version(last) {
        last = parts.next().unwrap_or(last);
    }
    match last.rsplit_once('.') {
        Some((name, version)) if is_version(version) => name,
        _ => last,
    }
}

/// The modules of a tree: the path that each `go.mod` gives, and the directory it is in.
fn modules(root: &Path, files: &BTreeMap<&str, &File>) -> BTreeMap<String, String> {
    let mut directories: BTreeSet<&str> = BTreeSet::new();
    for file in files.keys() {
        let mut directory = above(file);
        while directories.insert(directory) && !directory.is_empty() {
            directory = above(directory);
        }
    }
    let found = directories.into_par_iter().filter_map(|directory| {
        let key = format!("{directory}/go.mod");
        let text = std::fs::read_to_string(inside(root, key.trim_start_matches('/'))?).ok()?;
        let mut lines = text.lines();
        let path = lines.find_map(|line| {
            let path = line.trim().strip_prefix("module")?;
            let path = path.split("//").next()?.trim();
            Some(path.trim_matches(['"', '`']).to_string())
        });
        Some((path?, directory.to_string()))
    });
    let mut modules = BTreeMap::new();
    for (path, directory) in found.collect::<Vec<_>>() {
        modules.entry(path).or_insert(directory);
    }
    modules
}

/// Those of one name, or of one type.
type Named<'a> = BTreeMap<&'a str, Vec<&'a Declared>>;

#[derive(Default)]
struct Package<'a> {
    names: Named<'a>,
    methods: BTreeMap<&'a str, Named<'a>>,
}

/// Where an import leads.
#[derive(Clone, Copy)]
enum Import<'a> {
    /// To a directory of the tree.
    Here(&'a str),
    /// To C.
    C,
    /// Out of the tree.
    Elsewhere,
}

/// What the names in a file mean.
struct Scope<'a> {
    of: (&'a str, &'a str),
    imports: HashMap<&'a str, Import<'a>>,
    /// The directories whose names are there as if they were its own.
    dots: Vec<&'a str>,
}

/// A type whose methods a framework runs, `suite.Run(t, new(GateSuite))`, or one that
/// has such a type in it.
#[derive(Default)]
struct Suite<'a> {
    tests: Vec<&'a str>,
    set_up: Vec<&'a str>,
    /// The keys of those in it.
    inside: BTreeSet<&'a str>,
}

/// What one file has a part in.
#[derive(Default)]
struct Part<'a> {
    edges: Vec<(String, String)>,
    /// The tests that hand a suite over, with the key of its type.
    run: Vec<(&'a str, &'a str)>,
    /// Methods that call one of their own name on something else.
    passed_on: Vec<&'a str>,
}

/// What the names in each file mean.
type Scopes<'a> = HashMap<&'a str, Scope<'a>>;

struct Tree<'a> {
    files: BTreeMap<&'a str, &'a File>,
    /// By directory and name.
    packages: BTreeMap<(&'a str, &'a str), Package<'a>>,
    /// The packages in each directory that can be imported.
    offered: HashMap<&'a str, BTreeSet<&'a str>>,
    /// The directory of each module, and all of those.
    modules: BTreeMap<String, String>,
    rooted: HashSet<String>,
    /// All methods by their name, and the names of all that is called on something.
    methods: BTreeMap<&'a str, Vec<&'a str>>,
    called: HashSet<&'a str>,
    known: &'a HashSet<&'a str>,
}

impl<'a> Tree<'a> {
    fn of(
        files: &'a HashMap<String, File>,
        root: Option<&Path>,
        known: &'a HashSet<&'a str>,
    ) -> Self {
        let files: BTreeMap<&str, &File> = files.iter().map(|(f, one)| (f.as_str(), one)).collect();
        let modules = root.map_or_else(BTreeMap::new, |root| modules(root, &files));
        let mut tree = Self {
            files,
            packages: BTreeMap::new(),
            offered: HashMap::new(),
            rooted: modules.values().cloned().collect(),
            modules,
            methods: BTreeMap::new(),
            called: HashSet::new(),
            known,
        };
        for (path, file) in &tree.files {
            let package = file.package.as_str();
            if !(file.is_test && package.ends_with("_test")) {
                let offered = tree.offered.entry(above(path)).or_default();
                offered.insert(package);
            }
            let package = tree.packages.entry((above(path), package)).or_default();
            for one in &file.declared {
                let named = match &one.of {
                    Some(of) => {
                        tree.methods.entry(&one.name).or_default().push(&one.key);
                        package.methods.entry(of).or_default()
                    }
                    None => &mut package.names,
                };
                named.entry(&one.name).or_default().push(one);
            }
            for one in file.declared.iter().chain(&file.unnamed) {
                tree.called
                    .extend(one.mentions.iter().filter_map(|m| match m {
                        Mention::Bare(_) => None,
                        Mention::Of(_, name) | Mention::Member(name) | Mention::On(_, name) => {
                            Some(name.as_str())
                        }
                    }));
            }
        }
        tree
    }

    /// The directory of the tree that an import in `directory` means.
    fn located(&self, path: &str, directory: &str) -> Option<&'a str> {
        // Each part of the path is looked at.
        if path.len() > AstIndex::LONGEST_NAME {
            return None;
        }
        let here = |directory: &str| self.offered.get_key_value(directory).map(|(d, _)| *d);
        let join = |directory: &str, rest: &str| {
            let joined = format!("{directory}/{}", rest.trim_start_matches('/'));
            here(joined.trim_matches('/'))
        };
        let mut module = path;
        loop {
            if let Some(directory) = self.modules.get(module) {
                return join(directory, &path[module.len()..]);
            }
            let Some((shorter, _)) = module.rsplit_once('/') else {
                break;
            };
            module = shorter;
        }
        // Go's own library is a module whose packages do not start with its name.
        let mut around = directory;
        loop {
            if self.rooted.contains(around) {
                return join(around, path);
            }
            if around.is_empty() {
                break;
            }
            around = above(around);
        }
        // Without a go.mod to say it, the directory that the path ends in.
        let mut rest = path;
        loop {
            if let Some(found) = here(rest) {
                return Some(found);
            }
            let Some((_, shorter)) = rest.split_once('/') else {
                break;
            };
            rest = shorter;
        }
        let root = self.offered.get("")?;
        root.contains(last_name(path)).then(|| here(""))?
    }

    fn scope(&self, path: &'a str, file: &'a File) -> Scope<'a> {
        let of = (above(path), file.package.as_str());
        let mut scope = Scope {
            of,
            imports: HashMap::new(),
            dots: Vec::new(),
        };
        for (name, path) in &file.imports {
            let import = match self.located(path, of.0) {
                _ if path == "C" => Import::C,
                Some(directory) => Import::Here(directory),
                None => Import::Elsewhere,
            };
            match (name.as_deref(), import) {
                (Some("."), Import::Here(directory)) => scope.dots.push(directory),
                (Some("." | "_"), _) => {}
                (Some(name), _) => {
                    scope.imports.insert(name, import);
                }
                (None, Import::Here(directory)) => {
                    let names = self.offered.get(directory).into_iter().flatten();
                    scope.imports.extend(names.map(|name| (*name, import)));
                }
                (None, _) => {
                    scope.imports.insert(last_name(path), import);
                }
            }
        }
        scope
    }

    fn packages_in(&self, directory: &'a str) -> impl Iterator<Item = &Package<'a>> {
        let names = self.offered.get(directory).into_iter().flatten();
        names.filter_map(move |name| self.packages.get(&(directory, *name)))
    }

    /// What `name` is in the packages of a directory.
    fn offered_by(&self, directory: &'a str, name: &str) -> Vec<&'a Declared> {
        let found = self.packages_in(directory);
        let found = found.filter_map(|package| package.names.get(name));
        found.flatten().copied().collect()
    }

    /// What `name` is where it stands alone.
    fn own(&self, scope: &Scope<'a>, name: &str) -> Vec<&'a Declared> {
        let package = self.packages.get(&scope.of);
        if let Some(own) = package.and_then(|package| package.names.get(name)) {
            return own.clone();
        }
        let dots = scope.dots.iter();
        dots.flat_map(|directory| self.offered_by(directory, name))
            .collect()
    }

    /// The keys of these, or the name that all of them have when they are many.
    fn any_of(found: &[&'a Declared], to: &mut BTreeSet<String>) {
        match found {
            [first, ..] if found.len() > FEW => {
                to.insert(first.name.clone());
            }
            _ => to.extend(found.iter().map(|one| one.key.clone())),
        }
    }

    /// Every method of this name, for one whose type is not known.
    fn member(&self, name: &str, to: &mut BTreeSet<String>) {
        if self.methods.contains_key(name) {
            to.insert(name.to_string());
        }
    }

    /// What a type has under `name` in one of these packages.
    fn method<'p>(
        mut packages: impl Iterator<Item = &'p Package<'a>>,
        of: &str,
        name: &str,
    ) -> Option<Vec<&'a Declared>>
    where
        'a: 'p,
    {
        packages.find_map(|package| package.methods.get(of)?.get(name).cloned())
    }

    /// The method `name` of a value: none of them when it is not of this tree, and
    /// nothing when that is not known.
    fn method_on(
        &self,
        scopes: &Scopes<'a>,
        scope: &Scope<'a>,
        value: &Value,
        name: &str,
    ) -> Option<Vec<&'a Declared>> {
        let (scope, of, is_made) = match value {
            Value::Is(of) => (scope, of, of.is_pointer),
            Value::Made(of) => (scope, of, true),
            Value::GivenBy(function, place) => {
                let import = function.import.as_deref();
                let found = match import.map(|import| scope.imports.get(import)) {
                    None => self.own(scope, &function.name),
                    Some(Some(Import::Here(directory))) => {
                        self.offered_by(directory, &function.name)
                    }
                    // What such a function makes is of its own package.
                    Some(Some(Import::Elsewhere)) if function.name.starts_with("New") => {
                        return Some(Vec::new());
                    }
                    _ => return None,
                };
                let first = *found.first()?;
                if first.what == What::Type {
                    (scope, function, false)
                } else {
                    let of = first.gives.get(*place)?;
                    // Each system can have one of its own.
                    if found.iter().any(|one| one.gives.get(*place) != Some(of)) {
                        return None;
                    }
                    let (file, _) = first.key.split_once("::")?;
                    let of = of.as_ref()?;
                    (scopes.get(file)?, of, of.is_pointer)
                }
            }
        };
        let import = of.import.as_deref();
        match import.map(|import| scope.imports.get(import)) {
            None => Self::method(self.packages.get(&scope.of).into_iter(), &of.name, name),
            Some(Some(Import::Here(directory))) => {
                Self::method(self.packages_in(directory), &of.name, name)
            }
            // What a pointer leads to is no interface, so it is what it says.
            Some(Some(Import::Elsewhere))
                if is_made || MADE_BY_GO.contains(&(import?, of.name.as_str())) =>
            {
                Some(Vec::new())
            }
            _ => None,
        }
    }

    fn meant(
        &self,
        scopes: &Scopes<'a>,
        scope: &Scope<'a>,
        one: &Declared,
        mention: &Mention,
        to: &mut BTreeSet<String>,
    ) {
        let own = self.packages.get(&scope.of).into_iter();
        match mention {
            Mention::Bare(name) => Self::any_of(&self.own(scope, name), to),
            Mention::Member(name) => self.member(name, to),
            Mention::Of(first, name) => match scope.imports.get(first.as_str()) {
                Some(Import::Here(directory)) => {
                    Self::any_of(&self.offered_by(directory, name), to);
                }
                Some(Import::C) if self.known.contains(name.as_str()) => {
                    to.insert(name.clone());
                }
                Some(_) => {}
                None => {
                    Self::any_of(&self.own(scope, first), to);
                    // `Gate.Open` is a method as it is.
                    match Self::method(own, first, name) {
                        Some(found) => Self::any_of(&found, to),
                        None => self.member(name, to),
                    }
                }
            },
            Mention::On(value, name) => {
                match self.method_on(scopes, scope, &one.values[*value], name) {
                    Some(found) => Self::any_of(&found, to),
                    // A field, or a method of what is in it, or of an interface.
                    None => self.member(name, to),
                }
            }
        }
    }

    /// The suites of the tree by the keys of their types.
    fn suites(&self, scopes: &Scopes<'a>) -> BTreeMap<&'a str, Suite<'a>> {
        let mut suites: BTreeMap<&str, Suite> = BTreeMap::new();
        for package in self.packages.values() {
            for (of, methods) in &package.methods {
                let Some(of) = package.names.get(of).and_then(|all| all.first()) else {
                    continue;
                };
                for one in methods.values().flatten() {
                    let list = match one.what {
                        What::Test => &mut suites.entry(&of.key).or_default().tests,
                        What::SetUp => &mut suites.entry(&of.key).or_default().set_up,
                        _ => continue,
                    };
                    list.push(&one.key);
                }
            }
        }
        // By the key of each type, the types that have it in them.
        let mut around: HashMap<&str, Vec<&str>> = HashMap::new();
        for (path, file) in self.files.iter().filter(|(_, file)| file.is_test) {
            for one in file.declared.iter().filter(|one| one.what == What::Type) {
                for inside in self.types_of(&scopes[path], one) {
                    around.entry(inside).or_default().push(&one.key);
                }
            }
        }
        let mut found: Vec<&str> = suites.keys().copied().collect();
        while let Some(inside) = found.pop() {
            for of in around.remove(inside).unwrap_or_default() {
                if !suites.contains_key(of) {
                    found.push(of);
                }
                suites.entry(of).or_default().inside.insert(inside);
            }
        }
        suites
    }

    /// The keys of the types that a declaration mentions.
    fn types_of(&self, scope: &Scope<'a>, one: &Declared) -> Vec<&'a str> {
        let mut found = Vec::new();
        for mention in &one.mentions {
            let these = match mention {
                Mention::Bare(name) => self.own(scope, name),
                Mention::Of(first, name) => match scope.imports.get(first.as_str()) {
                    Some(Import::Here(directory)) => self.offered_by(directory, name),
                    _ => continue,
                },
                _ => continue,
            };
            let types = these.iter().filter(|one| one.what == What::Type);
            found.extend(types.take(1).map(|one| one.key.as_str()));
        }
        found
    }

    fn part(
        &self,
        path: &'a str,
        file: &'a File,
        scopes: &Scopes<'a>,
        suites: &BTreeMap<&'a str, Suite<'a>>,
    ) -> Part<'a> {
        let mut part = Part::default();
        let scope = &scopes[path];
        let package = &self.packages[&scope.of];
        for one in &file.declared {
            let mut to = BTreeSet::new();
            for mention in &one.mentions {
                self.meant(scopes, scope, one, mention, &mut to);
            }
            to.extend(one.with.clone());
            let is_first = |all: &Vec<&Declared>| std::ptr::eq(all[0], one);
            if one.what == What::Type && package.names.get(one.name.as_str()).is_some_and(is_first)
            {
                // Who has a value of the type can run what nobody here calls.
                let methods = package.methods.get(one.name.as_str()).into_iter().flatten();
                for (name, found) in methods {
                    if !self.called.contains(name) || CALLED_BY_GO.contains(name) {
                        Self::any_of(found, &mut to);
                    }
                }
            }
            if one.what == What::Test && one.of.is_none() {
                let types = self.types_of(scope, one).into_iter();
                let types = types.filter(|of| suites.contains_key(of));
                part.run.extend(types.map(|of| (of, one.key.as_str())));
            }
            // By its name alone it would be itself.
            if to.remove(&one.name)
                && let Some(all) = self.methods.get(one.name.as_str())
            {
                if all.len() <= FEW + 1 {
                    to.extend(all.iter().map(|key| key.to_string()));
                } else {
                    to.insert(all[0].to_string());
                    to.insert(format!("{}::", all[0]));
                    part.passed_on.push(&one.name);
                }
            }
            to.remove(&one.key);
            to.remove(&format!("{}::", one.key));
            part.edges
                .extend(to.into_iter().map(|name| (one.key.clone(), name)));
        }
        part
    }
}

/// What everything in the Go files of a tree depends on. A name that ends in `::` is all
/// that this one has, and no step further away.
pub(crate) fn settle(
    files: &HashMap<String, File>,
    root: Option<&Path>,
    known: &HashSet<&str>,
) -> Vec<(String, String)> {
    let tree = Tree::of(files, root, known);
    let scopes = tree
        .files
        .par_iter()
        .map(|(path, file)| (*path, tree.scope(path, file)));
    let scopes: HashMap<&str, Scope> = scopes.collect();
    let suites = tree.suites(&scopes);

    let parts = tree.files.par_iter();
    let parts = parts.map(|(path, file)| tree.part(path, file, &scopes, &suites));
    let parts: Vec<Part> = parts.collect();
    let (mut run, mut passed_on) = (BTreeMap::<&str, Vec<&str>>::new(), BTreeSet::new());
    let mut edges = Vec::new();
    for part in parts {
        edges.extend(part.edges);
        passed_on.extend(part.passed_on);
        for (of, test) in part.run {
            run.entry(of).or_default().push(test);
        }
    }
    let mut add = |from: &str, to: &str| {
        if to.strip_suffix("::") != Some(from) {
            edges.push((from.to_string(), to.to_string()));
        }
    };
    // The first of many that share a name has all of them for the others.
    for name in passed_on {
        let all = &tree.methods[name];
        for other in &all[1..] {
            add(all[0], other);
        }
    }

    // TestMain and every `init` run before the tests of a directory, in any package.
    let mut before: BTreeMap<&str, (Vec<&str>, Vec<String>)> = BTreeMap::new();
    for (path, file) in &tree.files {
        let (tests, taken) = before.entry(above(path)).or_default();
        for one in &file.declared {
            match one.what {
                What::Test => tests.push(&one.key),
                What::Main => taken.push(format!("{}::", one.key)),
                What::Init if file.is_test => taken.push(format!("{}::", one.key)),
                What::Init => taken.push(one.key.clone()),
                _ => {}
            }
        }
        let mut to = BTreeSet::new();
        for one in &file.unnamed {
            for mention in &one.mentions {
                tree.meant(&scopes, &scopes[path], one, mention, &mut to);
            }
        }
        taken.extend(to);
    }
    for (tests, taken) in before.values() {
        share(MOST_RUN, tests, taken, &mut add);
    }

    let mut ran_out: Vec<&str> = Vec::new();
    for (of, suite) in &suites {
        for test in &suite.tests {
            add(test, &format!("{of}::"));
        }
        for one in suite.set_up.iter().chain(&suite.inside) {
            add(of, &format!("{one}::"));
        }
        let Some(tests) = run.get(of) else {
            continue;
        };
        let all = |keys: &[&str]| {
            keys.iter()
                .map(|key| format!("{key}::"))
                .collect::<Vec<_>>()
        };
        share(MOST_RUN, tests, &all(&suite.tests), &mut add);
        // And the tests of those that are in it.
        let (mut inherited, mut met) = (Vec::new(), BTreeSet::from([*of]));
        let mut next: Vec<&str> = suite.inside.iter().copied().collect();
        while inherited.len() + met.len() <= MOST_INHERITED
            && let Some(of) = next.pop()
        {
            if met.insert(of) {
                inherited.extend(&suites[of].tests);
                next.extend(&suites[of].inside);
            }
        }
        match next.is_empty() {
            true => share(MOST_RUN, tests, &all(&inherited), &mut add),
            false => ran_out.extend(tests),
        }
    }
    // Of the tests that have too many, the first has everything any suite does.
    let tests = suites.values().flat_map(|suite| &suite.tests);
    let tests: Vec<String> = tests.map(|key| format!("{key}::")).collect();
    share(0, &ran_out, &tests, &mut add);
    edges
}

/// How many things that run for several tests are given to each of them.
const MOST_RUN: usize = 50;

/// How many tests and types are looked for in the types that a suite has in it.
const MOST_INHERITED: usize = 100;

impl AstIndex {
    pub(crate) fn parse_go_content(&self, file_path: &str, content: &str, nodes_count: &mut usize) {
        let clean = Self::strip_comments_and_strings(content, Self::extension_of(file_path));
        let structure: Vec<&str> = clean.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let text = Text::of(&structure, &raw, Strings::Go);
        if text.tokens.is_empty() {
            return;
        }
        let starts_line = |at: usize| at == 0 || text.code[at - 1] == '\n';
        let functions = (0..text.tokens.len())
            .filter(|i| starts_line(text.tokens[*i].start) && text.is_word(*i, "func"))
            .collect();
        // `go` passes over a directory of this name, and what starts with these.
        let is_left_out = |part: &str| part == "testdata" || part.starts_with(['_', '.']);
        let mut reader = Reader {
            path: file_path,
            text,
            lines: &raw,
            functions,
            file: File {
                is_test: file_path.ends_with("_test.go") && !file_path.split('/').any(is_left_out),
                ..File::default()
            },
            index: self,
            count: 0,
        };
        reader.read();
        *nodes_count += reader.count;
        let file = reader.file;
        self.go_files
            .write()
            .unwrap()
            .insert(file_path.to_string(), file);
    }
}
