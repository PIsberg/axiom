//! What a Python file declares, and what runs for a test in it.
//!
//! A file is read as statements with their indentation. Which of the methods are
//! tests, and which fixtures they get, can depend on other files: on what a class
//! inherits, and on every `conftest.py` above. That is worked out in `settle`, when
//! all of them are read.

pub(crate) mod names;

use crate::AstIndex;
use crate::extents::{Extent, MOST_SHARED, Owner, share};
use crate::tokens::{DEEPEST, Kind, Strings, Text, in_name};
use axiom_proto::AstNode;
use names::{Names, Use};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::sync::Arc;

/// What a file says about its tests that other files have a part in.
#[derive(Default)]
pub(crate) struct Module {
    /// Whether pytest looks for tests in a file of this name.
    is_test: bool,
    classes: Vec<Class>,
    fixtures: Vec<Fixture>,
    /// The tests outside of a class.
    tests: Vec<String>,
    /// The functions that run before or after them.
    set_up: Vec<String>,
    asks: Vec<Asks>,
    /// The fixtures that every test in the file asks for.
    all_ask: Vec<String>,
    /// What is a method and read as if it were a field.
    pub(crate) properties: HashSet<String>,
    names: Names,
}

#[derive(Default)]
struct Class {
    key: String,
    name: String,
    /// The last names of what it inherits, as they are called where they are declared.
    bases: Vec<String>,
    methods: Vec<String>,
    /// Those named as a test is, and whether as `test_it` and not as `testIt`.
    likes: Vec<(String, bool)>,
    set_up: Vec<String>,
    /// The fixtures that every test in it asks for.
    asks: Vec<String>,
}

struct Fixture {
    key: String,
    name: String,
    within: Option<String>,
    always: bool,
}

/// The names of the fixtures that a function gets.
struct Asks {
    key: String,
    /// The class it is in, and whether that one inherits any.
    within: Option<(String, bool)>,
    names: Vec<String>,
}

struct Declared {
    name: Vec<String>,
    kind: &'static str,
    /// Lines counted from zero: with what is written above it, of its header, and of
    /// the whole.
    above: usize,
    first: usize,
    header: usize,
    last: usize,
    /// Where it is in the text, with its decorators.
    from: usize,
    to: usize,
    signature: String,
    bases: Vec<String>,
}

/// A `def` or a `class` whose end is not there yet.
struct Block {
    indent: usize,
    /// Which of the declared it is, and which of the extents.
    declared: usize,
    extent: usize,
    key: String,
    /// Which of the module's classes, for a class.
    class: Option<usize>,
    /// Which of the module's `asks`, for a test or a fixture.
    asks: Option<usize>,
    /// The parameters of a function, and where its body starts.
    parameters: Vec<String>,
    body: usize,
}

struct Import {
    written: String,
    line: usize,
}

struct Reader<'a> {
    file: &'a str,
    text: Text,
    /// Every `def` and `class`, none of which can be inside a bracket.
    keywords: Vec<usize>,
    /// The strings that name fixtures, by the token that says so.
    named: Vec<(usize, Vec<String>)>,
    blocks: Vec<Block>,
    declared: Vec<Declared>,
    extents: Vec<Extent>,
    imports: Vec<Import>,
    /// Which imports bind a name, the last of them.
    bound: HashMap<String, Vec<usize>>,
    /// What a bare name in this file stands for.
    means: HashMap<String, String>,
    variables: HashSet<String>,
    /// Where in the text a function has a parameter of some name: its body.
    parameters: HashMap<String, Vec<(usize, usize)>>,
    /// Where in the text the parameters themselves are.
    headers: HashSet<usize>,
    module: Module,
}

/// Things in a file, each with where it is.
type Placed<T> = Vec<(usize, T)>;

struct Decorator {
    /// The last part of its name.
    name: String,
    /// The brackets with its arguments.
    arguments: Option<(usize, usize)>,
}

/// A name can be bound by one import or another, as in `try` and `except`. Nobody
/// has more than this for one.
const BINDINGS: usize = 8;

const KEYWORDS: [&str; 22] = [
    "assert", "async", "await", "break", "continue", "del", "elif", "else", "except", "finally",
    "for", "global", "if", "lambda", "nonlocal", "not", "pass", "raise", "return", "try", "while",
    "with",
];

const SET_UP: [&str; 13] = [
    "setUp",
    "tearDown",
    "asyncSetUp",
    "asyncTearDown",
    "setUpClass",
    "tearDownClass",
    "setUpTestData",
    "setup_method",
    "teardown_method",
    "setup_class",
    "teardown_class",
    "setup",
    "teardown",
];

const MODULE_SET_UP: [&str; 8] = [
    "setUpModule",
    "tearDownModule",
    "setup_module",
    "teardown_module",
    "setup_function",
    "teardown_function",
    "setup",
    "teardown",
];

/// What a class can inherit that has no tests, of what is in no tree.
const PLAIN: [&str; 6] = ["object", "ABC", "Protocol", "Generic", "Enum", "NamedTuple"];

