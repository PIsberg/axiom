//! What a Rust file declares, and what each of it depends on.
//!
//! The modules and the `use` lines say what a name means, so what depends on what is
//! worked out in `settle`, by key and not by name, once every file is read. A method is
//! looked for in the type of the value it is called on as far as the source says what
//! that is: by a parameter, a `let`, a field, or what a function returns. Where it does
//! not, every method of that name can be meant.

mod names;

use crate::AstIndex;
use crate::locals::Locals;
use crate::sources::beside;
use crate::tokens::{DEEPEST, Kind, Strings, Text};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(crate) use names::settle;

/// A file, as far as other files have a part in what it means.
#[derive(Default)]
pub(crate) struct File {
    /// The first is the file itself.
    scopes: Vec<Scope>,
    declared: Vec<Declared>,
}

#[derive(Clone, Copy, PartialEq)]
enum Around {
    Module,
    Impl,
    Trait,
    Function,
    /// A type or a macro, in which nothing is declared.
    Closed,
}

struct Scope {
    /// Itself for the file.
    parent: usize,
    around: Around,
    name: String,
    /// The names of types that are any type.
    open_types: HashSet<String>,
    /// The type that an `impl` is for, and its trait.
    of: Option<Type>,
    by: Option<Vec<String>>,
    /// By the name it is given here, each path that `use` gives it to.
    uses: HashMap<String, Vec<Vec<String>>>,
    globs: Vec<Vec<String>>,
    /// `mod name;`, with the file that an attribute says it is in.
    files: Vec<(String, Option<String>)>,
    /// The trait or the type that it is, by its place among what is declared.
    one: Option<usize>,
}

/// Whether the attributes of a function make a test of it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Test {
    No,
    /// One of them is not known here and can, so its name has to say.
    ByName,
    Yes,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Type,
    Trait,
    Alias,
    Function,
    Constant,
    Macro,
    /// An `impl`, which is no symbol. What it mentions is its type's.
    Impl,
}

/// Who can use what is declared, by what is written in front of it.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// `pub`
    All,
    /// `pub(...)`, which leads no further than its crate.
    Crate,
    Module,
}

struct Declared {
    key: String,
    name: String,
    what: What,
    /// The scope it is in, and the one that it is.
    scope: usize,
    inner: usize,
    /// What `Mention::On` means.
    values: Vec<Value>,
    /// The type of a constant, of what a function returns, or of what an alias is for.
    gives: Option<Type>,
    fields: HashMap<String, Type>,
    /// Of an `enum`.
    variants: HashSet<String>,
    /// Of a function, whether it takes `self`.
    is_method: bool,
    reach: Reach,
    mentions: BTreeSet<Mention>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Mention {
    /// `a::b::name`, or `name` alone.
    Path(Vec<String>),
    /// `name` that is not called: a function that is handed over, or a variable that the
    /// reader lost sight of. So it counts only where the modules explain it.
    Name(String),
    Macro(Vec<String>),
    /// `.name()` of something whose type is known, by which of the values it is.
    On(usize, String),
    /// `.name()` of anything else.
    Method(String),
    /// A program that is started.
    Program(String),
}

/// `&Vec<gate::Gate>`: a type by its path, with the one it holds when it holds one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Type {
    path: Vec<String>,
    /// `dyn Rings` or `impl Rings`, so it can be anything that has the trait.
    is_any: bool,
    holds: Option<Box<Type>>,
}

/// What a value is, where the source says it: something, and what is asked of it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Value {
    root: Root,
    steps: Vec<Step>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Root {
    /// `self`
    Own,
    Is(Type),
    /// What a function returns, or the type itself when that is what is called.
    Call(Vec<String>),
    /// A constant.
    Path(Vec<String>),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Step {
    Field(String),
    Method(String),
    /// `?`, or the `x` in `Some(x)`.
    Unwrap,
    /// One of many: `all[0]`, or the `x` in `for x in all`.
    Each,
}

/// What a block of a function is.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// Between braces: how many brackets were open around it, and whether it is what the
    /// header around it is for, or all that an arm of a `match` does.
    Body {
        level: usize,
        ends_header: bool,
        is_arm: bool,
    },
    /// The arms of a `match`.
    Arms { level: usize },
    /// Of an `if`, a loop or a `match`, from its first word to the end of all of it.
    Header { level: usize, is_match: bool },
    /// A closure without braces.
    Closure { level: usize },
}

type Local = Locals<Value, Part>;

/// Something that is being read, up to its end.
struct Open {
    end: usize,
    scope: usize,
    /// What the keys of all that is in it start with.
    prefix: String,
    /// Where an item can start, besides after a brace and a semicolon.
    start: usize,
    /// What the names in it are charged to.
    one: Option<usize>,
    /// Up to where nothing is declared, because it is code that a macro writes.
    quoted_until: usize,
    /// The names that are its own, in what has code.
    local: Option<Local>,
    /// How many round and square brackets are open in the innermost block.
    level: usize,
    /// Up to where the names are what a pattern declares.
    pattern_until: usize,
    /// The `=>` of the arm that is read.
    arrow: usize,
}

struct Reader<'a> {
    path: &'a str,
    text: Text,
    /// What starts at the margin: every token that is the first of its line and has
    /// nothing in front.
    margin: Vec<usize>,
    file: File,
    index: &'a AstIndex,
    count: usize,
    open: Vec<Open>,
    /// The names of methods that are charged by the value they are called on.
    charged: HashSet<usize>,
    /// Up to where each function is a test, since `quickcheck!` makes one of it.
    tests_until: usize,
}

/// What a number is that does not say it.
const NUMBER: &str = "0";

/// The first and the last token of each part of something.
type Spans = Vec<(usize, usize)>;

/// How many declarations of one name are told apart.
const FEW: usize = 4;

/// How deep items in items are read.
const MOST_OPEN: usize = 4 * DEEPEST;

/// How many parts a path has at most. All of them are no longer than one name can be.
const LONGEST_PATH: usize = 16;

fn is_kept(path: &[String]) -> bool {
    let long: usize = path.iter().map(String::len).sum();
    path.len() <= LONGEST_PATH && long <= AstIndex::LONGEST_NAME
}

/// How many fields and calls are followed from one value to another.
const MOST_STEPS: usize = 12;

/// What is written into one of these is code of its own.
const QUOTES: &[&str] = &["quote", "quote_spanned", "parse_quote"];

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern", "fn",
    "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "static", "struct", "trait", "true", "false", "type", "unsafe", "use", "where",
    "while", "yield", "_",
];

/// What is there without a `use`, unless the file says it is something else.
const PRELUDE: &[&str] = &[
    "AsMut",
    "AsRef",
    "Box",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "DoubleEndedIterator",
    "Drop",
    "Eq",
    "Err",
    "ExactSizeIterator",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "FromIterator",
    "Hash",
    "Into",
    "IntoIterator",
    "Iterator",
    "None",
    "Ok",
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Result",
    "Send",
    "Sized",
    "Some",
    "String",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Vec",
    "bool",
    "char",
    "drop",
    "f32",
    "f64",
    "i128",
    "i16",
    "i32",
    "i64",
    "i8",
    "isize",
    "str",
    "u128",
    "u16",
    "u32",
    "u64",
    "u8",
    "usize",
];

/// The types that lend what they hold: a method of it is called as if on it.
const LENDS: &[&str] = &[
    "Arc",
    "Box",
    "Cow",
    "LazyLock",
    "MutexGuard",
    "Pin",
    "Rc",
    "Ref",
    "RefMut",
    "RwLockReadGuard",
    "RwLockWriteGuard",
];

impl Text {
    fn is_pair(&self, i: usize, first: char, second: char) -> bool {
        self.is(i, first)
            && self.is(i + 1, second)
            && self.tokens[i].end == self.tokens[i + 1].start
    }

    /// The name at `i` and where it ends: `type` for `r#type`.
    fn plain(&self, i: usize) -> Option<(String, usize)> {
        let name = self.name(i)?;
        match self.name(i + 2) {
            Some(raw) if name == "r" && self.is(i + 1, '#') => Some((raw, i + 3)),
            _ => Some((name, i + 1)),
        }
    }