impl Reader<'_> {
    fn key(&self, names: &[String]) -> String {
        format!("{}::{}", self.file, names.join("::"))
    }

    /// The token after what starts at `i`, a bracket with all that is in it. One with
    /// a declaration in it was never closed.
    fn next(&self, i: usize) -> usize {
        let Some(past) = self.text.past(i) else {
            return i + 1;
        };
        let inside = self.keywords.partition_point(|at| *at <= i);
        match self.keywords.get(inside) {
            Some(at) if *at < past => i + 1,
            _ => past,
        }
    }

    /// Where the statement that starts at `at` ends.
    fn end_of(&self, at: usize) -> usize {
        let tokens = self.text.tokens.len();
        let mut i = self.next(at);
        while i < tokens {
            if self.text.is(i, ';') {
                return i + 1;
            }
            if self.text.is_fresh(i) && !self.text.is(i - 1, '\\') {
                return i;
            }
            i = self.next(i);
        }
        tokens
    }

    /// How far the line that token `i` is on is indented.
    fn indent(&self, i: usize) -> usize {
        let start = self.text.tokens[i].start;
        let before = self.text.raw[..start].iter().rev();
        let line: Vec<&char> = before.take_while(|c| **c != '\n').collect();
        let deeper = |at: usize, c: &&char| match c {
            '\t' => (at / 8 + 1) * 8,
            _ => at + 1,
        };
        line.iter().rev().fold(0, deeper)
    }

    fn read(&mut self) {
        let mut at = 0;
        let mut decorated = None;
        let mut asked = Vec::new();
        let mut named = 0;
        while at < self.text.tokens.len() {
            let end = self.end_of(at);
            if self.text.is_fresh(at) {
                self.close(self.indent(at), at);
            }
            while let Some((_, names)) = self.named.get(named).filter(|(i, _)| *i < end) {
                asked.extend(names.iter().cloned());
                named += 1;
            }
            // What is written on a declaration is not a statement of its own.
            if self.text.is(at, '@') {
                decorated.get_or_insert(at);
            } else {
                self.statement(at, end, decorated.take());
                self.ask(std::mem::take(&mut asked));
            }
            at = end;
        }
        self.close(0, at);
    }

    /// End the blocks that a statement with this indentation, from token `at`, is not in.
    fn close(&mut self, indent: usize, at: usize) {
        while let Some(block) = self.blocks.pop_if(|block| block.indent >= indent) {
            let last = self.text.last_line(at - 1);
            let one = &mut self.declared[block.declared];
            one.last = last;
            one.to = self.text.tokens[at - 1].end;
            self.extents[block.extent].last = last;
            for name in block.parameters {
                let bodies = self.parameters.entry(name).or_default();
                bodies.push((block.body, one.to));
            }
        }
    }

    /// Charge the fixtures that a string in the last statement names.
    fn ask(&mut self, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        for block in self.blocks.iter().rev() {
            if let Some(asks) = block.asks {
                self.module.asks[asks].names.extend(names);
                return;
            }
            if let Some(class) = block.class {
                self.module.classes[class].asks.extend(names);
                return;
            }
        }
        match self.blocks.first() {
            // What helps a test to one. Whoever calls it has it.
            Some(block) => self.module.asks.push(Asks {
                key: block.key.clone(),
                within: None,
                names,
            }),
            None => self.module.all_ask.extend(names),
        }
    }

    fn statement(&mut self, at: usize, end: usize, decorated: Option<usize>) {
        let from = decorated.unwrap_or(at);
        let def = at + usize::from(self.text.is_word(at, "async"));
        let word = self.text.word(def).unwrap_or_default();
        match word.as_str() {
            "def" | "class" => {
                if let Some(name) = self.name(def + 1)
                    && self.blocks.len() < DEEPEST
                {
                    self.declaration(from, at, def + 1, end, &name, word == "class");
                }
            }
            "import" | "from" if self.text.is_word(at, &word) => self.import(at, end),
            // Where modules are looked for says nothing about what any of them does.
            "sys" if self.text.is(at + 1, '.') && self.text.is_word(at + 2, "path") => {
                self.extents.push(Extent {
                    first: self.text.line(at),
                    last: self.text.last_line(end - 1),
                    owner: Owner::Nobody,
                });
            }
            _ if self.blocks.is_empty() => self.module_level(at, end, &word),
            _ => {
                let targets = self.assigned(at, end);
                self.module.names.locals.extend(targets);
            }
        }
        self.bind_locals(at, end);
    }

    fn name(&self, i: usize) -> Option<String> {
        let name = self.text.name(i);
        name.filter(|name| AstIndex::is_valid_identifier(name))
    }

    /// The names of `a.b.c` from token `i`, and the token after them.
    fn dotted(&self, i: usize, end: usize) -> (Vec<String>, usize) {
        let mut names = Vec::new();
        let mut at = i;
        while at < end
            && let Some(name) = self.name(at)
        {
            names.push(name);
            at += 1;
            if !self.text.is(at, '.') {
                break;
            }
            at += 1;
        }
        (names, at)
    }

    /// What is written above a declaration, from token `from` up to `at`.
    fn decorators(&self, from: usize, at: usize) -> Vec<Decorator> {
        let mut found = Vec::new();
        let mut i = from;
        while i < at {
            if !self.text.is(i, '@') || !self.text.is_fresh(i) {
                i = self.next(i);
                continue;
            }
            let (mut names, after) = self.dotted(i + 1, at);
            let past = self.next(after);
            if let Some(name) = names.pop() {
                let is_called = self.text.is(after, '(') && past > after + 1;
                found.push(Decorator {
                    name,
                    arguments: is_called.then(|| (after, past - 1)),
                });
            }
            i = past;
        }
        found
    }

    /// The parts of what is between the brackets `open` and `close`, by its commas.
    fn parts(&self, open: usize, close: usize) -> Vec<(usize, usize)> {
        let mut parts = Vec::new();
        let (mut from, mut i) = (open + 1, open + 1);
        while i < close {
            if self.text.is(i, ',') {
                parts.push((from, i));
                from = i + 1;
            }
            i = self.next(i);
        }
        parts.push((from, close));
        parts.retain(|(from, to)| from < to);
        parts
    }

    /// The text of the string that is token `i`.
    fn string(&self, i: usize) -> Option<String> {
        let token = self.text.tokens.get(i)?;
        if token.kind != Kind::Literal {
            return None;
        }
        let text: String = self.text.raw[token.start..token.end].iter().collect();
        Some(text.trim_matches(['"', '\'']).to_string())
    }

    /// The strings from token `from` up to `to`, taken apart at their commas.
    fn strings(&self, from: usize, to: usize) -> Vec<String> {
        let all = (from..to).filter_map(|i| self.string(i));
        let names = all.flat_map(|text| {
            let names = text.split(',').map(|name| name.trim().to_string());
            names.collect::<Vec<_>>()
        });
        names.filter(|n| AstIndex::is_valid_identifier(n)).collect()
    }

    /// Find where a string names a fixture.
    fn find_named(&mut self) {
        let mut i = 0;
        while i < self.text.tokens.len() {
            let names = ["usefixtures", "getfixturevalue"];
            if self.text.is(i + 1, '(')
                && names.iter().any(|name| self.text.is_word(i, name))
                && let past = self.next(i + 1)
                && past > i + 2
            {
                self.named.push((i, self.strings(i + 2, past - 1)));
                // One in another was a part of what that one names.
                i = past;
                continue;
            }
            i += 1;
        }
    }

    /// The parameters between two brackets that have no default. pytest gives those.
    fn asked(&self, open: usize, close: usize) -> Vec<String> {
        let parts = self.parts(open, close).into_iter();
        let given = parts.filter(|(from, to)| {
            let mut i = *from;
            while i < *to && !self.text.is(i, '=') {
                i = self.next(i);
            }
            i >= *to
        });
        given.filter_map(|(from, _)| self.name(from)).collect()
    }

    fn declaration(
        &mut self,
        from: usize,
        at: usize,
        name_at: usize,
        end: usize,
        name: &str,
        is_class: bool,
    ) {
        // The header: its name, what is in brackets, and what comes before the colon.
        let mut header = name_at + 1;
        let mut brackets = None;
        while header < end && !self.text.is(header, ':') {
            let past = self.next(header);
            if brackets.is_none() && self.text.is(header, '(') && past > header + 1 {
                brackets = Some((header, past - 1));
            }
            header = past;
        }
        let header = (header + 1).min(end);

        let around = self.blocks.last();
        let class = around.and_then(|block| block.class);
        let outer = around.map(|block| block.key.clone());
        let mut names = around.map_or(Vec::new(), |b| self.declared[b.declared].name.clone());
        names.push(name.to_string());
        let key = self.key(&names);

        let text = &self.text;
        let (first, last) = (text.line(at), text.line(header - 1));
        let shown = if text.is_short(at, end) { end } else { header };
        let mut declared = Declared {
            name: names,
            kind: if is_class { "class" } else { "function" },
            above: text.line(from),
            first,
            header: last,
            last,
            from: text.tokens[from].start,
            to: text.tokens[header - 1].end,
            signature: text.written(at, shown),
            bases: Vec::new(),
        };
        let mut block = Block {
            indent: self.indent(at),
            declared: self.declared.len(),
            extent: self.extents.len(),
            key: key.clone(),
            class: None,
            asks: None,
            parameters: Vec::new(),
            body: text.tokens[header - 1].end,
        };
        let owner = if is_class {
            declared.bases = brackets.map_or(Vec::new(), |(open, close)| self.bases(open, close));
            let last_name = |base: &String| base.rsplit('.').next().unwrap_or(base).to_string();
            self.module.classes.push(Class {
                key: key.clone(),
                name: name.to_string(),
                bases: declared.bases.iter().map(last_name).collect(),
                ..Class::default()
            });
            block.class = Some(self.module.classes.len() - 1);
            Owner::SetUp {
                tests: format!("{key}::"),
                symbol: Some(key),
            }
        } else {
            let decorators = self.decorators(from, at);
            if class.is_some() {
                declared.kind = "method";
            }
            for (from, to) in brackets.map_or(Vec::new(), |(open, close)| self.parts(open, close)) {
                let marks = (from..to).take_while(|i| self.text.is(*i, '*')).count();
                if let Some(name) = self.name(from + marks) {
                    self.headers.insert(self.text.tokens[from + marks].start);
                    block.parameters.push(name);
                }
            }
            let is_test = self.function(name, &key, class, &decorators, brackets, &mut block);
            if is_test {
                declared.kind = "test";
            }
            // Nobody has to call one of these for it to run, only to use the type.
            let is_dunder = name.starts_with("__") && name.ends_with("__");
            let is_read = decorators.iter().any(|one| {
                one.name.ends_with("property")
                    || matches!(one.name.as_str(), "setter" | "getter" | "deleter")
            });
            if is_read {
                self.module.properties.insert(name.to_string());
            }
            let runs = class.is_none() || is_dunder || is_read;
            Owner::Symbol {
                key,
                part_of: outer.filter(|_| runs),
            }
        };
        self.extents.push(Extent {
            first: declared.above,
            last,
            owner,
        });
        self.declared.push(declared);
        self.blocks.push(block);
    }

    /// What a class inherits, each under the name it has where it is declared.
    fn bases(&self, open: usize, close: usize) -> Vec<String> {
        let mut bases = Vec::new();
        for (from, to) in self.parts(open, close) {
            let (mut names, after) = self.dotted(from, to);
            if names.is_empty() || self.text.is(after, '=') {
                continue;
            }
            if let [one] = names.as_mut_slice()
                && let Some(real) = self.means.get(one)
            {
                one.clone_from(real);
            }
            bases.push(names.join("."));
        }
        bases
    }

    /// Note what a function has to do with tests, and whether it is one for certain.
    fn function(
        &mut self,
        name: &str,
        key: &str,
        class: Option<usize>,
        decorators: &[Decorator],
        brackets: Option<(usize, usize)>,
        block: &mut Block,
    ) -> bool {
        let named = |names: &[&str]| names.contains(&name);
        // What is in a function runs when that does.
        if class.is_none() && !self.blocks.is_empty() {
            return false;
        }
        let fixture = decorators
            .iter()
            .find(|one| one.name == "fixture" || one.name.ends_with("_fixture"));
        let within = class.map(|class| &self.module.classes[class]);
        let within = within.map(|class| (class.key.clone(), !class.bases.is_empty()));
        let is_like = fixture.is_none() && name.starts_with("test");

        let mut names = Vec::new();
        if (fixture.is_some() || is_like)
            && let Some((open, close)) = brackets
        {
            names = self.asked(open, close);
            let is_static = decorators.iter().any(|one| one.name == "staticmethod");
            if class.is_some() && !is_static && !names.is_empty() {
                names.remove(0);
            }
            // A parameter with a list of values is not a fixture.
            for (open, close) in decorators
                .iter()
                .filter(|one| one.name == "parametrize")
                .filter_map(|one| one.arguments)
            {
                if let Some((from, to)) = self.parts(open, close).first() {
                    let listed = self.strings(*from, *to);
                    names.retain(|name| !listed.contains(name));
                }
            }
        }
        if fixture.is_some() || is_like {
            block.asks = Some(self.module.asks.len());
            self.module.asks.push(Asks {
                key: key.to_string(),
                within: within.clone(),
                names,
            });
        }

        if let Some(fixture) = fixture {
            let arguments = fixture.arguments;
            let arguments = arguments.map_or(Vec::new(), |(open, close)| self.parts(open, close));
            let value = |of: &str| {
                let of_it = |(from, _): &&(usize, usize)| {
                    self.text.is_word(*from, of) && self.text.is(from + 1, '=')
                };
                arguments.iter().find(of_it).map(|(from, _)| from + 2)
            };
            let renamed = value("name").and_then(|i| self.string(i));
            let always = value("autouse").is_some_and(|i| !self.text.is_word(i, "False"));
            self.module.fixtures.push(Fixture {
                key: key.to_string(),
                name: renamed.unwrap_or_else(|| name.to_string()),
                within: within.map(|(class, _)| class),
                always,
            });
            return false;
        }
        let Some(class) = class else {
            if named(&MODULE_SET_UP) {
                self.module.set_up.push(key.to_string());
            }
            let is_test = name.starts_with("test_") || (is_like && self.module.is_test);
            if is_test {
                self.module.tests.push(key.to_string());
            }
            return is_test;
        };
        let class = &mut self.module.classes[class];
        class.methods.push(key.to_string());
        if named(&SET_UP) {
            class.set_up.push(key.to_string());
        }
        if is_like {
            let is_plain = name.starts_with("test_");
            class.likes.push((key.to_string(), is_plain));
        }
        false
    }

    /// Read `import a.b as c` or `from a import b, c as d`.
    fn import(&mut self, at: usize, end: usize) {
        let is_from = self.text.is_word(at, "from");
        let mut i = at + 1;
        let mut base = String::new();
        if is_from {
            while i < end && !self.text.is_word(i, "import") {
                // One that is longer is known to be, and by nothing else.
                if base.len() <= AstIndex::LONGEST_NAME {
                    match self.text.word(i) {
                        Some(word) => base.push_str(&word),
                        None if self.text.is(i, '.') => base.push('.'),
                        None => {}
                    }
                }
                i += 1;
            }
            i += 1;
        }
        // Each of the names has it, and there can be many.
        let base = (base.len() <= AstIndex::LONGEST_NAME).then(|| Arc::<str>::from(base));
        if is_from && self.text.is(i, '*') {
            self.module.names.imports_from(base.as_ref(), "*", None);
        }
        let this = self.imports.len();
        self.imports.push(Import {
            written: self.text.import(at, end),
            line: self.text.line(at),
        });
        self.extents.push(Extent {
            first: self.text.line(at),
            last: self.text.last_line(end - 1),
            owner: Owner::Nobody,
        });
        while i < end {
            let (names, after) = self.dotted(i, end);
            let (Some(top), Some(last)) = (names.first(), names.last()) else {
                i += 1;
                continue;
            };
            let renamed = self.text.is_word(after, "as").then(|| self.name(after + 1));
            i = after;
            let renamed = renamed.flatten();
            match is_from {
                true => {
                    let renamed = renamed.as_deref();
                    self.module.names.imports_from(base.as_ref(), last, renamed);
                }
                false => self.module.names.imports(&names, renamed.as_deref()),
            }
            let name = match renamed {
                Some(name) => {
                    i = after + 2;
                    name
                }
                None => top.clone(),
            };
            let bindings = self.bound.entry(name.clone()).or_default();
            if bindings.len() == BINDINGS {
                bindings.remove(0);
            }
            bindings.push(this);
            self.means.insert(name, last.clone());
        }
    }

    /// Read a statement that is in no function and no class.
    fn module_level(&mut self, at: usize, end: usize, word: &str) {
        if KEYWORDS.contains(&word) {
            // `if small: LIMIT = 1` has a statement after the colon.
            let mut i = at;
            while i < end && !self.text.is(i, ':') {
                i = self.next(i);
            }
            let word = self.text.word(i + 1).unwrap_or_default();
            if i + 1 < end && !KEYWORDS.contains(&word.as_str()) {
                self.module_level(i + 1, end, &word);
            }
            return;
        }
        // `type Name = ...`
        let is_type = word == "type"
            && self.name(at + 1).is_some()
            && (self.text.is(at + 2, '=') || self.text.is(at + 2, '['));
        let mut targets = match is_type {
            true => self.name(at + 1).into_iter().collect(),
            false => self.assigned(at, end),
        };
        targets.retain(|name| !name.starts_with("__"));
        // What is done to a variable, `app.add(page)`, is a part of what it is.
        if targets.is_empty() && self.variables.contains(word) {
            self.variable(at, end, word, false);
        }
        for name in &targets {
            self.variable(at, end, name, true);
        }
    }

    /// The names that the statement from token `at` up to `end` gives a value, `a` and `b` in
    /// `a = b = c` and `a` in `a: int`.
    fn assigned(&self, at: usize, end: usize) -> Vec<String> {
        let mut targets = Vec::new();
        if self.text.is(at + 1, ':') {
            targets.extend(self.name(at));
            return targets;
        }
        let (mut i, mut start) = (at, at);
        while i < end {
            let is_assignment = self.text.is(i, '=') && !self.text.is(i + 1, '=');
            let follows = |mark| i > 0 && self.text.is(i - 1, mark);
            if is_assignment && !"=!<>+-*/%&|^@:~".chars().any(follows) {
                self.targets(start, i, &mut targets);
                start = i + 1;
            }
            i = self.next(i);
        }
        targets
    }

    /// Note the names that a statement binds without assigning to them: in a loop or a
    /// comprehension, behind `as`, before `:=`, and as the parameters of a `lambda`.
    fn bind_locals(&mut self, at: usize, end: usize) {
        if self.text.is_word(at, "import") || self.text.is_word(at, "from") {
            return;
        }
        let mut found = Vec::new();
        for i in at..end {
            let Some(word) = self.text.word(i) else {
                let is_walrus = self.text.is(i, ':') && self.text.is(i + 1, '=');
                found.extend(self.name(i.wrapping_sub(1)).filter(|_| is_walrus && i > at));
                continue;
            };
            let until = |is_end: &dyn Fn(usize) -> bool| {
                (i + 1..end.min(i + 200))
                    .find(|to| is_end(*to))
                    .unwrap_or(i + 1)
            };
            match word.as_str() {
                "for" => {
                    let to = until(&|to| self.text.is_word(to, "in"));
                    self.targets(i + 1, to, &mut found);
                }
                "lambda" => {
                    let to = until(&|to| self.text.is(to, ':'));
                    found.extend((i + 1..to).filter_map(|i| self.name(i)));
                }
                "as" => found.extend(self.name(i + 1)),
                _ => {}
            }
        }
        self.module.names.locals.extend(found);
    }

    /// The names that are bound in `a, (b, *c)`, from token `from` up to `to`.
    fn targets(&self, from: usize, to: usize, found: &mut Vec<String>) {
        let mut i = from;
        while i < to {
            let is_after =
                |marks: &str| i == from || marks.chars().any(|mark| self.text.is(i - 1, mark));
            if let Some(name) = self.name(i) {
                let is_before = ",)]".chars().any(|mark| self.text.is(i + 1, mark));
                if is_after(",([*") && (i + 1 == to || is_before) {
                    found.push(name);
                }
                i += 1;
            } else if is_after(",([") {
                i += 1;
            } else {
                // A subscript or a call.
                i = self.next(i);
            }
        }
    }

    fn variable(&mut self, at: usize, end: usize, name: &str, is_new: bool) {
        let names = vec![name.to_string()];
        let key = self.key(&names);
        let text = &self.text;
        let (first, last) = (text.line(at), text.last_line(end - 1));
        self.extents.push(Extent {
            first,
            last,
            owner: Owner::SetUp {
                tests: format!("{}::", self.file),
                symbol: Some(key),
            },
        });
        if !is_new {
            return;
        }
        let shown = if text.is_short(at, end) { end } else { at + 1 };
        self.declared.push(Declared {
            name: names,
            kind: "variable",
            above: first,
            first,
            header: text.line(shown.max(at + 1) - 1),
            last,
            from: text.tokens[at].start,
            to: text.tokens[end - 1].end,
            signature: text.written(at, shown),
            bases: Vec::new(),
        });
        self.variables.insert(name.to_string());
    }

    /// Everything that the file mentions, with its line, and where in the text an import is.
    /// What a name stands for is found out when all files are read.
    fn uses(&mut self) -> (Placed<Use>, Placed<usize>) {
        for one in self.declared.iter().filter(|d| d.name.len() == 1) {
            let name = &one.name[0];
            self.means.insert(name.clone(), name.clone());
            self.module.names.declares(name);
        }
        for bodies in self.parameters.values_mut() {
            bodies.sort_unstable();
        }
        let mut within = Within::of(&self.declared);
        let (code, raw) = (&self.text.code, &self.text.raw);
        let (mut uses, mut mentions) = (Vec::new(), Vec::new());
        let mut keys: HashSet<Arc<str>> = HashSet::new();
        let (mut at, mut line) = (0, 0);
        // What is before the next dot, when that is a name of this file with members of it.
        let mut path: Option<Vec<String>> = None;
        let mut word = String::new();
        while at < code.len() {
            if !in_name(code[at]) {
                line += usize::from(code[at] == '\n');
                at += 1;
                continue;
            }
            let start = at;
            while at < code.len() && in_name(code[at]) {
                at += 1;
            }
            // The name in a `def` or a `class` is not a use of it.
            let is_declared = matches!(word.as_str(), "def" | "class");
            word.clear();
            word.extend(&code[start..at]);
            if !AstIndex::is_valid_identifier(&word) {
                path = None;
                continue;
            }
            let is_member = start > 0 && code[start - 1] == '.';
            let mut after = code[at..].iter().take_while(|c| **c != '\n');
            let next = after.find(|c| **c != ' ');
            // `limit=3` in a call or a header, and `limit = 3`, name another one.
            let is_bound =
                (next == Some(&'=') && after.next() != Some(&'=')) || self.headers.contains(&start);
            // A type is used in more ways than by a call.
            let is_called = next == Some(&'(') || word.starts_with(char::is_uppercase);
            let goes_on = next == Some(&'.');
            if is_member {
                let name = word.clone();
                if let Some(of) = path.take() {
                    if goes_on && of.len() < DEEPEST_NAME {
                        path = Some(of.iter().chain([&name]).cloned().collect());
                    }
                    uses.push((
                        line,
                        Use::Member {
                            of,
                            name,
                            is_called,
                        },
                    ));
                    continue;
                }
                // A method of a string is one of the language.
                let is_of_text =
                    start > 1 && code[start - 2] == ' ' && matches!(raw[start - 2], '"' | '\'');
                if is_of_text {
                    continue;
                }
                if is_called {
                    uses.push((line, Use::Any(name)));
                } else if !is_bound {
                    uses.push((line, Use::Read(name)));
                    // `self.step` hands on a method, for something else to call.
                    let before = code[..start - 1].iter().rev();
                    let before: String = before.take_while(|c| in_name(**c)).take(5).collect();
                    if matches!(before.as_str(), "fles" | "slc") && within.last.contains(&*word) {
                        uses.push((line, Use::Any(word.clone())));
                    }
                }
                continue;
            }
            path = None;
            if is_declared {
                continue;
            }
            if !is_bound && let Some((name, is_of_class)) = within.declares(&word, start, line) {
                // What has no key in the index leads nowhere, and another has it on many lines.
                let key = self.key(&name);
                if AstIndex::fits(&key) {
                    let known = keys.get(key.as_str()).cloned();
                    let key = known.unwrap_or_else(|| Arc::from(key));
                    keys.insert(key.clone());
                    uses.push((line, Use::Key(key)));
                }
                // In the body of a class it can be the one outside, up to where it is declared.
                if !is_of_class {
                    continue;
                }
            }
            let ranges = self.parameters.get(&word).map_or(&[][..], Vec::as_slice);
            let before = ranges.partition_point(|(from, _)| *from <= start);
            if is_bound {
                continue;
            }
            if before > 0 && start < ranges[before - 1].1 {
                if is_called {
                    uses.push((line, Use::Local(word.clone())));
                }
                continue;
            }
            let name = word.clone();
            uses.push((line, Use::Bare { name, is_called }));
            path = goes_on.then(|| vec![word.clone()]);
            if let Some(imports) = self
                .bound
                .get(&word)
                .filter(|_| self.means.contains_key(&word))
            {
                let others = imports
                    .iter()
                    .filter(|one| self.imports[**one].line != line);
                mentions.extend(others.map(|one| (start, *one)));
            }
        }
        (uses, mentions)
    }
}

/// How many names can stand before a dot for it to be known what they are.
const DEEPEST_NAME: usize = 8;

/// The names that only mean something in a class or a function, where they are declared.
struct Within<'a> {
    names: HashSet<&'a [String]>,
    /// The last part of each.
    last: HashSet<&'a str>,
    waiting: std::iter::Peekable<std::slice::Iter<'a, Declared>>,
    /// What a place in the text is in, an outer one before an inner.
    around: Vec<&'a Declared>,
}

impl<'a> Within<'a> {
    fn of(declared: &'a [Declared]) -> Self {
        let inner = declared.iter().filter(|one| one.name.len() > 1);
        let names: HashSet<&[String]> = inner.map(|one| &one.name[..]).collect();
        let last = names.iter().filter_map(|name| name.last());
        Self {
            last: last.map(String::as_str).collect(),
            names,
            waiting: declared.iter().peekable(),
            around: Vec::new(),
        }
    }

    /// What `word` names when that is declared in what this place is in, and whether that is a
    /// class. Places have to be asked for in order.
    fn declares(&mut self, word: &str, at: usize, line: usize) -> Option<(Vec<String>, bool)> {
        if !self.last.contains(word) {
            return None;
        }
        while let Some(next) = self.waiting.next_if(|one| one.from <= at) {
            while self.around.last().is_some_and(|one| one.to <= next.from) {
                self.around.pop();
            }
            self.around.push(next);
        }
        while self.around.last().is_some_and(|one| one.to <= at) {
            self.around.pop();
        }
        // The decorators and the header of a function are not in it.
        let is_in = |one: &&&Declared| one.kind == "class" || line > one.header;
        let around = self.around.iter().rev().filter(is_in).enumerate();
        // A function in a class does not see the names of that.
        let mut seen = around.filter(|(n, one)| *n == 0 || one.kind != "class");
        seen.find_map(|(_, one)| {
            let mut name = one.name.clone();
            name.push(word.to_string());
            let is_there = self.names.contains(&name[..]);
            is_there.then(|| (name, one.kind == "class"))
        })
    }
}