    /// The token after the `>` that closes the `<` at `i`.
    fn past_generics(&self, i: usize) -> Option<usize> {
        let (mut depth, mut at) = (0usize, i);
        while self.step() {
            match self.kind(at)? {
                Kind::Mark('<') => depth += 1,
                Kind::Mark('-') if self.is(at + 1, '>') => at += 1,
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

    /// The token after what is at `i`, which can be a bracket and all that is in it.
    fn over(&self, i: usize) -> usize {
        let past = match self.kind(i) {
            Some(Kind::Mark('<')) => self.past_generics(i),
            Some(Kind::Mark('-')) if self.is(i + 1, '>') => Some(i + 2),
            _ => self.past(i),
        };
        past.unwrap_or(i + 1)
    }

    /// The path that starts at `i`, where it ends, and the first and last token of each
    /// list of types in it.
    fn path(&self, i: usize) -> Option<(Vec<String>, usize, Spans)> {
        let (first, mut at) = self.plain(i)?;
        let (mut path, mut types) = (vec![first], Vec::new());
        while self.is_pair(at, ':', ':') {
            if self.is(at + 2, '<') {
                let Some(past) = self.past_generics(at + 2) else {
                    break;
                };
                types.push((at + 3, past - 1));
                at = past;
            } else if let Some((name, past)) = self.plain(at + 2) {
                path.push(name);
                at = past;
            } else {
                // `a::{` or `a::*`
                break;
            }
        }
        Some((path, at, types))
    }

    /// The type that starts at `i`, when it has a name, and where it ends.
    fn type_at(&self, i: usize, depth: usize) -> (Option<Type>, usize) {
        let named = |name: &str, holds: Option<Type>| Type {
            path: vec![name.to_string()],
            is_any: false,
            holds: holds.map(Box::new),
        };
        let (mut at, mut is_any) = (i, false);
        if depth > DEEPEST {
            return (None, self.over(at));
        }
        loop {
            match self.kind(at) {
                Some(Kind::Mark('&' | '*' | '!' | '?')) => at += 1,
                Some(Kind::Mark('\'')) => at += 2,
                Some(Kind::Mark(':')) if self.is_pair(at, ':', ':') => at += 2,
                Some(Kind::Mark('[')) => {
                    let (holds, _) = self.type_at(at + 1, depth + 1);
                    return (Some(named("[]", holds)), self.over(at));
                }
                Some(Kind::Mark('(')) => return (Some(named("()", None)), self.over(at)),
                Some(Kind::Mark('<')) => {
                    at = self.over(at);
                    while self.is_pair(at, ':', ':') && self.name(at + 2).is_some() {
                        at += 3;
                    }
                    return (None, at);
                }
                Some(Kind::Word) => match self.word(at).as_deref() {
                    Some("mut" | "const" | "ref" | "unsafe") => at += 1,
                    Some("dyn" | "impl") => {
                        is_any = true;
                        at += 1;
                    }
                    Some("extern") => {
                        at += 1 + usize::from(self.kind(at + 1) == Some(Kind::Literal));
                    }
                    Some("for") if self.is(at + 1, '<') => at = self.over(at + 1),
                    Some("fn") => return (None, self.past_signature(at + 1, depth)),
                    _ => break,
                },
                _ => return (None, at),
            }
            if !self.step() {
                return (None, at);
            }
        }
        let Some((path, mut at, _)) = self.path(at) else {
            return (None, at + 1);
        };
        let mut holds = None;
        if self.is(at, '(') {
            // `Fn(A) -> B`
            at = self.past_signature(at, depth);
        } else if self.is(at, '<') {
            let last = path.last().map_or("", String::as_str);
            let is_map = matches!(last, "HashMap" | "BTreeMap" | "IndexMap");
            let past = self.over(at);
            let mut from = at + 1;
            while depth < DEEPEST && from < past {
                let is_lifetime = self.is(from, '\'');
                let (one, mut to) = self.type_at(from, depth + 1);
                if !is_lifetime && (holds.is_none() || is_map) {
                    holds = one;
                }
                while to < past && !self.is(to, ',') {
                    to = self.over(to);
                }
                from = to + 1;
            }
            at = past;
        }
        while self.is(at, '+') {
            // `dyn A + B`, and not another of those for each.
            at += 1 + usize::from(self.is(at + 1, '\''));
            at = self.path(at).map_or(at + 1, |(_, past, _)| past);
            if self.is(at, '<') {
                at = self.over(at);
            }
        }
        let lends = LENDS
            .iter()
            .any(|name| path.last().is_some_and(|p| p == name));
        if lends && let Some(holds) = holds {
            return (Some(holds), at);
        }
        let of = is_kept(&path).then_some(Type {
            path,
            is_any,
            holds: holds.map(Box::new),
        });
        (of, at)
    }

    /// The end of `(A) -> B`.
    fn past_signature(&self, i: usize, depth: usize) -> usize {
        let at = self.over(i);
        match self.is_pair(at, '-', '>') {
            true => self.type_at(at + 2, depth + 1).1,
            false => at,
        }
    }

    /// The names that the pattern from `from` up to `to` declares.
    fn names_in_pattern(&self, from: usize, to: usize) -> Vec<String> {
        let mut names = Vec::new();
        let mut at = from;
        while at < to {
            let Some((path, past, _)) = self.path(at) else {
                at += 1;
                continue;
            };
            let [name] = &path[..] else {
                at = past;
                continue;
            };
            // `x: ` is a field, `x(` is no variable and `'x` is a lifetime.
            let is_other = past < to && [':', '(', '{', '!'].iter().any(|c| self.is(past, *c));
            let is_after = at > from && self.is(at - 1, '\'');
            if is_variable(name) && !is_other && !is_after {
                names.push(name.clone());
            }
            at = past;
        }
        names
    }

    /// Whether `self` is the first parameter at `i`: `self: Box<Self>`, `&'a mut self`.
    fn takes_self(&self, mut i: usize) -> bool {
        while self.is(i, '#') {
            i = self.over(i + 1);
        }
        i += usize::from(self.is(i, '&'));
        if self.is(i, '\'') {
            i += 2;
        }
        i += usize::from(self.is_word(i, "mut"));
        self.is_word(i, "self")
    }

    /// The parameters of a function, or the fields of a type, from `from` up to `to`.
    fn given(&self, from: usize, to: usize) -> Vec<(String, Option<Type>)> {
        let mut all = Vec::new();
        let mut at = from;
        while at < to {
            while self.is(at, '#') {
                at = self.over(at + 1);
            }
            if self.is_word(at, "pub") {
                at += 1;
                if self.is(at, '(') {
                    at = self.over(at);
                }
            }
            let start = at;
            while at < to && !self.is(at, ',') && (!self.is(at, ':') || self.is_pair(at, ':', ':'))
            {
                at = match self.is_pair(at, ':', ':') {
                    true => at + 2,
                    false => self.over(at),
                };
            }
            let names = self.names_in_pattern(start, at.min(to));
            let mut of = None;
            if at < to && self.is(at, ':') {
                (of, at) = self.type_at(at + 1, 0);
                while at < to && !self.is(at, ',') {
                    at = self.over(at);
                }
            }
            let of = of.filter(|_| names.len() == 1 && !self.is(start, '('));
            all.extend(names.into_iter().map(|name| (name, of.clone())));
            at += 1;
        }
        all
    }

    /// The end of a statement or an item that starts at `i`: after its semicolon.
    fn past_semicolon(&self, i: usize) -> usize {
        let mut at = i;
        while self.step() {
            match self.kind(at) {
                Some(Kind::Mark(';')) => return at + 1,
                None | Some(Kind::Mark('}')) => return at,
                _ => at = self.past(at).unwrap_or(at + 1),
            }
        }
        at
    }

    /// The brace that opens a body after `i`, if there is one before a semicolon.
    fn body_after(&self, i: usize) -> Option<usize> {
        let mut at = i;
        while self.step() {
            match self.kind(at)? {
                Kind::Mark('{') => return Some(at),
                Kind::Mark(';' | '}') => return None,
                _ => at = self.past(at).unwrap_or(at + 1),
            }
        }
        None
    }

    /// Where `mark` is after `i` and in no bracket, before `to`.
    fn next_mark(&self, i: usize, is_it: impl Fn(usize) -> bool) -> Option<usize> {
        let mut at = i;
        while self.step() {
            if is_it(at) {
                return Some(at);
            }
            match self.kind(at)? {
                Kind::Mark(')' | ']' | '}' | ';') => return None,
                _ => at = self.past(at).unwrap_or(at + 1),
            }
        }
        None
    }
}

/// Whether `name` is written the way variables and functions are.
fn is_variable(name: &str) -> bool {
    name.starts_with(|c: char| c.is_lowercase() || c == '_')
        && !KEYWORDS.contains(&name)
        && !matches!(name, "self" | "crate" | "super")
}

impl Type {
    /// How long it is as it was written, about.
    fn size(&self) -> usize {
        let own: usize = self.path.iter().map(String::len).sum();
        own + self.holds.as_ref().map_or(0, |holds| holds.size())
    }
}

impl Value {
    fn of(root: Root) -> Self {
        Self {
            root,
            steps: Vec::new(),
        }
    }

    fn is(path: &str) -> Self {
        Self::of(Root::Is(Type {
            path: vec![path.to_string()],
            is_any: false,
            holds: None,
        }))
    }

    /// What that gives, or nothing when it has been followed far enough. A value is kept
    /// for each that comes after it, so a long one would be copied many times.
    fn then(mut self, step: Step) -> Option<Self> {
        self.steps.push(step);
        let of_steps = self.steps.iter().map(|step| match step {
            Step::Field(name) | Step::Method(name) => name.len(),
            Step::Unwrap | Step::Each => 0,
        });
        let of_root = match &self.root {
            Root::Own => 0,
            Root::Is(of) => of.size(),
            Root::Call(path) | Root::Path(path) => path.iter().map(String::len).sum(),
        };
        let is_short = of_steps.sum::<usize>() + of_root <= AstIndex::LONGEST_NAME;
        (is_short && self.steps.len() <= MOST_STEPS).then_some(self)
    }
}

/// The names of these, and what is known of their values.
fn named(given: Vec<(String, Option<Type>)>) -> Vec<(String, Option<Value>)> {
    let value = |of: Type| Value::of(Root::Is(of));
    let named = given.into_iter();
    named.map(|(name, of)| (name, of.map(value))).collect()
}

/// A value with what is asked of it: `a.b().c`.
struct Chain {
    /// The method of each call, where it is written, and what it is called on.
    calls: Vec<(usize, Value, String)>,
    value: Option<Value>,
    end: usize,
}

impl Text {
    /// The names of the parameters between the angles, which stand for any type or number.
    fn type_parameters(&self, from: usize, to: usize) -> HashSet<String> {
        let mut names = HashSet::new();
        let mut at = from;
        while at < to {
            let first = at + usize::from(self.is_word(at, "const"));
            names.extend(self.name(first));
            while at < to && !self.is(at, ',') {
                at = self.over(at);
            }
            at += 1;
        }
        names
    }

    /// Whether the attribute that is written at `at` makes a test of a function.
    fn makes_test(&self, at: usize, deep: usize) -> Test {
        // Those of the compiler.
        const OWN: &[&str] = &[
            "allow",
            "cfg",
            "cfg_attr",
            "cold",
            "deny",
            "deprecated",
            "doc",
            "expect",
            "export_name",
            "forbid",
            "inline",
            "link_section",
            "must_use",
            "no_mangle",
            "rustfmt",
            "should_panic",
            "target_feature",
            "track_caller",
            "unsafe",
            "warn",
        ];
        let path = self.path(at).map(|(path, ..)| path).unwrap_or_default();
        let (Some(first), Some(last)) = (path.first(), path.last()) else {
            return Test::No;
        };
        if first == "cfg_attr" && self.is(at + 1, '(') && deep < 4 {
            // The condition, and then the attributes that it is for.
            let end = self.past(at + 1).map_or(0, |past| past - 1);
            let mut found = Test::No;
            let mut at = at + 2;
            while at < end {
                if self.is(at, ',') {
                    found = found.max(self.makes_test(at + 1, deep + 1));
                }
                at = self.over(at);
            }
            return found;
        }
        // `test`, and the ones named after it: rstest, test_case, wasm_bindgen_test.
        match OWN.contains(&first.as_str()) {
            true => Test::No,
            false if last.contains("test") => Test::Yes,
            false if matches!(last.as_str(), "bench" | "quickcheck") => Test::Yes,
            false => Test::ByName,
        }
    }

    /// What the literal at `i` holds, without its quotes.
    fn unquoted(&self, i: usize) -> String {
        let token = &self.tokens[i];
        let written: String = self.raw[token.start..token.end].iter().collect();
        let written = written.trim_start_matches('r');
        written.trim_matches(['#', '"', '\'']).to_string()
    }
}

impl Reader<'_> {
    fn read(&mut self) {
        let end = self.text.tokens.len();
        self.file.scopes.push(Scope::of(Around::Module, "", 0));
        self.enter(end, 0, None, self.path.to_string(), None, 0);
        let mut at = 0;
        while at < end {
            while self.open.len() > 1 && self.now().end <= at {
                self.leave();
            }
            at = self.next(at).max(at + 1);
        }
        while !self.open.is_empty() {
            self.leave();
        }
    }

    fn now(&mut self) -> &mut Open {
        self.open.last_mut().expect("the file is never closed")
    }

    fn enter(
        &mut self,
        end: usize,
        scope: usize,
        one: Option<usize>,
        prefix: String,
        local: Option<Local>,
        start: usize,
    ) {
        self.open.push(Open {
            end,
            scope,
            prefix,
            start,
            one,
            quoted_until: 0,
            local,
            level: 0,
            pattern_until: 0,
            arrow: 0,
        });
    }

    fn leave(&mut self) {
        let Some(open) = self.open.pop() else {
            return;
        };
        if let (Some(one), Some(local)) = (open.one, open.local) {
            self.file.declared[one].values = local.values;
        }
    }

    fn next(&mut self, at: usize) -> usize {
        let open = self.open.last().expect("the file is never closed");
        let is_after = || ['{', '}', ';'].iter().any(|c| self.text.is(at - 1, *c));
        let can_start = at >= open.quoted_until && (at == open.start || is_after());
        let has_code = open.local.is_some();
        if can_start && let Some(next) = self.item(at) {
            return next;
        }
        match has_code {
            true => self.code(at),
            false => self.between(at),
        }
    }

    /// What is between items is given to a macro, which can declare what it is given.
    fn between(&mut self, at: usize) -> usize {
        let text = &self.text;
        let bracket = match text.path(at) {
            Some((path, past, _)) if text.is(past, '!') => {
                if path.last().is_some_and(|name| name.contains("quickcheck")) {
                    self.tests_until = text.over(past + 1);
                }
                past + 1 + usize::from(text.name(past + 1).is_some())
            }
            _ => at,
        };
        match text.kind(bracket) {
            Some(Kind::Mark('(' | '[')) => text.over(bracket),
            _ => bracket + 1,
        }
    }

    /// Where what opens at `open` ends. When that is not to be seen, before the next
    /// thing at the margin.
    fn end_of(&self, open: usize) -> usize {
        let limit = self.open.last().map_or(usize::MAX, |open| open.end);
        let next = || {
            let next = self.margin.partition_point(|i| *i <= open);
            self.margin.get(next).copied().unwrap_or(limit)
        };
        self.text.past(open).unwrap_or_else(next).min(limit)
    }

    /// Read what is declared at `at`, when something is. Gives where to read on.
    fn item(&mut self, at: usize) -> Option<usize> {
        let text = &self.text;
        if text.is(at, '#') && text.is(at + 1, '!') {
            let past = text.past(at + 2)?;
            self.now().start = past;
            return Some(past);
        }
        if self.open.len() > MOST_OPEN {
            return None;
        }
        let (mut i, mut test) = (at, Test::No);
        while text.is(i, '#') && text.is(i + 1, '[') {
            test = test.max(text.makes_test(i + 2, 0));
            i = text.past(i + 1)?;
        }
        let start = i;
        if text.is_word(i, "pub") {
            i += 1;
            if text.is(i, '(') {
                i = text.past(i)?;
            }
        }
        const BEFORE: &[&str] = &["async", "const", "default", "extern", "safe", "unsafe"];
        loop {
            let word = text.word(i)?;
            let mut next = i + 1;
            match word.as_str() {
                "extern" => {
                    next += usize::from(text.kind(next) == Some(Kind::Literal));
                    if text.is(next, '{') {
                        return Some(next + 1);
                    }
                }
                "async" | "const" | "default" | "safe" | "unsafe" | "auto" => {}
                _ => break,
            }
            // `const A` and `unsafe {` are no words before something else.
            let is_before = text.word(next).is_some_and(|next| {
                BEFORE.contains(&next.as_str())
                    || matches!(next.as_str(), "fn" | "impl" | "static" | "trait" | "type")
            });
            if !is_before {
                break;
            }
            i = next;
        }
        let here = Here { at, start, word: i };
        match text.word(i)?.as_str() {
            "fn" => self.function(here, test),
            "struct" | "enum" => self.of_type(here),
            "union" if text.name(i + 1).is_some() => self.of_type(here),
            "trait" => self.of_trait(here),
            "impl" => self.implementation(here),
            "mod" => self.module(here),
            "type" => self.alias(here),
            "const" | "static" => self.constant(here),
            "macro_rules" if text.is(i + 1, '!') => self.of_macro(here, i + 2),
            "macro" if text.name(i + 1).is_some() => self.of_macro(here, i + 1),
            "use" => {
                let end = text.past_semicolon(i);
                self.uses(i + 1, end);
                Some(end)
            }
            "extern" if text.is_word(i + 1, "crate") => {
                let end = text.past_semicolon(i);
                self.uses(i + 2, end);
                Some(end)
            }
            _ => None,
        }
    }

    /// Add what is declared here under `name`, which goes on up to `end`, and the part of
    /// it that says what it is up to `header`.
    fn declare(
        &mut self,
        here: Here,
        name: String,
        (what, kind): (What, &str),
        (header, end): (usize, usize),
    ) -> Option<usize> {
        let open = self.open.last()?;
        let (key, scope) = (format!("{}::{name}", open.prefix), open.scope);
        if what != What::Impl {
            if name.starts_with('$') || name == "_" || !AstIndex::fits(&key) {
                return None;
            }
            let text = &self.text;
            let start = here.start;
            let end = end.max(start + 1);
            let shown = match text.is_short(start, end) {
                true => end,
                false => header.clamp(start + 1, end),
            };
            // The attributes are a part of what a test does.
            let body = text.body(text.tokens[here.at].start, text.tokens[end - 1].end);
            self.index.index_node_at(
                &key,
                kind,
                &text.written(start, shown),
                &body,
                Vec::new(),
                Some((text.line(start), text.line(shown - 1))),
            );
            self.count += 1;
        }
        self.file.declared.push(Declared {
            key,
            name,
            what,
            scope,
            inner: scope,
            values: Vec::new(),
            gives: None,
            fields: HashMap::new(),
            variants: HashSet::new(),
            is_method: false,
            reach: match (
                self.text.is_word(here.start, "pub"),
                self.text.is(here.start + 1, '('),
            ) {
                (true, true) => Reach::Crate,
                (true, false) => Reach::All,
                (false, _) => Reach::Module,
            },
            mentions: BTreeSet::new(),
        });
        let one = self.file.declared.len() - 1;
        self.attributes(one, here.at, here.start);
        Some(one)
    }

    /// Make a scope in the one that is read.
    fn scope(&mut self, around: Around, name: &str, open_types: HashSet<String>) -> usize {
        let mut scope = Scope::of(around, name, self.now().scope);
        scope.open_types = open_types;
        self.file.scopes.push(scope);
        self.file.scopes.len() - 1
    }

    /// The type parameters at `i`, if there are some, and where they end.
    fn parameters(&self, i: usize) -> Option<(HashSet<String>, usize)> {
        if !self.text.is(i, '<') {
            return Some((HashSet::new(), i));
        }
        let past = self.text.past_generics(i)?;
        Some((self.text.type_parameters(i + 1, past - 1), past))
    }

    fn function(&mut self, here: Here, test: Test) -> Option<usize> {
        let text = &self.text;
        let (name, at) = text.plain(here.word + 1)?;
        let (open_types, at) = self.parameters(at)?;
        if !text.is(at, '(') {
            return None;
        }
        let past = text.past(at)?;
        let is_method = text.takes_self(at + 1);
        let given = text.given(at + 1, past - 1);
        let gives = match text.is_pair(past, '-', '>') {
            true => text.type_at(past + 2, 0).0,
            false => None,
        };
        let body = text.body_after(past);
        let end = match body {
            Some(open) => self.end_of(open),
            None => text.past_semicolon(past),
        };
        let is_in_code = self.open.last().is_some_and(|open| open.local.is_some());
        let kind = match test {
            _ if here.at < self.tests_until && !is_in_code => "test",
            Test::Yes => "test",
            Test::ByName if name.starts_with("test_") => "test",
            _ => "function",
        };
        let header = body.map_or(end, |open| open + 1);
        let what = (What::Function, kind);
        let Some(one) = self.declare(here, name.clone(), what, (header, end)) else {
            return Some(end);
        };
        let scope = self.scope(Around::Function, &name, open_types);
        let declared = &mut self.file.declared[one];
        (declared.inner, declared.gives, declared.is_method) = (scope, gives, is_method);
        self.types(one, here.word + 2, header.min(end));
        let Some(open) = body else {
            return Some(end);
        };
        let prefix = self.file.declared[one].key.clone();
        let local = Local::of(named(given), Part::OUTER);
        self.enter(end, scope, Some(one), prefix, Some(local), open);
        Some(open)
    }

    fn of_type(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let kind = text.word(here.word)?;
        let (name, at) = text.plain(here.word + 1)?;
        let (open_types, at) = self.parameters(at)?;
        let open = text.body_after(at);
        let end = match open {
            Some(open) => self.end_of(open),
            None => text.past_semicolon(at),
        };
        let mut fields = HashMap::new();
        let mut variants = HashSet::new();
        // From where on types are mentioned.
        let mut from = vec![(at, end)];
        match open {
            Some(open) if kind == "enum" => {
                from = vec![(at, open)];
                let mut i = open + 1;
                while i < end {
                    while text.is(i, '#') && text.is(i + 1, '[') {
                        from.push((i, text.over(i + 1)));
                        i = text.over(i + 1);
                    }
                    let Some((variant, past)) = text.plain(i) else {
                        i += 1;
                        continue;
                    };
                    variants.insert(variant);
                    i = past;
                    while i < end && !text.is(i, ',') {
                        i = text.over(i);
                    }
                    from.push((past, i.min(end)));
                    i += 1;
                }
            }
            Some(open) => {
                let given = text.given(open + 1, end.saturating_sub(1)).into_iter();
                fields.extend(given.filter_map(|(name, of)| Some((name, of?))));
            }
            None if text.is(at, '(') => {
                let past = text.past(at)?;
                let (mut i, mut place) = (at + 1, 0);
                while i + 1 < past {
                    while text.is(i, '#') {
                        i = text.over(i + 1);
                    }
                    if text.is_word(i, "pub") {
                        i += 1;
                        if text.is(i, '(') {
                            i = text.over(i);
                        }
                    }
                    let (of, mut to) = text.type_at(i, 0);
                    fields.extend(of.map(|of| (place.to_string(), of)));
                    while to + 1 < past && !text.is(to, ',') {
                        to = text.over(to);
                    }
                    i = to + 1;
                    place += 1;
                }
            }
            None => {}
        }
        let what = (What::Type, kind.as_str());
        let header = open.map_or(end, |open| open + 1);
        let Some(one) = self.declare(here, name.clone(), what, (header, end)) else {
            return Some(end);
        };
        let inner = self.scope(Around::Closed, &name, open_types);
        for (from, to) in from {
            self.types(one, from, to);
        }
        let declared = &mut self.file.declared[one];
        (declared.inner, declared.fields, declared.variants) = (inner, fields, variants);
        Some(end)
    }

    fn of_trait(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let (name, at) = text.plain(here.word + 1)?;
        let (open_types, at) = self.parameters(at)?;
        let open = text.body_after(at);
        let end = match open {
            Some(open) => self.end_of(open),
            None => text.past_semicolon(at),
        };
        let header = open.map_or(end, |open| open + 1);
        let what = (What::Trait, "trait");
        let Some(one) = self.declare(here, name.clone(), what, (header, end)) else {
            return Some(end);
        };
        let scope = self.scope(Around::Trait, &name, open_types);
        self.file.scopes[scope].one = Some(one);
        self.file.declared[one].inner = scope;
        self.types(one, here.word + 2, header);
        let Some(open) = open else {
            return Some(end);
        };
        let prefix = self.file.declared[one].key.clone();
        self.enter(end, scope, Some(one), prefix, None, open + 1);
        Some(open + 1)
    }

    fn implementation(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let (open_types, mut at) = self.parameters(here.word + 1)?;
        at += usize::from(text.is_word(at, "const"));
        let mut from = at;
        let (mut of, mut past) = text.type_at(at, 0);
        let mut by = None;
        if text.is_word(past, "for") {
            by = Some(of.map(|of| of.path).unwrap_or_default());
            from = past + 1;
            (of, past) = text.type_at(from, 0);
        }
        let open = text.body_after(past)?;
        let end = self.end_of(open);
        // The first name in it: `Gate` in `&'a mut gate::Gate<T>`. Not all have one.
        let mut first = from;
        let name = loop {
            if first >= past {
                break "unit".to_string();
            }
            if text.is_word(first, "fn") {
                break "fn".to_string();
            }
            if text.is(first, '\'') {
                first += 2;
                continue;
            }
            match text.path(first) {
                Some((path, past, _)) => {
                    let name = path.last().cloned().unwrap_or_default();
                    if !KEYWORDS.contains(&name.as_str()) {
                        break name;
                    }
                    first = past;
                }
                None => first += 1,
            }
        };
        if let Some(by) = &by
            && let Some(last) = by.last()
        {
            self.index.register_inheritance(&name, last);
            let whole = of.as_ref().map_or(name.clone(), |of| of.path.join("::"));
            if by.len() > 1 || whole != name {
                self.index.register_inheritance(&whole, &by.join("::"));
            }
        }
        let prefix = format!("{}::{name}", self.now().prefix);
        if !AstIndex::fits(&prefix) {
            return Some(end);
        }
        let one = self.declare(here, String::new(), (What::Impl, ""), (open, end))?;
        let scope = self.scope(Around::Impl, &name, open_types);
        let made = &mut self.file.scopes[scope];
        (made.of, made.by) = (of, by);
        self.file.declared[one].inner = scope;
        self.types(one, here.word + 1, open);
        self.enter(end, scope, Some(one), prefix, None, open + 1);
        Some(open + 1)
    }

    fn module(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let (name, at) = text.plain(here.word + 1)?;
        if text.is(at, ';') {
            // `#[path = "windows.rs"]`
            let path = (here.at..here.start).find(|i| {
                text.is_word(*i, "path")
                    && text.is(i + 1, '=')
                    && text.kind(i + 2) == Some(Kind::Literal)
            });
            let path = path.map(|i| text.unquoted(i + 2));
            let scope = self.now().scope;
            self.file.scopes[scope].files.push((name, path));
            return Some(at + 1);
        }
        if !text.is(at, '{') {
            return None;
        }
        let end = self.end_of(at);
        let prefix = format!("{}::{name}", self.now().prefix);
        if name.starts_with('$') || !AstIndex::fits(&prefix) {
            return Some(end);
        }
        let scope = self.scope(Around::Module, &name, HashSet::new());
        self.enter(end, scope, None, prefix, None, at + 1);
        Some(at + 1)
    }

    fn alias(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let (name, at) = text.plain(here.word + 1)?;
        let (open_types, at) = self.parameters(at)?;
        let end = text.past_semicolon(at);
        let open = self.open.last()?;
        let around = self.file.scopes[open.scope].around;
        if matches!(around, Around::Impl | Around::Trait) {
            if let Some(one) = open.one {
                self.types(one, at, end);
            }
            return Some(end);
        }
        let gives = match text.is(at, '=') {
            true => text.type_at(at + 1, 0).0,
            false => None,
        };
        if let Some(one) = self.declare(here, name.clone(), (What::Alias, "type"), (end, end)) {
            let inner = self.scope(Around::Closed, &name, open_types);
            self.types(one, at, end);
            let declared = &mut self.file.declared[one];
            (declared.inner, declared.gives) = (inner, gives);
        }
        Some(end)
    }

    fn constant(&mut self, here: Here) -> Option<usize> {
        let text = &self.text;
        let kind = text.word(here.word)?;
        let mut at = here.word + 1;
        // `static mut`, and `static ref` in `lazy_static!`.
        while text.is_word(at, "mut") || text.is_word(at, "ref") {
            at += 1;
        }
        let (name, at) = match text.is_word(at, "_") {
            true => ("_".to_string(), at + 1),
            false => text.plain(at)?,
        };
        if !text.is(at, ':') || text.is_pair(at, ':', ':') {
            return None;
        }
        let limit = self.open.last()?.end;
        let end = text.past_semicolon(at).min(limit);
        let (gives, _) = text.type_at(at + 1, 0);
        let value = text
            .next_mark(at + 1, |i| text.is(i, '='))
            .filter(|i| *i < end);
        let header = value.map_or(end, |value| value + 1);
        let what = (What::Constant, kind.as_str());
        // One without a name can declare things for all around it.
        let is_open = name == "_";
        let one = self.declare(here, name, what, (header, end));
        if let Some(one) = one {
            self.file.declared[one].gives = gives;
            self.types(one, at + 1, header);
        }
        let (Some(value), true) = (value, is_open || one.is_some()) else {
            return Some(end);
        };
        let around = self.now();
        let (scope, mut prefix) = (around.scope, around.prefix.clone());
        if let Some(one) = one {
            prefix.clone_from(&self.file.declared[one].key);
        }
        let local = Local::of(Vec::new(), Part::OUTER);
        self.enter(end, scope, one, prefix, Some(local), value + 1);
        Some(value + 1)
    }

    fn of_macro(&mut self, here: Here, name: usize) -> Option<usize> {
        let text = &self.text;
        let (name, at) = text.plain(name)?;
        let mut end = text.past(at)?;
        // `macro name($x:expr) { ... }`
        if text.is(end, '{') {
            end = text.past(end)?;
        }
        let one = self.declare(here, name, (What::Macro, "macro"), (at + 1, end));
        if let Some(one) = one {
            self.written_by(one, at, end);
        }
        Some(end + usize::from(self.text.is(end, ';')))
    }

    /// Read `a::{b as c, d::*}` from `from` up to `to`.
    fn uses(&mut self, from: usize, to: usize) {
        let scope = self.now().scope;
        let text = &self.text;
        let into = &mut self.file.scopes[scope];
        // How much of the path each brace that is open has in front.
        let mut path: Vec<String> = Vec::new();
        let mut around: Vec<usize> = Vec::new();
        let mut at = from;
        while at < to {
            if text.is(at, '{') {
                around.push(path.len());
            } else if text.is(at, ',') || text.is(at, '}') {
                path.truncate(around.last().copied().unwrap_or(0));
                if text.is(at, '}') {
                    around.pop();
                }
            } else if text.is(at, '*') && is_kept(&path) {
                into.globs.push(path.clone());
            } else if let Some((name, past)) = text.plain(at) {
                at = past;
                if text.is_pair(at, ':', ':') {
                    // Of a path that is too long, only that it is too long is kept.
                    if path.len() <= LONGEST_PATH {
                        path.push(name);
                    }
                    at += 2;
                    continue;
                }
                let mut is = name.clone();
                if text.is_word(at, "as") {
                    is = text.name(at + 1).unwrap_or_default();
                    at += 2;
                }
                let mut whole = path.clone();
                match name == "self" && !path.is_empty() {
                    true if is == "self" => is = path.last().cloned().unwrap_or_default(),
                    true => {}
                    false => whole.push(name),
                }
                // A trait that is only here for its methods has no name.
                if is == "_" {
                    is.clear();
                }
                if is_kept(&whole) {
                    into.uses.entry(is).or_default().push(whole);
                }
                continue;
            }
            at += 1;
        }
    }

    fn charge(&mut self, one: usize, mention: Mention) {
        let is_kept = match &mention {
            Mention::Path(path) | Mention::Macro(path) => is_kept(path),
            _ => true,
        };
        if is_kept {
            self.file.declared[one].mentions.insert(mention);
        }
    }

    /// The types and what else is mentioned where no code is, from `from` up to `to`.
    fn types(&mut self, one: usize, from: usize, to: usize) {
        let mut at = from;
        while at < to {
            if self.text.is(at, '#') && self.text.is(at + 1, '[') {
                let past = self.text.over(at + 1);
                self.attributes(one, at, past);
                at = past;
                continue;
            }
            if self.text.is(at, '\'') {
                at += 2;
                continue;
            }
            let Some((path, past, types)) = self.text.path(at) else {
                at += 1;
                continue;
            };
            for (from, to) in types {
                self.types_in(one, from, to);
            }
            // The name of a field or a parameter is none of these.
            let is_named =
                |name: &String| self.text.is(past, '(') || name.starts_with(char::is_uppercase);
            let is_type = path.len() > 1 || path.iter().all(is_named);
            let is_field = self.text.is(past, ':') && path.len() == 1;
            if is_type && !is_field && !KEYWORDS.contains(&path[0].as_str()) {
                self.charge(one, Mention::Path(path));
            }
            at = past;
        }
    }

    /// The names of types in angles, which can have others in theirs.
    fn types_in(&mut self, one: usize, from: usize, to: usize) {
        for at in from..to {
            let Some(name) = self.text.name(at) else {
                continue;
            };
            let is_first = !(at > 1 && self.text.is_pair(at - 2, ':', ':'));
            if is_first
                && !self.text.is(at - 1, '\'')
                && !KEYWORDS.contains(&name.as_str())
                && let Some((path, ..)) = self.text.path(at)
                && (path.len() > 1 || name.starts_with(char::is_uppercase))
            {
                self.charge(one, Mention::Path(path));
            }
        }
    }

    /// What the attributes from `from` up to `to` name.
    fn attributes(&mut self, one: usize, from: usize, to: usize) {
        /// Those of Rust's own, whose words are not names of anything.
        const PLAIN: &[&str] = &[
            "allow",
            "cfg",
            "clippy",
            "cold",
            "deny",
            "deprecated",
            "doc",
            "expect",
            "export_name",
            "feature",
            "forbid",
            "ignore",
            "inline",
            "link",
            "link_name",
            "macro_export",
            "macro_use",
            "must_use",
            "no_mangle",
            "non_exhaustive",
            "path",
            "repr",
            "rustfmt",
            "should_panic",
            "target_feature",
            "test",
            "track_caller",
            "warn",
        ];
        let mut at = from;
        while at < to {
            let open = at + 1;
            if !(self.text.is(at, '#') && self.text.is(open, '[')) {
                at += 1;
                continue;
            }
            let end = self.text.over(open).min(to);
            at = end;
            let Some((head, past, _)) = self.text.path(open + 1) else {
                continue;
            };
            if PLAIN.contains(&head[0].as_str()) {
                continue;
            }
            let is_derived = head[0] == "derive";
            if !is_derived {
                self.charge(one, Mention::Macro(head));
            }
            let mut i = past;
            while i < end {
                let is_value = self.text.is(i - 1, '=');
                if self.text.kind(i) == Some(Kind::Literal) && is_value {
                    // `serialize_with = "gate::sorted"`
                    let said = self.text.unquoted(i);
                    let path: Vec<String> = said.split("::").map(str::to_string).collect();
                    if path.iter().all(|part| AstIndex::is_valid_identifier(part)) {
                        self.charge(one, Mention::Path(path));
                    }
                }
                let Some((path, past, _)) = self.text.path(i) else {
                    i += 1;
                    continue;
                };
                let is_said = path.len() > 1
                    || is_derived
                    || is_value
                    || self.text.is(past, '(') && self.text.past(past) == Some(past + 2)
                    || path[0].starts_with(char::is_uppercase);
                if is_said && !self.text.is(past, '=') && !KEYWORDS.contains(&path[0].as_str()) {
                    self.charge(one, Mention::Path(path));
                }
                i = past;
            }
        }
    }

    /// What the code mentions that a macro writes, from `from` up to `to`.
    fn written_by(&mut self, one: usize, from: usize, to: usize) {
        let mut at = from;
        while at < to {
            let is_after = |mark| at > 0 && self.text.is(at - 1, mark);
            let (is_member, is_kind) = (is_after('.'), is_after(':'));
            let Some((path, past, _)) = self.text.path(at) else {
                at += 1;
                continue;
            };
            at = past;
            let is_called = self.text.is(past, '(');
            let first = &path[0];
            if is_member {
                if is_called && !first.starts_with('$') {
                    self.charge(one, Mention::Method(first.clone()));
                }
            } else if self.text.is(past, '!') && !first.starts_with('$') {
                self.charge(one, Mention::Macro(path));
            } else if (path.len() > 1 || is_called || first.starts_with(char::is_uppercase))
                && (first == "$crate" || !first.starts_with('$'))
                && !(is_kind
                    && path.len() == 1
                    && !is_called
                    && !first.starts_with(char::is_uppercase))
                && !KEYWORDS.contains(&first.as_str())
            {
                self.charge(one, Mention::Path(path));
            }
        }
    }
}

/// Where a declaration is: its attributes, the first word after those, and the word that
/// says what it is.
#[derive(Clone, Copy)]
struct Here {
    at: usize,
    start: usize,
    word: usize,
}

impl Scope {
    fn of(around: Around, name: &str, parent: usize) -> Self {
        Self {
            parent,
            around,
            name: name.to_string(),
            open_types: HashSet::new(),
            of: None,
            by: None,
            uses: HashMap::new(),
            globs: Vec::new(),
            files: Vec::new(),
            one: None,
        }
    }
}

impl Part {
    /// What is around all blocks of a function.
    const OUTER: Self = Self::Body {
        level: 0,
        ends_header: false,
        is_arm: false,
    };
}

/// Reading code: the blocks, what each declares, and what is mentioned in it.
impl Reader<'_> {
    fn code(&mut self, i: usize) -> usize {
        match self.text.kind(i) {
            Some(Kind::Mark(mark)) => self.mark(i, mark),
            Some(Kind::Literal) => self.literal(i),
            Some(Kind::Word) => self.word(i),
            Some(Kind::Arrow) => {
                // A guard can declare something: `x if let Some(y) = x.z() => y`.
                if i == self.now().arrow {
                    self.local().settle();
                }
                i + 1
            }
            None => i + 1,
        }
    }

    fn local(&mut self) -> &mut Local {
        self.now()
            .local
            .as_mut()
            .expect("only code is read like this")
    }

    fn mention(&mut self, mention: Mention) {
        if let Some(one) = self.now().one {
            self.charge(one, mention);
        }
    }

    fn mark(&mut self, i: usize, mark: char) -> usize {
        match mark {
            '#' if self.text.is(i + 1, '[') => {
                let past = self.text.over(i + 1);
                if let Some(one) = self.now().one {
                    self.attributes(one, i, past);
                }
                return past;
            }
            '{' => self.open_block(i),
            '}' => self.close_block(i),
            '(' | '[' => self.now().level += 1,
            ')' | ']' => {
                self.end_short(|_| true);
                let open = self.now();
                open.level = open.level.saturating_sub(1);
            }
            ',' => {
                self.end_short(|is_header| !is_header);
                self.next_arm(i + 1);
            }
            ';' => {
                self.end_short(|_| true);
                if self.now().level == 0 {
                    self.local().settle();
                }
            }
            '&' if self.text.is_pair(i, '&', '&') => {
                if matches!(self.local().kind(), Part::Header { .. }) && self.now().level == 0 {
                    self.local().settle();
                }
                return i + 2;
            }
            '|' => return self.closure(i),
            '\'' => return i + 2,
            '.' if self.text.is(i + 1, '.') => return i + 2,
            '.' => return self.member(i),
            _ => {}
        }
        i + 1
    }

    /// End what has no brace of its own and is over: closures, and what looked like an
    /// `if` and has no block. `ends` is told whether it is the latter. A bracket that
    /// closes one in it does not end it.
    fn end_short(&mut self, ends: impl Fn(bool) -> bool) {
        loop {
            let level = self.now().level;
            let (before, is_header, is_inner) = match self.local().kind() {
                Part::Closure { level: before } => (None, false, level > before),
                Part::Header { level: before, .. } => (Some(before), true, level > 0),
                _ => return,
            };
            if is_inner || !ends(is_header) || !self.local().close() {
                return;
            }
            if let Some(before) = before {
                self.now().level = before;
            }
        }
    }

    fn open_block(&mut self, i: usize) {
        let before = i.checked_sub(1);
        let is_after = |words: &[&str]| {
            let word = before.and_then(|before| self.text.word(before));
            word.is_some_and(|word| words.contains(&word.as_str()))
        };
        let is_plain = is_after(&["unsafe", "async", "const", "loop", "move"]);
        let after_arrow = before.is_some_and(|before| self.text.kind(before) == Some(Kind::Arrow));
        let open = self.now();
        let level = std::mem::take(&mut open.level);
        let kind = self.local().kind();
        match kind {
            Part::Header { is_match, .. } if level == 0 && !is_plain => {
                self.local().settle();
                if is_match {
                    self.local().open(Part::Arms { level });
                    self.arm(i + 1);
                    return;
                }
                self.local().open(Part::Body {
                    level,
                    ends_header: true,
                    is_arm: false,
                });
            }
            _ => self.local().open(Part::Body {
                level,
                ends_header: false,
                is_arm: after_arrow && matches!(kind, Part::Arms { .. }),
            }),
        }
    }

    fn close_block(&mut self, i: usize) {
        loop {
            let kind = self.local().kind();
            if !self.local().close() {
                return;
            }
            let (before, ends_header, mut is_whole) = match kind {
                Part::Closure { .. } => continue,
                Part::Header { level, .. } => {
                    self.now().level = level;
                    continue;
                }
                Part::Arms { level } => (level, true, true),
                Part::Body {
                    level,
                    ends_header,
                    is_arm,
                } => (level, ends_header, ends_header || is_arm),
            };
            self.now().level = before;
            if ends_header && let Part::Header { level, .. } = self.local().kind() {
                self.local().close();
                self.now().level = level;
            }
            // An arm that ends in a brace needs no comma.
            is_whole &= match self.text.kind(i + 1) {
                Some(Kind::Mark(mark)) => "|&#([-<:'".contains(mark),
                Some(Kind::Word) => {
                    !self.text.is_word(i + 1, "else") && !self.text.is_word(i + 1, "as")
                }
                Some(Kind::Literal) => true,
                _ => false,
            };
            if is_whole {
                self.next_arm(i + 1);
            }
            return;
        }
    }

    /// Start another arm at `i` when it is a `match` that is read.
    fn next_arm(&mut self, i: usize) {
        if matches!(self.local().kind(), Part::Arms { .. }) && self.now().level == 0 {
            self.arm(i);
        }
    }

    fn arm(&mut self, from: usize) {
        self.local().clear();
        let text = &self.text;
        let arrow = text.next_mark(from, |i| text.kind(i) == Some(Kind::Arrow));
        let Some(arrow) = arrow else {
            return;
        };
        let guard = text.next_mark(from, |i| i == arrow || text.is_word(i, "if"));
        let until = guard.unwrap_or(arrow);
        let names = text.names_in_pattern(from, until);
        let open = self.now();
        (open.arrow, open.pattern_until) = (arrow, until);
        let names = names.into_iter().map(|name| (name, None)).collect();
        self.local().take(names);
    }

    /// The closure that starts at `i`, or what else a `|` is.
    fn closure(&mut self, i: usize) -> usize {
        let text = &self.text;
        let is_start = match i.checked_sub(1).and_then(|before| text.kind(before)) {
            Some(Kind::Mark(mark)) => "(,={;[:&!".contains(mark),
            Some(Kind::Arrow) => true,
            Some(Kind::Word) => {
                let word = text.word(i - 1).unwrap_or_default();
                ["return", "move", "else", "in", "async", "static", "break"]
                    .contains(&word.as_str())
            }
            _ => false,
        };
        let is_pair = text.is_pair(i, '|', '|');
        if !is_start || i < self.open.last().map_or(0, |open| open.pattern_until) {
            return i + if is_pair { 2 } else { 1 };
        }
        let close = match is_pair {
            true => Some(i + 1),
            false => text.next_mark(i + 1, |at| text.is(at, '|')),
        };
        let Some(close) = close else {
            return i + 1;
        };
        let given = named(text.given(i + 1, close));
        if let Some(one) = self.now().one {
            self.types(one, i + 1, close);
        }
        let level = self.now().level;
        self.local().open(Part::Closure { level });
        self.local().take(given);
        close + 1
    }

    /// `.name` at `i` of something that says nothing about itself.
    fn member(&mut self, i: usize) -> usize {
        let Some((name, past)) = self.text.plain(i + 1) else {
            return i + 2;
        };
        let is_called = self.text.is(past, '(') || self.text.is_pair(past, ':', ':');
        if is_called && !self.charged.remove(&(i + 1)) {
            self.mention(Mention::Method(name));
        }
        past
    }

    fn literal(&mut self, i: usize) -> usize {
        let text = &self.text;
        let said = text.unquoted(i);
        let is_after = |words: &[&str]| {
            let first = i.checked_sub(words.len());
            first.is_some_and(|first| {
                let is_it = |(n, word): (usize, &&str)| {
                    let token = &text.tokens[first + n];
                    let written = &text.code[token.start..token.end];
                    written.iter().copied().eq(word.chars())
                };
                words.iter().enumerate().all(is_it)
            })
        };
        let mut found = Vec::new();
        if let Some(program) = said.strip_prefix("CARGO_BIN_EXE_") {
            found.push(Mention::Program(program.to_string()));
        } else if is_after(&["cargo_bin", "("]) || is_after(&["cargo_bin", "!", "("]) {
            found.push(Mention::Program(said.clone()));
        } else if said == "CARGO_PKG_NAME" && is_after(&["cargo_bin", "(", "env", "!", "("]) {
            found.push(Mention::Program(String::new()));
        }
        // A constant in `println!("{LIMIT:>4}")`.
        for part in said.split('{').skip(1) {
            let name = part.split(['}', ':']).next().unwrap_or_default();
            if name.starts_with(char::is_uppercase) && AstIndex::is_valid_identifier(name) {
                found.push(Mention::Name(name.to_string()));
            }
        }
        for mention in found {
            self.mention(mention);
        }
        let is_text = self.text.raw[self.text.tokens[i].start] != '\'';
        let chain = self.links(is_text.then(|| Value::is("str")), i + 1);
        self.calls(chain);
        i + 1
    }

    fn calls(&mut self, chain: Chain) {
        for (at, value, name) in chain.calls {
            let place = self.local().place_of(value);
            self.charged.insert(at);
            self.mention(Mention::On(place, name));
        }
    }

    fn word(&mut self, i: usize) -> usize {
        let word = self.text.word(i).unwrap_or_default();
        let in_pattern = i < self.now().pattern_until;
        match word.as_str() {
            "let" => {
                self.declares(i);
                return i + 1;
            }
            // The guard of an arm is no `if` with a block.
            "if" if i < self.now().arrow => return i + 1,
            "if" | "while" | "match" => {
                self.header(word == "match");
                return i + 1;
            }
            "for" if !self.text.is(i + 1, '<') => {
                self.repeats(i);
                return i + 1;
            }
            word if KEYWORDS.contains(&word) => return i + 1,
            _ => {}
        }
        let Some((path, past, types)) = self.text.path(i) else {
            if !word.starts_with(|c: char| c.is_ascii_digit()) {
                return i + 1;
            }
            // `1.5`, and not `1.max(2)`.
            let is_long = self.text.is(i + 1, '.')
                && self.text.kind(i + 2) == Some(Kind::Word)
                && self.text.name(i + 2).is_none();
            let past = i + if is_long { 3 } else { 1 };
            let chain = self.links(Some(Value::is(NUMBER)), past);
            self.calls(chain);
            return past;
        };
        // `b"text"`
        let is_prefix = self.text.kind(past) == Some(Kind::Literal)
            && self.text.tokens[past].start == self.text.tokens[past - 1].end;
        if is_prefix {
            return past;
        }
        if let Some(one) = self.now().one {
            for (from, to) in types {
                self.types_in(one, from, to);
            }
        }
        let is_one = path.len() == 1;
        if in_pattern {
            if !(is_one && is_variable(&path[0])) {
                self.mention(Mention::Path(path));
            }
            return past;
        }
        // `<Gate as Opens>::open`
        if i > 2 && self.text.is_pair(i - 2, ':', ':') && self.text.is(i - 3, '>') {
            self.mention(Mention::Method(path[path.len() - 1].clone()));
            return past;
        }
        let is = |mark| self.text.is(past, mark);
        let is_equal = is('=') && !self.text.is(past + 1, '=');
        let is_called = is('(');
        // The name of a field, or of an argument of a macro.
        if is_one && is_variable(&path[0]) && (is(':') || is_equal) {
            return past;
        }
        let is_macro = is('!') && !self.text.is(past + 1, '=');
        let is_own = is_one && (path[0] == "self" || self.local().has(&path[0]));
        let chain = self.chain(i, 0);
        if let Some(chain) = chain {
            self.calls(chain);
        }
        if is_macro {
            if QUOTES.contains(&path[path.len() - 1].as_str()) {
                self.now().quoted_until = self.text.over(past + 1);
            }
            self.mention(Mention::Macro(path));
        } else if !is_own {
            self.mention(match is_one && !is_called && is_variable(&path[0]) {
                true => Mention::Name(path.into_iter().next().unwrap_or_default()),
                false => Mention::Path(path),
            });
        }
        past
    }

    fn header(&mut self, is_match: bool) {
        let level = std::mem::take(&mut self.now().level);
        self.local().open(Part::Header { level, is_match });
    }

    /// `for x in all`
    fn repeats(&mut self, i: usize) {
        self.header(false);
        let text = &self.text;
        let Some(until) = text.next_mark(i + 1, |at| text.is_word(at, "in")) else {
            return;
        };
        let names = text.names_in_pattern(i + 1, until);
        let value = self
            .value(until + 1)
            .and_then(|value| value.then(Step::Each));
        self.now().pattern_until = until;
        self.wait(names, value);
    }

    fn wait(&mut self, names: Vec<String>, value: Option<Value>) {
        let value = value.filter(|_| names.len() == 1);
        for name in names {
            self.local().wait(name, value.clone());
        }
    }

    /// Take the names that `let` at `i` declares.
    fn declares(&mut self, i: usize) {
        let text = &self.text;
        let ends = |at: usize| {
            let is_typed = text.is(at, ':') && !text.is(at + 1, ':') && !text.is(at - 1, ':');
            is_typed || text.is(at, ';') || text.is(at, '=') && !text.is(at - 1, '.')
        };
        let Some(until) = text.next_mark(i + 1, ends) else {
            return;
        };
        let names = text.names_in_pattern(i + 1, until);
        let mut value = match text.is(until, ':') {
            true => text
                .type_at(until + 1, 0)
                .0
                .map(|of| Value::of(Root::Is(of))),
            false if text.is(until, '=') => self.value(until + 1),
            false => None,
        };
        let mut first = i + 1;
        while text.is_word(first, "mut") || text.is_word(first, "ref") || text.is(first, '&') {
            first += 1;
        }
        let is_held =
            (text.is_word(first, "Some") || text.is_word(first, "Ok")) && text.is(first + 1, '(');
        let is_whole = text.plain(first).is_some_and(|(_, past)| past == until);
        value = match is_held {
            true => value.and_then(|value| value.then(Step::Unwrap)),
            false => value.filter(|_| is_whole),
        };
        self.now().pattern_until = until;
        self.wait(names, value);
    }

    /// What the value that starts at `i` is, when all of it says so.
    fn value(&self, i: usize) -> Option<Value> {
        self.whole(i, 0)
            .filter(|(_, end)| match self.text.kind(*end) {
                None => true,
                Some(Kind::Mark(mark)) => {
                    ";,)]}{".contains(mark) || self.text.is_pair(*end, '&', '&')
                }
                Some(_) => self.text.is_word(*end, "else"),
            })
            .map(|(value, _)| value)
    }

    /// The value that starts at `i` and where it ends.
    fn whole(&self, i: usize, depth: usize) -> Option<(Value, usize)> {
        let mut at = i;
        while self.text.is(at, '&') || self.text.is(at, '*') || self.text.is_word(at, "mut") {
            at += 1;
            if !self.text.step() {
                return None;
            }
        }
        let chain = match self.text.kind(at)? {
            Kind::Literal if self.text.raw[self.text.tokens[at].start] != '\'' => {
                self.links(Some(Value::is("str")), at + 1)
            }
            _ => self.chain(at, depth)?,
        };
        Some((chain.value?, chain.end))
    }

    /// What starts with a name at `i`, and all that is asked of it.
    fn chain(&self, i: usize, depth: usize) -> Option<Chain> {
        let text = &self.text;
        let open = self.open.last()?;
        let local = open.local.as_ref()?;
        let (path, past, _) = text.path(i)?;
        let last = path.last()?.as_str();
        let is_one = path.len() == 1;
        if is_one && last != "self" && KEYWORDS.contains(&last) || last.starts_with('$') {
            return None;
        }
        let kept = |path: &Vec<String>| is_kept(path).then(|| path.clone());
        if is_one && last == "self" {
            return Some(self.links(Some(Value::of(Root::Own)), past));
        }
        if is_one && local.has(last) {
            let value = local.value_of(last).cloned();
            return Some(match text.is(past, '(') {
                true => self.links(None, text.over(past)),
                false => self.links(value, past),
            });
        }
        if text.is(past, '!') && !text.is(past + 1, '=') {
            let value = match last {
                "vec" => Some(Value::is("Vec")),
                "format" => Some(Value::is("String")),
                _ => None,
            };
            return Some(self.links(value, text.over(past + 1)));
        }
        if text.is(past, '(') {
            // `Box::new(x)` and `Some(x)` are taken for `x`.
            let of = path.len().checked_sub(2).map(|n| path[n].as_str());
            let is_seen_through = matches!(last, "Some" | "Ok") && is_one
                || last == "new" && of.is_some_and(|of| LENDS.contains(&of));
            let end = text.over(past);
            let value = match is_seen_through {
                true if depth < DEEPEST => self.whole(past + 1, depth + 1),
                true => None,
                false => kept(&path).map(|path| (Value::of(Root::Call(path)), end - 1)),
            };
            let value = value
                .filter(|(_, at)| *at + 1 == end)
                .map(|(value, _)| value);
            return Some(self.links(value, end));
        }
        let in_header = matches!(local.kind(), Part::Header { .. }) && open.level == 0;
        let is_named = last.starts_with(char::is_uppercase);
        if text.is(past, '{') && is_named && !in_header {
            let value = kept(&path).map(|path| {
                Value::of(Root::Is(Type {
                    path,
                    is_any: false,
                    holds: None,
                }))
            });
            return Some(self.links(value, text.over(past)));
        }
        let value = kept(&path).filter(|_| is_named);
        Some(self.links(value.map(|path| Value::of(Root::Path(path))), past))
    }

    /// What is asked of `value` from `i` on.
    fn links(&self, mut value: Option<Value>, i: usize) -> Chain {
        let text = &self.text;
        let mut calls = Vec::new();
        let mut at = i;
        while text.step() {
            let is_member = text.is(at, '.') && !text.is(at + 1, '.');
            if text.is(at, '?') {
                value = value.and_then(|value| value.then(Step::Unwrap));
                at += 1;
            } else if text.is(at, '[') && !text.is_fresh(at) {
                value = value.and_then(|value| value.then(Step::Each));
                at = text.over(at);
            } else if text.is(at, '(') && !text.is_fresh(at) {
                value = None;
                at = text.over(at);
            } else if is_member && let Some(name) = text.word(at + 1) {
                let named = at + 1;
                at = text.plain(named).map_or(at + 2, |(_, past)| past);
                if name == "await" {
                    continue;
                }
                if text.is_pair(at, ':', ':') && text.is(at + 2, '<') {
                    at = text.over(at + 2);
                }
                if !text.is(at, '(') {
                    value = value.and_then(|value| value.then(Step::Field(name)));
                    continue;
                }
                at = text.over(at);
                // Those of an unknown value are found where they are written.
                let Some(of) = value else {
                    value = None;
                    continue;
                };
                calls.push((named, of.clone(), name.clone()));
                value = of.then(Step::Method(name));
            } else {
                break;
            }
        }
        Chain {
            calls,
            value,
            end: at,
        }
    }
}

impl AstIndex {
    pub(crate) fn parse_rust_content(&self, file_path: &str, content: &str, count: &mut usize) {
        /// What a declaration can start with.
        const FIRST: &[&str] = &[
            "async",
            "const",
            "enum",
            "extern",
            "fn",
            "impl",
            "macro_rules",
            "mod",
            "pub",
            "static",
            "struct",
            "trait",
            "type",
            "union",
            "unsafe",
            "use",
        ];
        let clean = Self::strip_comments_and_strings(content, Self::extension_of(file_path));
        let structure: Vec<&str> = clean.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let text = Text::of(&structure, &raw, Strings::Rust);
        if text.tokens.is_empty() {
            return;
        }
        let starts_line = |at: usize| at == 0 || text.code[at - 1] == '\n';
        let is_first = |i: &usize| {
            let word = || text.word(*i).unwrap_or_default();
            starts_line(text.tokens[*i].start)
                && (text.is(*i, '#') || FIRST.contains(&word().as_str()))
        };
        let margin = (0..text.tokens.len()).filter(is_first).collect();
        let mut reader = Reader {
            path: file_path,
            text,
            margin,
            file: File::default(),
            index: self,
            count: 0,
            open: Vec::new(),
            charged: HashSet::new(),
            tests_until: 0,
        };
        reader.read();
        *count += reader.count;
        let file = reader.file;
        self.rust_files
            .write()
            .unwrap()
            .insert(file_path.to_string(), file);
    }
}

impl AstIndex {
    /// The edition that a Rust symbol is written in, by the manifest of its package. `None`
    /// when no manifest in the tree says so, or says it in a way that is not read here.
    pub fn edition_of_symbol(&self, symbol_path: &str) -> Option<String> {
        let canonical = self.get_symbol(symbol_path)?.symbol_path;
        let file = self
            .symbol_to_file
            .read()
            .unwrap()
            .get(&canonical)
            .cloned()?;
        if !file.ends_with(".rs") {
            return None;
        }
        let root = {
            let roots = self.file_roots.read().unwrap();
            roots
                .get(&file)
                .cloned()
                .or(self.scan_root.read().unwrap().clone())?
        };
        // From the outermost to the nearest.
        let manifests = beside(&root, std::iter::once(file.as_str()), "Cargo.toml");
        let mut nearest = manifests.iter().rev().map(|(_, text)| text.as_str());
        match nearest.find_map(|text| edition_in(text, "package"))? {
            Edition::Named(edition) => Some(edition),
            // Cargo takes a package that says nothing for one from before there were editions.
            Edition::Unsaid => Some("2015".to_string()),
            Edition::Shared => {
                match nearest.find_map(|text| edition_in(text, "workspace.package"))? {
                    Edition::Named(edition) => Some(edition),
                    _ => None,
                }
            }
        }
    }
}

enum Edition {
    Named(String),
    /// It is that of the workspace.
    Shared,
    Unsaid,
}

/// What a section of a manifest says about the edition, if the manifest has that section.
fn edition_in(manifest: &str, section: &str) -> Option<Edition> {
    let mut is_in = false;
    let mut found = None;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            let name = line.split(']').next()?.trim_start_matches('[').trim();
            is_in = name == section;
            if is_in {
                found = Some(Edition::Unsaid);
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| is_in) else {
            continue;
        };
        let year = value.split(['"', '\'']).nth(1).unwrap_or_default();
        let is_year = year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit());
        match key.trim() {
            "edition" if is_year => return Some(Edition::Named(year.to_string())),
            "edition" | "edition.workspace" => return Some(Edition::Shared),
            _ => {}
        }
    }
    found
}