/// What the name of a field that is read starts with, which only means something when
/// there is a property by that name.
pub(crate) const READ: &str = ".";

/// How many of one name are taken as they are.
const FEW: usize = 8;

/// What the classes of all files inherit from each other, by name.
struct Family<'a> {
    /// Each with its file.
    classes: Vec<(&'a str, &'a Class)>,
    by_name: HashMap<Name<'a>, Vec<usize>>,
    /// Which classes inherit what has a name.
    below: HashMap<Name<'a>, Vec<usize>>,
}

/// The name of a class, and the file when it is one of that file that is meant.
type Name<'a> = (Option<&'a str>, &'a str);

impl<'a> Family<'a> {
    fn of(files: &BTreeMap<&'a str, &'a Module>) -> Self {
        let classes = files.iter();
        let classes = classes.flat_map(|(file, m)| m.classes.iter().map(|class| (*file, class)));
        let mut family = Self {
            classes: classes.collect(),
            by_name: HashMap::new(),
            below: HashMap::new(),
        };
        for (i, (file, class)) in family.classes.iter().enumerate() {
            for file in [Some(*file), None] {
                let named = family.by_name.entry((file, &class.name)).or_default();
                named.push(i);
            }
        }
        for i in 0..family.classes.len() {
            for name in family.above(i) {
                family.below.entry(name).or_default().push(i);
            }
        }
        family
    }

    /// The names that a class inherits.
    fn above(&self, i: usize) -> Vec<Name<'a>> {
        let (file, class) = self.classes[i];
        let bases = class.bases.iter().map(String::as_str);
        let names = bases.map(|base| {
            let here = (Some(file), base);
            // `class Gate(other.Gate)` does not inherit itself.
            match self.by_name.contains_key(&here) && base != class.name {
                true => here,
                false => (None, base),
            }
        });
        names.collect()
    }

    fn named(&self, name: Name<'a>) -> &[usize] {
        self.by_name.get(&name).map_or(&[], Vec::as_slice)
    }

    /// Which classes inherit from any of `from`, however far below.
    fn heirs(&self, from: Vec<usize>) -> HashSet<usize> {
        let mut found = HashSet::new();
        let mut waiting = from;
        let mut met: HashSet<Name> = HashSet::new();
        while let Some(i) = waiting.pop() {
            let (file, class) = self.classes[i];
            for name in [(Some(file), class.name.as_str()), (None, &class.name)] {
                if met.insert(name) {
                    let below = self.below.get(&name).into_iter().flatten();
                    waiting.extend(below.filter(|heir| found.insert(**heir)));
                }
            }
        }
        found
    }

    /// Those classes and everything that they inherit.
    fn with_above(&self, from: &HashSet<usize>) -> BTreeSet<usize> {
        let mut found: BTreeSet<usize> = from.iter().copied().collect();
        let mut waiting: Vec<usize> = found.iter().copied().collect();
        let mut met: HashSet<Name> = HashSet::new();
        while let Some(i) = waiting.pop() {
            for name in self.above(i) {
                if met.insert(name) {
                    let above = self.named(name).iter();
                    waiting.extend(above.filter(|one| found.insert(**one)));
                }
            }
        }
        found
    }

    fn which(&self, is: impl Fn(&Class, &[Name<'a>]) -> bool) -> Vec<usize> {
        let all = 0..self.classes.len();
        all.filter(|i| is(self.classes[*i].1, &self.above(*i)))
            .collect()
    }
}

/// The fixtures of all files.
#[derive(Default)]
struct Fixtures<'a> {
    /// Those outside of a class, by file and name.
    in_file: HashMap<&'a str, HashMap<&'a str, &'a str>>,
    /// Those in one, by its key and theirs.
    in_class: HashMap<(&'a str, &'a str), &'a str>,
    /// Those in any class, and all, by name.
    in_classes: HashMap<&'a str, Vec<&'a str>>,
    all: HashMap<&'a str, Vec<&'a str>>,
    /// Those that are there for every test of a file or a class, by the key of that.
    always: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Fixtures<'a> {
    fn of(files: &BTreeMap<&'a str, &'a Module>) -> Self {
        let mut found = Self::default();
        for (file, module) in files {
            for one in &module.fixtures {
                let (key, name) = (one.key.as_str(), one.name.as_str());
                found.all.entry(name).or_default().push(key);
                let scope = match &one.within {
                    Some(class) => {
                        found.in_class.insert((class, name), key);
                        found.in_classes.entry(name).or_default().push(key);
                        class.as_str()
                    }
                    None => {
                        found.in_file.entry(file).or_default().insert(name, key);
                        file
                    }
                };
                if one.always {
                    found.always.entry(scope).or_default().push(key);
                }
            }
        }
        found
    }

    /// The fixtures that `name` stands for when `by`, in some file and perhaps some
    /// class, asks for it: the nearest, as pytest takes it, or any where that is not
    /// known. A fixture can be imported, or come from a plugin that this tree has.
    fn named(
        &self,
        by: &str,
        file: &str,
        within: Option<&(String, bool)>,
        name: &str,
        edges: &mut Edges<'a>,
    ) -> Vec<String> {
        let mut found = Vec::new();
        if let Some((class, inherits)) = within {
            if let Some(key) = self.in_class.get(&(class, name)).filter(|key| **key != by) {
                return vec![format!("{key}::")];
            }
            if let Some(inherited) = self.in_classes.get(name).filter(|_| *inherits) {
                found = edges.any_of(inherited);
            }
        }
        // In the file, and then in the conftest.py of each directory above.
        let there = |file: &str| {
            let key = self.in_file.get(file)?.get(name)?;
            Some(*key).filter(|key| *key != by)
        };
        let mut nearest = there(file);
        let mut directory = file;
        while nearest.is_none()
            && let Some((above, _)) = directory.rsplit_once('/')
        {
            nearest = there(&format!("{above}/{CONFTEST}"));
            directory = above;
        }
        let nearest = nearest.or_else(|| there(CONFTEST));
        match nearest {
            Some(key) => found.push(format!("{key}::")),
            None => found.extend(
                self.all
                    .get(name)
                    .map_or(Vec::new(), |all| edges.any_of(all)),
            ),
        }
        found
    }
}

const CONFTEST: &str = "conftest.py";

/// What depends on what, besides what is mentioned. A name that ends in `::` is all
/// that this one has, and no step further away.
#[derive(Default)]
struct Edges<'a> {
    all: Vec<(String, String)>,
    /// The first of those that stand for others of the same name.
    first: HashSet<&'a str>,
}

impl<'a> Edges<'a> {
    fn add(&mut self, from: &str, to: &str) {
        if to.strip_suffix("::") != Some(from) {
            self.all.push((from.to_string(), to.to_string()));
        }
    }

    /// Everything that all of these have. Of many, the first has what the others have.
    fn any_of(&mut self, all: &[&'a str]) -> Vec<String> {
        if all.len() <= FEW {
            return all.iter().map(|key| format!("{key}::")).collect();
        }
        if self.first.insert(all[0]) {
            for other in &all[1..] {
                self.add(all[0], &format!("{other}::"));
            }
        }
        vec![format!("{}::", all[0])]
    }

    fn share(&mut self, takers: &[&str], taken: &[String]) {
        share(MOST_SHARED, takers, taken, |taker, one| {
            self.add(taker, one)
        });
    }
}

/// Say which methods and classes are tests, and what every test has that runs for it.
///
/// A class whose own methods are in the index does not stand for them. One that inherits
/// tests runs those under its name, and no other symbol says so.
pub(crate) fn settle(
    nodes: &mut HashMap<String, AstNode>,
    modules: &HashMap<String, Module>,
) -> Vec<(String, String)> {
    let files: BTreeMap<&str, &Module> = modules.iter().map(|(f, m)| (f.as_str(), m)).collect();
    let family = Family::of(&files);
    let fixtures = Fixtures::of(&files);
    let mut edges = Edges::default();

    // unittest runs what inherits its TestCase, and pytest that and what is called Test.
    // Of what is inherited from elsewhere, nobody here knows whether it is one.
    let is_case = |name: &str| name.ends_with("TestCase");
    let mut cases = family.which(|class, _| class.bases.iter().any(|base| is_case(base)));
    cases.extend(family.heirs(cases.clone()));
    let cases: HashSet<usize> = cases.into_iter().collect();
    let is_unknown = |name: &Name| {
        family.named(*name).is_empty() && !is_case(name.1) && !PLAIN.contains(&name.1)
    };
    let mut unknown = family.which(|_, above| above.iter().any(is_unknown));
    unknown.extend(family.heirs(unknown.clone()));
    let unknown: HashSet<usize> = unknown.into_iter().collect();
    let in_a_test = |i: usize| files[family.classes[i].0].is_test;
    let run: HashSet<usize> = (0..family.classes.len())
        .filter(|i| {
            family.classes[*i].1.name.starts_with("Test")
                || cases.contains(i)
                || (in_a_test(*i) && unknown.contains(i))
        })
        .collect();
    let have_more = family.heirs(family.which(|class, _| !class.likes.is_empty()));

    let mut tests: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut inherited: BTreeMap<Name, Vec<&str>> = BTreeMap::new();
    for (file, module) in &files {
        let of_file = tests.entry(file).or_default();
        of_file.extend(module.tests.iter().map(String::as_str));
    }
    for i in family.with_above(&run) {
        let (file, class) = family.classes[i];
        let mut takers = vec![class.key.as_str()];
        if run.contains(&i) {
            let any = cases.contains(&i) || in_a_test(i);
            let own = class.likes.iter().filter(|(_, is_plain)| any || *is_plain);
            takers.extend(own.map(|(key, _)| key.as_str()));
        }
        let is_test = run.contains(&i) && (have_more.contains(&i) || unknown.contains(&i));
        let of_file = tests.entry(file).or_default();
        for key in takers.iter().skip(usize::from(!is_test)) {
            of_file.push(key);
            if let Some(node) = nodes.get_mut(*key) {
                node.kind = "test".to_string();
            }
        }

        // What runs for each, in this class and in those above it.
        let own = class.set_up.iter().map(String::as_str);
        let always = fixtures
            .always
            .get(class.key.as_str())
            .into_iter()
            .flatten();
        let own = own.chain(always.copied());
        let mut taken: Vec<String> = own.map(|key| format!("{key}::")).collect();
        let within = (class.key.clone(), !class.bases.is_empty());
        for name in &class.asks {
            taken.extend(fixtures.named(&class.key, file, Some(&within), name, &mut edges));
        }
        for name in family.above(i) {
            let above = family.named(name).iter();
            let above: Vec<&str> = above.map(|i| family.classes[*i].1.key.as_str()).collect();
            taken.extend(edges.any_of(&above));
            if have_more.contains(&i) {
                inherited.entry(name).or_default().push(&class.key);
            }
        }
        edges.share(&takers, &taken);
        for test in &takers[1..] {
            edges.add(test, &class.key);
        }
        if is_test || have_more.contains(&i) {
            for method in &class.methods {
                edges.add(&class.key, method);
            }
        }
    }
    for (name, heirs) in &inherited {
        let above = family.named(*name).iter().map(|i| family.classes[*i].1);
        let taken = above.flat_map(|class| &class.likes);
        let taken: Vec<String> = taken.map(|(key, _)| format!("{key}::")).collect();
        edges.share(heirs, &taken);
    }

    for (file, module) in &files {
        for asks in &module.asks {
            for name in &asks.names {
                let within = asks.within.as_ref();
                let found = fixtures.named(&asks.key, file, within, name, &mut edges);
                found.iter().for_each(|one| edges.add(&asks.key, one));
            }
        }
        let always = fixtures.always.get(file).map_or(&[][..], Vec::as_slice);
        let always: Vec<String> = always.iter().map(|key| format!("{key}::")).collect();
        let of_conftest = file.strip_suffix(CONFTEST);
        let of_conftest = of_conftest.filter(|above| above.is_empty() || above.ends_with('/'));
        // One in a file without tests is a plugin's, and that is there for all of them.
        let is_plugin = !always.is_empty() && tests[file].is_empty();
        if let Some(directory) = of_conftest.or(is_plugin.then_some("")) {
            let below = tests.range::<str, _>((Bound::Included(directory), Bound::Unbounded));
            let below = below.take_while(|(file, _)| file.starts_with(directory));
            let below: Vec<&str> = below.flat_map(|(_, tests)| tests).copied().collect();
            edges.share(&below, &always);
            continue;
        }
        let mut taken = always;
        taken.extend(module.set_up.iter().map(|key| format!("{key}::")));
        for name in &module.all_ask {
            taken.extend(fixtures.named(file, file, None, name, &mut edges));
        }
        edges.share(&tests[file], &taken);
    }
    edges.all
}

impl AstIndex {
    pub(crate) fn parse_python_content(
        &self,
        file_path: &str,
        content: &str,
        nodes_count: &mut usize,
    ) {
        let clean = Self::strip_comments_and_strings(content, Self::extension_of(file_path));
        let structure: Vec<&str> = clean.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let text = Text::of(&structure, &raw, Strings::Python);
        if text.tokens.is_empty() {
            return;
        }
        let name = file_path.rsplit('/').next().unwrap_or(file_path);
        let tokens = 0..text.tokens.len();
        let keywords = tokens.filter(|i| {
            let starts =
                text.is_fresh(*i) || (text.is_word(i - 1, "async") && text.is_fresh(i - 1));
            starts && (text.is_word(*i, "def") || text.is_word(*i, "class"))
        });
        let mut reader = Reader {
            file: file_path,
            keywords: keywords.collect(),
            text,
            named: Vec::new(),
            blocks: Vec::new(),
            declared: Vec::new(),
            // What is in no function runs before every test.
            extents: vec![Extent {
                first: 0,
                last: raw.len(),
                owner: Owner::SetUp {
                    tests: format!("{file_path}::"),
                    symbol: None,
                },
            }],
            imports: Vec::new(),
            bound: HashMap::new(),
            means: HashMap::new(),
            variables: HashSet::new(),
            parameters: HashMap::new(),
            headers: HashSet::new(),
            module: Module {
                is_test: Self::is_test_path_or_file(name),
                ..Module::default()
            },
        };
        reader.find_named();
        reader.read();
        let (uses, mentions) = reader.uses();

        for (i, one) in reader.declared.iter().enumerate() {
            let symbol = reader.key(&one.name);
            let short = one.name.last().map_or("", String::as_str);
            for base in &one.bases {
                let base_name = base.rsplit('.').next().unwrap_or(base);
                for child in [symbol.as_str(), short] {
                    self.register_inheritance(child, base);
                    self.register_inheritance(child, base_name);
                }
            }
            // The last of those that one statement makes has them for all.
            let next = reader.declared.get(i + 1);
            let is_last = next.is_none_or(|next| (next.from, next.to) != (one.from, one.to));
            let from = mentions.partition_point(|(at, _)| *at < one.from);
            let to = mentions.partition_point(|(at, _)| *at < one.to && is_last);
            let used = mentions.get(from..to).unwrap_or_default().iter();
            let used: BTreeSet<usize> = used.map(|(_, i)| *i).collect();
            let used = used.iter().map(|i| reader.imports[*i].written.clone());
            self.index_node_at(
                &symbol,
                one.kind,
                &one.signature,
                &reader.text.body(one.from, one.to),
                used.collect(),
                Some((one.first, one.header)),
            );
            *nodes_count += 1;
        }
        self.record_extents(file_path, reader.extents);
        reader.module.names.mentions(uses);
        let mut modules = self.modules.write().unwrap();
        modules.insert(file_path.to_string(), reader.module);
    }
}
