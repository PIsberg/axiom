//! What runs without a call that names it, and for which tests.
//!
//! The graph goes from what is used to who mentions it. Four things run and are mentioned by
//! nobody: what a file does while it is loaded, what a framework was handed by a decorator, what
//! a container finds by its annotations, and what a runner is told by its configuration. Taking
//! them for code without a test left out the tests of every view of a Flask project, and that is
//! a wrong answer to what may be left out. The first pass for an agent, the blast radius, does
//! not ask here: whoever loads a file is often everybody.
//!
//! It is worked out from the texts when somebody asks and is not saved. Where a file cannot be
//! told apart from another one by what an import says, it is both.

mod apart;
mod modules;
mod processors;

use crate::AstIndex;
use crate::jvm_calls::JvmCalls;
use crate::search::Unparsed;
use crate::tokens::{Kind, Strings, Text};
pub(crate) use apart::Group;
use apart::Python;
use axiom_proto::AstNode;
pub(crate) use modules::Loaders;
use modules::{Modules, Packages, Reach, is_for_browsers};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// The languages whose files do something while they are loaded, and the JVM's, in which a
/// container looks for classes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Language {
    Python,
    Script,
    Go,
    Jvm,
}

impl Language {
    pub(crate) fn of(file: &str) -> Option<Self> {
        match AstIndex::extension_of(file) {
            "py" => Some(Self::Python),
            "go" => Some(Self::Go),
            ext if AstIndex::SCRIPT.contains(&ext) => Some(Self::Script),
            ext if AstIndex::JVM.contains(&ext) => Some(Self::Jvm),
            _ => None,
        }
    }
}

/// A name in a call, and whether it stands alone there or is asked of something.
type Name = (bool, String);

/// A name for something of a module that has another one there, or for whatever that gives
/// without a name.
struct Renamed {
    here: String,
    there: Option<String>,
    module: String,
}

/// By whom something is called.
#[derive(Default)]
struct Calls {
    /// By its name, or its key when that is known.
    named: HashMap<String, Vec<Unit>>,
    /// Anything in a file.
    whole: HashMap<Unit, Vec<Unit>>,
}

/// What a file says about itself.
#[derive(Default)]
struct Said {
    /// The modules it loads, as they are written there.
    loads: Vec<String>,
    /// The programs it names in a string.
    starts: Vec<String>,
    /// The names in the calls it makes while it is loaded.
    calls: BTreeSet<Name>,
    /// The names in those it makes when it is the program that was started.
    as_program: BTreeSet<Name>,
    /// The names it gives to what others declare.
    renamed: Vec<Renamed>,
    /// The functions that a decorator hands to an object, by their own names.
    handed: BTreeSet<String>,
    /// What a function runs, for those that only keep the rest.
    runs: Vec<(String, HashSet<String>)>,
    reach: Reach,
}

/// A file, a directory of Go, or everything that one import can mean.
pub(crate) type Unit = u32;

/// All tests in some language below a directory. The root is an empty one.
pub(crate) type Below = (String, Language);

/// A type that is found by the name of a service.
#[derive(Clone)]
pub(crate) struct Service {
    pub(crate) name: String,
    by: String,
    /// The files whose tests can find it, or nothing for all.
    pub(crate) only_in: Option<Arc<Vec<String>>>,
}

#[derive(Default)]
pub(crate) struct Loads {
    /// The path of each unit that is a file, and of a directory of Go with its slash.
    paths: Vec<String>,
    units: HashMap<String, Unit>,
    /// Who loads each unit, and who starts it as a program.
    loaders: Vec<Vec<Unit>>,
    starters: Vec<Vec<Unit>>,
    calls: Calls,
    as_program: Calls,
    handed: HashSet<String>,
    /// What a runner loads by itself, and for which tests.
    for_all: HashMap<Unit, Below>,
    /// The files with a type that a container can find, and the files that start one with the
    /// symbols that do.
    managed: HashSet<String>,
    containers: Vec<(String, BTreeSet<String>)>,
    /// The services that a type provides, by its key.
    provides: HashMap<String, Vec<Service>>,
    /// The symbols that an annotation processor is for, by the key of its type.
    processors: HashMap<String, Vec<String>>,
    modules: Modules,
    python: Python,
    /// Who runs the methods of Java.
    pub(crate) jvm_calls: JvmCalls,
    /// The files without a parser that this was read from. A change to one of them is none of
    /// the graph, so nothing else would say that this is out of date.
    outside: Vec<Unparsed>,
}

/// What was found to run for some symbol.
#[derive(Default)]
pub(crate) struct Found {
    /// The files whose tests run it.
    pub(crate) files: Vec<String>,
    pub(crate) below: Vec<Below>,
    /// The files of which everything leads on to it.
    pub(crate) whole: Vec<String>,
    /// The symbols that do.
    pub(crate) symbols: Vec<String>,
    /// The services that it is found by.
    pub(crate) services: Vec<Service>,
}

/// What one walk was told already.
#[derive(Default)]
pub(crate) struct Met {
    units: HashSet<Unit>,
    containers: bool,
    processors: HashSet<String>,
}

/// What nobody declares in a file and everybody has.
const PYTHON_HAS: [&str; 40] = [
    "abs",
    "all",
    "any",
    "bool",
    "bytes",
    "callable",
    "dict",
    "dir",
    "enumerate",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "id",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "min",
    "next",
    "object",
    "open",
    "print",
    "range",
    "repr",
    "set",
    "setattr",
    "sorted",
    "str",
    "sum",
    "tuple",
    "zip",
];
const SCRIPT_HAS: [&str; 30] = [
    "Array",
    "Boolean",
    "Buffer",
    "Date",
    "Error",
    "JSON",
    "Map",
    "Math",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "Reflect",
    "RegExp",
    "Set",
    "String",
    "Symbol",
    "URL",
    "WeakMap",
    "clearTimeout",
    "console",
    "document",
    "exports",
    "import",
    "module",
    "process",
    "require",
    "setInterval",
    "setTimeout",
    "window",
];

/// What starts a container in a test, as a part of the name of an annotation or a class.
const STARTS_A_CONTAINER: [&str; 24] = [
    "SpringBootTest",
    "WebMvcTest",
    "WebFluxTest",
    "DataJpaTest",
    "DataJdbcTest",
    "DataMongoTest",
    "DataRedisTest",
    "JdbcTest",
    "JooqTest",
    "JsonTest",
    "RestClientTest",
    "SpringExtension",
    "SpringRunner",
    "SpringJUnit",
    "ContextConfiguration",
    "ApplicationContext",
    "QuarkusTest",
    "QuarkusIntegrationTest",
    "MicronautTest",
    "HelidonTest",
    "Arquillian",
    "Weld",
    "CdiRunner",
    "DropwizardExtensionsSupport",
];

/// What the compiler reads, and no container.
const OF_THE_LANGUAGE: [&str; 11] = [
    "Deprecated",
    "Documented",
    "FunctionalInterface",
    "Inherited",
    "JvmInline",
    "Repeatable",
    "Retention",
    "SafeVarargs",
    "Suppress",
    "SuppressWarnings",
    "Target",
];

/// What makes a bean of a class even when there are tests in it.
const MAKES_A_BEAN: [&str; 14] = [
    "ApplicationScoped",
    "Component",
    "Configuration",
    "Controller",
    "ControllerAdvice",
    "Named",
    "Repository",
    "RestController",
    "RestControllerAdvice",
    "Service",
    "Singleton",
    "SpringBootApplication",
    "SpringBootConfiguration",
    "TestConfiguration",
];

/// Where a runner's configuration names what it loads before the tests.
const SET_UP_KEYS: [&str; 9] = [
    "setupFiles",
    "setupFilesAfterEnv",
    "globalSetup",
    "globalTeardown",
    "testEnvironment",
    "supportFile",
    "setupTestFrameworkScriptFile",
    "require",
    "reporters",
];

/// More than these can be meant by an import, and then they are kept once for all who write it.
const FEW: usize = 8;

/// The files of a tree by what an import can call them.
pub(crate) struct Files<'a> {
    paths: &'a [String],
    /// Whether the types are checked when a file is loaded, and not only taken out.
    checks_types: bool,
    /// The directories at the top.
    tops: HashSet<&'a str>,
    units: HashMap<&'a str, Unit>,
    /// By the last part of the path of a module, that path and the file.
    python: HashMap<&'a str, Vec<(&'a str, Unit)>>,
    script: HashMap<&'a str, Vec<(&'a str, Unit)>>,
}

fn directory(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) fn is_below(file: &str, directory: &str) -> bool {
    directory.is_empty()
        || file
            .strip_prefix(directory)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `path` from `directory`, or nothing when it leads out of the tree.
fn joined(directory: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

impl<'a> Files<'a> {
    pub(crate) fn path(&self, unit: Unit) -> &'a str {
        &self.paths[unit as usize]
    }

    /// The files of Python that are the module at this path.
    pub(crate) fn python_at(&self, path: &str) -> Vec<Unit> {
        self.imported(Self::exactly(self.python.get(last(path)), path))
    }

    /// The files that an import of `a.b` or `..b` in a Python file gets.
    pub(crate) fn python_import(&self, module: &str, from: &str) -> Vec<Unit> {
        self.imported(self.python(module, from))
    }

    /// Those without the ones that no import gets: `a.py` beside a package `a`.
    fn imported(&self, mut units: Vec<Unit>) -> Vec<Unit> {
        let packages = units.iter().filter_map(|unit| {
            let path = self.path(*unit).strip_suffix("/__init__.py")?;
            Some(format!("{path}.py"))
        });
        let hidden: Vec<String> = packages.collect();
        units.retain(|unit| !hidden.iter().any(|path| path == self.path(*unit)));
        units
    }

    pub(crate) fn of(paths: &'a [String]) -> Self {
        let mut found = Self {
            paths,
            checks_types: false,
            tops: paths
                .iter()
                .filter_map(|path| Some(path.split_once('/')?.0))
                .collect(),
            units: HashMap::new(),
            python: HashMap::new(),
            script: HashMap::new(),
        };
        for (unit, path) in paths.iter().enumerate() {
            let unit = unit as Unit;
            found.units.insert(path, unit);
            let (stem, _) = path.rsplit_once('.').unwrap_or((path, ""));
            match Language::of(path) {
                Some(Language::Python) => {
                    let module = stem.strip_suffix("__init__").unwrap_or(stem);
                    let module = module.trim_end_matches('/');
                    let all = found.python.entry(last(module)).or_default();
                    all.push((module, unit));
                }
                Some(Language::Script) => {
                    let index = stem.strip_suffix("/index");
                    // A package of a workspace is imported by the name of its directory.
                    let package = index.and_then(|path| path.strip_suffix("/src"));
                    for path in [Some(stem), index, package].into_iter().flatten() {
                        let all = found.script.entry(last(path)).or_default();
                        all.push((path, unit));
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// Those of the files with this last name that end in `path`, and only the ones near
    /// `from` when there are any.
    fn ending(all: Option<&Vec<(&'a str, Unit)>>, path: &str, from: &str) -> Vec<Unit> {
        let ends = |known: &str| {
            let before = known.strip_suffix(path)?;
            (before.is_empty() || before.ends_with('/')).then(|| before.trim_end_matches('/').len())
        };
        let mut near = Vec::new();
        let mut far = Vec::new();
        for (known, unit) in all.into_iter().flatten() {
            let Some(length) = ends(known) else {
                continue;
            };
            let before = &known[..length];
            let around = ["src", "lib", "python"].iter().find_map(|name| {
                let rest = before.strip_suffix(name)?;
                (rest.is_empty() || rest.ends_with('/')).then(|| rest.trim_end_matches('/'))
            });
            let is_near = [Some(before), around]
                .into_iter()
                .flatten()
                .any(|directory| is_below(from, directory));
            match is_near {
                true => near.push(*unit),
                false => far.push(*unit),
            }
        }
        match near.is_empty() {
            true => far,
            false => near,
        }
    }

    fn exactly(all: Option<&Vec<(&'a str, Unit)>>, path: &str) -> Vec<Unit> {
        let all = all.into_iter().flatten();
        all.filter(|(known, _)| *known == path)
            .map(|(_, unit)| *unit)
            .collect()
    }

    /// The files that `a.b` or `..b` means in a Python file.
    pub(crate) fn python(&self, module: &str, from: &str) -> Vec<Unit> {
        let name = module.trim_start_matches('.');
        let up = module.len() - name.len();
        let path = name.replace('.', "/");
        if up == 0 {
            return Self::ending(self.python.get(last(&path)), &path, from);
        }
        let up = "../".repeat(up - 1) + &path;
        let Some(path) = joined(directory(from), &up) else {
            return Vec::new();
        };
        Self::exactly(self.python.get(last(&path)), &path)
    }

    /// The files that a module of JavaScript or TypeScript means by a string.
    fn script(&self, module: &str, from: &str) -> Vec<Unit> {
        let module = module.split(['?', '!']).next().unwrap_or(module);
        let without = |path: &str| {
            let (stem, ext) = path.rsplit_once('.')?;
            AstIndex::SCRIPT.contains(&ext).then(|| stem.to_string())
        };
        let find = |path: &str, is_exact: bool| {
            let look = |path: &str| match is_exact {
                true => Self::exactly(self.script.get(last(path)), path),
                false => Self::ending(self.script.get(last(path)), path, from),
            };
            let found = look(path);
            match without(path).filter(|_| found.is_empty()) {
                Some(stem) => look(&stem),
                None => found,
            }
        };
        if module.starts_with('.') {
            let path = joined(directory(from), module);
            return path.map_or(Vec::new(), |path| find(&path, true));
        }
        // An alias stands for some directory, and a scope is no directory.
        let is_alias = module.starts_with(['@', '~', '#', '$']);
        let inside = module.split_once('/').map(|(_, rest)| rest);
        let whole = || find(module.trim_end_matches('/'), false);
        match inside.filter(|_| is_alias) {
            Some(rest) => find(rest, false),
            None => whole(),
        }
    }
}

/// What the tokens that are read are in.
#[derive(Clone, Copy, PartialEq)]
enum Bracket {
    Call,
    Class,
    Other,
}

/// Where the first name of `a.b(c).d` comes from, for each token.
#[derive(Clone, Copy, PartialEq)]
enum Root {
    At(usize),
    /// A string, whose methods are the language's own.
    Text,
    Unknown,
}

struct Reader<'a> {
    text: &'a Text,
    file: &'a str,
    files: &'a Files<'a>,
    roots: Vec<Root>,
    /// The names in this file that stand for something from outside of the tree.
    outside: HashSet<String>,
    /// Those that stand for something in it, which can be a second meaning.
    ours: HashSet<String>,
    /// Those that stand for a module, whose functions decorate and take nothing over.
    modules: HashSet<String>,
    /// The functions here that call nothing of what they are given.
    keepers: HashSet<String>,
    said: Said,
}

const CONTROL: [&str; 22] = [
    "if", "for", "while", "switch", "catch", "with", "return", "typeof", "await", "yield", "in",
    "of", "not", "and", "or", "is", "elif", "assert", "del", "raise", "except", "lambda",
];

impl<'a> Reader<'a> {
    fn new(text: &'a Text, file: &'a str, files: &'a Files<'a>, has: &[&str]) -> Self {
        let mut opens: Vec<Option<usize>> = vec![None; text.tokens.len()];
        let mut roots: Vec<Root> = Vec::with_capacity(text.tokens.len());
        for i in 0..text.tokens.len() {
            if let Some(close) = text.closes[i] {
                opens[close] = Some(i);
            }
            let is_part = i > 1 && text.is(i - 1, '.');
            let root = match text.kind(i.wrapping_sub(2)).filter(|_| is_part) {
                None => Root::At(i),
                Some(Kind::Word) => roots[i - 2],
                Some(Kind::Literal) => Root::Text,
                Some(Kind::Mark(')' | ']')) => match opens[i - 2] {
                    Some(open) if open > 0 && text.kind(open - 1) == Some(Kind::Word) => {
                        roots[open - 1]
                    }
                    _ => Root::Unknown,
                },
                _ => Root::Unknown,
            };
            roots.push(root);
        }
        Self {
            text,
            file,
            files,
            roots,
            outside: has.iter().map(|name| name.to_string()).collect(),
            ours: HashSet::new(),
            modules: HashSet::new(),
            keepers: HashSet::new(),
            said: Said::default(),
        }
    }

    /// Whether what a name is asked of can be of this tree.
    fn is_ours(&self, i: usize) -> bool {
        match self.roots[i] {
            Root::At(root) => self
                .text
                .word(root)
                .is_none_or(|word| !self.outside.contains(&word) || self.ours.contains(&word)),
            Root::Text => false,
            Root::Unknown => true,
        }
    }

    /// Whether the bracket at `i` holds what is given to a call.
    fn is_call(&self, i: usize) -> bool {
        self.text.is(i, '(')
            && i > 0
            && match self.text.kind(i - 1) {
                Some(Kind::Word) => {
                    let word = self.text.word(i - 1).unwrap_or_default();
                    !CONTROL.contains(&word.as_str())
                }
                Some(Kind::Mark(')' | ']' | '>')) => true,
                _ => false,
            }
    }

    fn name(&self, i: usize) -> Option<Name> {
        Some((self.roots[i] == Root::At(i), self.text.name(i)?))
    }

    fn literal(&self, i: usize) -> Option<String> {
        let token = self.text.tokens.get(i)?;
        // The path of no module is that long.
        if token.kind != Kind::Literal || token.end - token.start > 400 {
            return None;
        }
        let text: String = self.text.raw[token.start..token.end].iter().collect();
        let text = text.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        Some(text.trim_matches(['"', '\'', '`']).to_string())
    }

    /// The names in the calls from token `from` up to `to`.
    fn names(&self, from: usize, to: usize) -> Vec<Name> {
        let mut names = Vec::new();
        // Where each call ends, and whether it only keeps what it is given.
        let mut calls: Vec<(usize, bool)> = Vec::new();
        let mut can_run = 0;
        for at in from..to {
            while let Some((_, keeps)) = calls.pop_if(|(close, _)| at > *close) {
                can_run -= usize::from(!keeps);
            }
            if self.is_call(at) {
                if let Some(close) = self.text.closes[at] {
                    let keeps = self.keeps(at - 1);
                    calls.push((close, keeps));
                    can_run += usize::from(!keeps);
                }
                continue;
            }
            let is_named = self.text.is(at + 1, '=') && !self.text.is(at + 2, '=');
            let is_used = self.text.is(at + 1, '(') || can_run > 0;
            if is_used
                && !is_named
                && self.is_ours(at)
                && let Some(name) = self.name(at)
            {
                names.push(name);
            }
        }
        names
    }
}

/// Reading a Python file: what is in no function runs when it is loaded.
impl Reader<'_> {
    /// The first token of the next line that is in no bracket.
    fn next_line(&self, i: usize) -> usize {
        let mut at = i;
        loop {
            at = self.text.past(at).unwrap_or(at + 1).max(at + 1);
            if at >= self.text.tokens.len() || self.text.is_fresh(at) {
                return at;
            }
        }
    }

    fn column(&self, i: usize) -> usize {
        let before = &self.text.code[..self.text.tokens[i].start];
        let spaces = before.iter().rev().take_while(|c| **c != '\n');
        spaces.count()
    }

    fn dotted(&self, i: usize, to: usize) -> (String, usize) {
        let mut at = i;
        let mut name = String::new();
        while at < to && name.len() <= AstIndex::LONGEST_NAME {
            let is_next = name.is_empty() || name.ends_with('.');
            match self
                .text
                .word(at)
                .filter(|word| is_next && word != "import")
            {
                Some(word) => name.push_str(&word),
                None if self.text.is(at, '.') => name.push('.'),
                None => break,
            }
            at += 1;
        }
        (name, at)
    }

    /// Reads `import a.b as c, d` or `from .a import (b, c as d)`.
    fn python_import(&mut self, from: usize, to: usize) {
        let (is_from, mut at) = (self.text.is_word(from, "from"), from + 1);
        let mut base = String::new();
        if is_from {
            (base, at) = self.dotted(at, to);
            self.said.loads.push(base.clone());
            at += 1;
        }
        let of_base = is_from && !self.files.python(&base, self.file).is_empty();
        while at < to {
            let (name, after) = self.dotted(at, to);
            if name.is_empty() {
                at = after + 1;
                continue;
            }
            let renamed = self
                .text
                .is_word(after, "as")
                .then(|| self.text.name(after + 1));
            at = if renamed.is_some() { after + 2 } else { after };
            let module = match (is_from, base.ends_with('.')) {
                (false, _) => name.clone(),
                (true, true) => format!("{base}{name}"),
                (true, false) => format!("{base}.{name}"),
            };
            let is_module = !self.files.python(&module, self.file).is_empty();
            let first = name.split('.').next().unwrap_or("").to_string();
            let bound = renamed.flatten().unwrap_or(first);
            if is_module {
                self.modules.insert(bound);
            } else if !of_base {
                self.outside.insert(bound);
            } else {
                self.ours.insert(bound.clone());
                if bound != name {
                    self.said.renamed.push(Renamed {
                        here: bound,
                        there: Some(name),
                        module: base.clone(),
                    });
                }
            }
            if is_module || !is_from {
                self.said.loads.push(module);
            }
        }
    }

    fn python(mut self) -> Said {
        let all = self.text.tokens.len();
        // What an import binds is asked for above it as well, by a function.
        let (mut functions, mut declared) = (Vec::new(), HashSet::new());
        let mut at = 0;
        while at < all {
            let next = self.next_line(at);
            if self.text.is_word(at, "import") || self.text.is_word(at, "from") {
                self.python_import(at, next);
            }
            let def = at + usize::from(self.text.is_word(at, "async"));
            let is_def = self.text.is_word(def, "def");
            if self.column(at) == 0 && (is_def || self.text.is_word(at, "class")) {
                declared.extend(self.text.name(def + 1));
            }
            if is_def && self.column(at) == 0 {
                functions.push(def + 1);
                let keeper = self.keeper(def + 1);
                self.keepers.extend(keeper);
            }
            at = next;
        }
        for at in functions {
            let runs = self.text.name(at).zip(self.runs(at, &declared));
            self.said.runs.extend(runs);
        }
        self.python_strings();
        self.said.reach.is_open = AstIndex::is_for_tests(self.file) && self.loads_unknown();

        let mut at = 0;
        let mut is_handed = false;
        // Where the block of `if __name__ == "__main__"` started.
        let mut program: Option<usize> = None;
        while at < all {
            let next = self.next_line(at);
            let word = self.text.word(at).unwrap_or_default();
            if program.is_some_and(|column| self.column(at) <= column) {
                program = None;
            }
            match word.as_str() {
                "import" | "from" | "class" => {}
                "def" | "async" if word == "def" || self.text.is_word(at + 1, "def") => {
                    let name = at + 1 + usize::from(word == "async");
                    let name = self.text.name(name);
                    let column = self.column(at);
                    // That of a module is asked by Python and by tools that look at it.
                    if column == 0 && name.as_deref() == Some("__getattr__") {
                        self.said.calls.insert((true, "__getattr__".to_string()));
                    }
                    self.said.handed.extend(name.filter(|_| is_handed));
                    at = next;
                    while at < all && self.column(at) > column {
                        at = self.next_line(at);
                    }
                    is_handed = false;
                    continue;
                }
                "if" if self.text.is_word(at + 1, "__name__") => {
                    program = Some(self.column(at));
                    let names = self.names(at + 2, next);
                    self.said.as_program.extend(names);
                }
                "" if self.text.is(at, '@') => {
                    let (name, after) = self.dotted(at + 1, next);
                    is_handed |= self.takes_over(at + 1, &name);
                    let words = (at + 1..after).filter(|i| self.is_ours(*i));
                    let words: Vec<Name> = words.filter_map(|i| self.name(i)).collect();
                    self.said.calls.extend(words);
                    let names = self.names(after, next);
                    self.said.calls.extend(names);
                    at = next;
                    continue;
                }
                _ => {
                    let names = self.names(at, next);
                    match program {
                        Some(_) => self.said.as_program.extend(names),
                        None => self.said.calls.extend(names),
                    }
                }
            }
            is_handed = false;
            at = next;
        }
        self.said
    }

    /// Whether what is called at `i` only keeps the functions that it is given: `partial` and what
    /// else of the language does, or a wrapper that is written here.
    fn keeps(&self, i: usize) -> bool {
        const KEEPS: [&str; 7] = [
            "cached_property",
            "classmethod",
            "lru_cache",
            "partial",
            "partialmethod",
            "property",
            "staticmethod",
        ];
        let name = self.text.word(i).unwrap_or_default();
        // `globals().update(names)`, and no other object's method of that name.
        let is_table = matches!(name.as_str(), "get" | "setdefault" | "update")
            && matches!(self.roots[i], Root::At(root) if self.text.is_word(root, "globals"));
        self.keepers.contains(&name) && self.roots[i] == Root::At(i)
            || is_table
            || KEEPS.contains(&name.as_str()) && !self.is_ours(i)
    }

    /// The function at the top of the file that starts at `at` with its name, when it calls
    /// nothing that it is given: what has a parameter in it is in a function in that one, or
    /// gives it back. `chat = _wrap(llm.chat)` ran `chat` for whoever loaded the package.
    fn keeper(&self, at: usize) -> Option<String> {
        let text = self.text;
        let name = text.name(at)?;
        let close = text.past(at + 1).filter(|_| text.is(at + 1, '('))? - 1;
        // Those of the functions in it as well: one that is called there can call the other.
        let mut given: HashSet<String> = (at + 2..close).filter_map(|i| text.name(i)).collect();
        let mut line = self.next_line(at);
        let column = |i: usize| self.column(i);
        // What stands behind the header, on its line, is not looked at.
        let start = (0..at).rev().find(|i| text.is_fresh(*i))?;
        let within = (line < text.tokens.len()).then(|| column(line))?;
        if within <= column(start) {
            return None;
        }
        while line < text.tokens.len() && column(line) >= within {
            let next = self.next_line(line);
            let def = line + usize::from(text.is_word(line, "async"));
            if text.is_word(def, "def") {
                given.extend(text.name(def + 1));
                line = next;
                while line < text.tokens.len() && column(line) > within {
                    line = self.next_line(line);
                }
                continue;
            }
            let mut words = line..next;
            let is_kept = text.is_word(line, "return")
                && (next == line + 2 || text.is_word(line + 1, "lambda"))
                || text.is(line, '@') && words.clone().any(|i| text.is_word(i, "wraps"));
            let has_any = words.any(|i| text.word(i).is_some_and(|word| given.contains(&word)));
            if has_any && !is_kept {
                return None;
            }
            line = next;
        }
        Some(name)
    }

    /// Whether a decorator is a method of an object, as `@app.route` is, and not a function
    /// of a module or a part of a property.
    fn takes_over(&self, at: usize, name: &str) -> bool {
        let Some((first, rest)) = name.split_once('.') else {
            return false;
        };
        self.is_ours(at)
            && (self.ours.contains(first) || !self.modules.contains(first))
            && !matches!(rest, "setter" | "getter" | "deleter")
    }

    /// The modules and the programs that are named in strings.
    fn python_strings(&mut self) {
        let mut at = 0;
        while at < self.text.tokens.len() {
            let next = self.next_line(at);
            let word = self.text.word(at).unwrap_or_default();
            let is_apps = word.ends_with("APPS");
            let is_plugins = word == "pytest_plugins";
            for i in at..next {
                let Some(text) = self.literal(i) else {
                    continue;
                };
                if self.is_loaded(i) {
                    self.said.loads.push(text.clone());
                    self.said.loads.push(format!("{text}.__main__"));
                    continue;
                }
                if let Some(path) = text.strip_suffix(".py") {
                    let path = path
                        .trim_start_matches(['.', '/'])
                        .replace(['/', '\\'], ".");
                    self.said.starts.push(path);
                    continue;
                }
                let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '.' || c == ':';
                if text.is_empty() || !text.chars().all(is_name) || text.starts_with('.') {
                    continue;
                }
                let is_module = i > 1 && self.literal(i - 2).is_some_and(|text| text == "-m");
                if is_module {
                    self.said.starts.push(text.clone());
                    self.said.starts.push(format!("{text}.__main__"));
                }
                if is_apps {
                    let parts = ["apps", "models", "admin"].map(|part| format!("{text}.{part}"));
                    self.said.loads.extend(parts);
                }
                if is_plugins || is_apps {
                    self.said.loads.push(text.clone());
                }
                // `shop.apps.ShopConfig`, and `shop.main:app`.
                let mut name = text.replace(':', ".");
                for _ in 0..3 {
                    if !name.contains('.') && name.len() == text.len() {
                        break;
                    }
                    if !self.files.python(&name, self.file).is_empty() {
                        self.said.loads.push(name);
                        break;
                    }
                    match name.rfind('.') {
                        Some(end) => name.truncate(end),
                        None => break,
                    }
                }
            }
            at = next;
        }
    }
}

/// Reading a file of JavaScript or TypeScript.
impl Reader<'_> {
    fn script_imports(&mut self) {
        let text = self.text;
        for i in 0..text.tokens.len() {
            let Some(module) = self.literal(i) else {
                continue;
            };
            let word = |back: usize| i.checked_sub(back).and_then(|i| text.word(i));
            let by_word = word(1).filter(|word| matches!(word.as_str(), "from" | "import"));
            let is_given = i > 0 && text.is(i - 1, '(');
            let by_call = word(2).filter(|word| {
                let loads = [
                    "require",
                    "import",
                    "mock",
                    "doMock",
                    "resolve",
                    "importActual",
                ];
                is_given && loads.contains(&word.as_str())
            });
            let is_import = by_word.is_some() || by_call.is_some();
            // An alias or an entry point there is loaded by nobody yet.
            if !is_import && is_script_config(self.file) {
                continue;
            }
            // `split('.')` names no module, though a directory can be one.
            let is_path = || module.starts_with('.') && module.contains(|c| c != '.' && c != '/');
            if module.contains("${") || !(is_import || is_path()) {
                continue;
            }
            let is_here = !self.files.script(&module, self.file).is_empty();
            let is_alias = module.starts_with(['.', '~', '#', '$']) || module.starts_with("@/");
            if is_import && (is_here || !is_alias) {
                for (here, there) in self.bound(i) {
                    if !is_here {
                        self.outside.insert(here);
                    } else if there.as_ref() != Some(&here) {
                        self.said.renamed.push(Renamed {
                            here,
                            there,
                            module: module.clone(),
                        });
                    }
                }
            }
            // An import of types is gone when it runs.
            if is_here && !(by_word.is_some() && self.is_type(i)) {
                if !is_import {
                    self.said.starts.push(module.clone());
                }
                self.said.loads.push(module);
            }
        }
    }

    /// The names that an import of the module at `i` gives, each with the one it has there.
    fn bound(&self, i: usize) -> Vec<(String, Option<String>)> {
        let text = self.text;
        let starts = |at: &usize| {
            let words = ["import", "export", "const", "let", "var"];
            words.iter().any(|word| text.is_word(*at, word))
        };
        // They end at the string before, so that nothing is read twice.
        let mut before = (0..i)
            .rev()
            .take_while(|at| !text.is(*at, ';') && text.kind(*at) != Some(Kind::Literal));
        match before.find(starts) {
            Some(start) => self.given(start + 1, i),
            None => Vec::new(),
        }
    }

    /// The names in `x, { a, b as c, d: e }`.
    fn given(&self, from: usize, to: usize) -> Vec<(String, Option<String>)> {
        let mut found: Vec<(String, Option<String>)> = Vec::new();
        let mut is_inside = false;
        for at in from..to {
            is_inside = (is_inside || self.text.is(at, '{')) && !self.text.is(at, '}');
            let Some(word) = self.text.word(at) else {
                continue;
            };
            let is_new = self.text.is_word(at - 1, "as") || self.text.is(at - 1, ':');
            match word.as_str() {
                "as" | "from" | "require" | "await" | "type" | "import" => {}
                _ if is_inside && is_new => {
                    if let Some(last) = found.last_mut() {
                        last.0 = word;
                    }
                }
                "default" => found.push((word, None)),
                _ => found.push((word.clone(), is_inside.then_some(word))),
            }
        }
        found
    }

    /// The bracket that opens the body of the function whose parameters end before `i`.
    fn body(&self, i: usize) -> Option<usize> {
        let mut at = i;
        for _ in 0..200 {
            match self.text.kind(at)? {
                Kind::Mark('{') => return Some(at),
                Kind::Mark(';' | ')' | '}' | ']' | ',') => return None,
                _ => at = self.text.past(at).unwrap_or(at + 1),
            }
        }
        None
    }

    /// The token after the function that starts at `i` with its name or its parameters.
    fn past_function(&self, i: usize) -> Option<usize> {
        let mut at = i;
        while !self.text.is(at, '(') {
            if at > i + 3 && !self.text.is(at, '<') {
                return None;
            }
            at = match self.text.is(at, '<') {
                true => self.text.past_angle(at)?,
                false => at + 1,
            };
            self.text.kind(at)?;
        }
        let past = self.text.past(self.body(self.text.past(at)?)?)?;
        // One that is called where it stands runs.
        (!self.text.is(past, '(')).then_some(past)
    }

    fn script(mut self) -> Said {
        self.script_imports();
        let text = self.text;
        for at in 0..text.tokens.len() {
            // `export { start as run }`, with or without a module behind it.
            if text.is_word(at, "export")
                && let Some(past) = text.past(at + 1).filter(|_| text.is(at + 1, '{'))
                && !text.is_word(past, "from")
            {
                let given = self.given(at + 1, past).into_iter();
                let module = format!("./{}", last(self.file));
                self.said.renamed.extend(
                    given
                        .filter(|(here, there)| there.as_ref() != Some(here))
                        .map(|(here, there)| Renamed {
                            here,
                            there,
                            module: module.clone(),
                        }),
                );
            }
        }
        let mut open: Vec<(usize, Bracket)> = Vec::new();
        // How many of those are calls.
        let mut calls = 0;
        let mut at = 0;
        // The body of `if (require.main === module)`.
        let mut program = 0;
        while at < text.tokens.len() {
            while let Some((_, bracket)) = open.pop_if(|(close, _)| at > *close) {
                calls -= usize::from(bracket == Bracket::Call);
            }
            // What a call is given runs now or later, and nobody can tell.
            let is_given = calls > 0;
            let word = text.word(at).unwrap_or_default();
            let is_member = at > 0 && text.is(at - 1, '.');
            let next = match text.kind(at) {
                Some(Kind::Arrow) if !is_given => match text.is(at + 1, '{') {
                    true => text.past(at + 1),
                    false => Some(text.past_expression(at + 1, true)),
                },
                _ if is_member => None,
                Some(Kind::Word) => match word.as_str() {
                    "function" if !is_given => self.past_function(at + 1),
                    "class" => self.body(at + 1).map(|body| {
                        open.extend(text.closes[body].map(|close| (close, Bracket::Class)));
                        body + 1
                    }),
                    "interface" if text.name(at + 1).is_some() => {
                        self.body(at + 1).and_then(|body| text.past(body))
                    }
                    "type" if text.name(at + 1).is_some() && text.starts_statement(at) => {
                        Some(text.past_expression(at + 1, false))
                    }
                    "if" if text.is(at + 1, '(') => {
                        let past = text.past(at + 1).unwrap_or(at + 1);
                        let mut words = (at + 2..past.min(at + 8)).filter_map(|i| text.word(i));
                        if words.any(|word| word == "require") && text.is(past, '{') {
                            program = text.past(past).unwrap_or(0);
                        }
                        None
                    }
                    word if !is_given && text.is(at + 1, '(') && !CONTROL.contains(&word) => {
                        let past = text.past(at + 1).unwrap_or(at + 1);
                        let is_in_class = open.last().is_some_and(|(_, b)| *b == Bracket::Class);
                        // A method, with what it gives in between or without a body.
                        if text.is(past, '{') && !text.is_fresh(past) {
                            text.past(past)
                        } else if is_in_class {
                            let body = self.body(past).and_then(|body| text.past(body));
                            body.or(Some(past))
                        } else {
                            None
                        }
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(next) = next.filter(|next| *next > at) {
                at = next;
                continue;
            }
            if let Some(close) = text.closes[at] {
                let past = close + 1;
                let is_run = self.is_call(at) || (text.is(at, '(') && text.is(past, '('));
                let kind = if is_run {
                    Bracket::Call
                } else {
                    Bracket::Other
                };
                calls += usize::from(kind == Bracket::Call);
                open.push((close, kind));
            } else if (is_given || text.is(at + 1, '(') || (at > 0 && text.is(at - 1, '@')))
                && self.is_ours(at)
                && let Some(name) = self.name(at)
            {
                match at < program {
                    true => self.said.as_program.insert(name),
                    false => self.said.calls.insert(name),
                };
            }
            at += 1;
        }
        self.said
    }
}

/// The packages that a Go file imports.
fn go_imports(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut is_open = false;
    for line in text.lines() {
        let line = line.trim();
        let rest = line.strip_prefix("import").map(str::trim_start);
        if let Some(rest) = rest {
            is_open = rest.starts_with('(');
        } else if !is_open {
            if ["func ", "type ", "var ", "const "]
                .iter()
                .any(|word| line.starts_with(word))
            {
                break;
            }
            continue;
        }
        let mut parts = line.split('"');
        if let (Some(_), Some(path)) = (parts.next(), parts.next()) {
            found.push(path.to_string());
        }
        is_open &= !line.starts_with(')');
    }
    found
}

/// The types of a file of the JVM that have an annotation which somebody could look for,
/// each with whether that makes a bean of it for certain.
fn annotated(text: &Text) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    // Whether there is one before this token, and whether it makes a bean.
    let mut before: Option<bool> = None;
    let mut at = 0;
    while at < text.tokens.len() {
        if text.is(at, '@') && !text.is_word(at + 1, "interface") {
            at += 1;
            while text.is(at + 1, '.') {
                at += 2;
            }
            let name = text.word(at).unwrap_or_default();
            if !OF_THE_LANGUAGE.contains(&name.as_str()) {
                let is_bean = MAKES_A_BEAN.contains(&name.as_str());
                before = Some(before.unwrap_or(false) || is_bean);
            }
            at += 1;
            if text.is(at, '(') {
                at = text.past(at).unwrap_or(at + 1);
            }
            continue;
        }
        let word = text.word(at).unwrap_or_default();
        let is_type = ["class", "interface", "record", "enum", "object"].contains(&&*word);
        // `enum class` is one of Kotlin's.
        if is_type && !text.is_word(at + 1, "class") {
            let name = text.name(at + 1).unwrap_or_default();
            found.extend(before.take().map(|is_bean| (name, is_bean)));
        }
        if matches!(text.kind(at), Some(Kind::Mark(';' | '{' | '}' | '=' | '('))) {
            before = None;
        }
        at += 1;
    }
    found
}

/// What a `module-info.java` provides, each service with one type.
fn provided(text: &Text) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let dotted = |from: usize| {
        let mut name = String::new();
        let mut at = from;
        while let Some(word) = text.word(at) {
            name.push_str(&word);
            at += 1;
            if !text.is(at, '.') {
                break;
            }
            name.push('.');
            at += 1;
        }
        (name, at)
    };
    for i in 0..text.tokens.len() {
        if !text.is_word(i, "provides") {
            continue;
        }
        let (service, mut at) = dotted(i + 1);
        while text.is_word(at, "with") || text.is(at, ',') {
            let (by, after) = dotted(at + 1);
            found.push((service.clone(), by));
            at = after.max(at + 1);
        }
    }
    found
}

fn text_of(file: &str, content: &str, strings: Strings) -> Text {
    let clean = AstIndex::strip_comments_and_strings(content, AstIndex::extension_of(file));
    let structure: Vec<&str> = clean.lines().collect();
    let raw: Vec<&str> = content.lines().collect();
    Text::of(&structure, &raw, strings)
}

/// The strings behind the keys of a configuration that name what is loaded for the tests.
fn set_up_files(config: &str) -> Vec<String> {
    let mut found = Vec::new();
    for key in SET_UP_KEYS {
        for (at, _) in config.match_indices(key) {
            // One that goes on for longer names no files.
            let rest = &config[at + key.len()..];
            let rest = &rest[..rest.floor_char_boundary(4_000)];
            let rest = rest.trim_start_matches(['"', '\'', ' ', '\t']);
            let Some(value) = rest.strip_prefix(':').map(str::trim_start) else {
                continue;
            };
            let end = match value.starts_with('[') {
                true => value.find(']'),
                false => value.find([',', '\n']),
            };
            let value = &value[..end.unwrap_or(value.len())];
            let quoted = value.split(['"', '\'', '`']).skip(1).step_by(2);
            let quoted = quoted.map(|path| path.trim_start_matches("<rootDir>/"));
            found.extend(quoted.map(|path| match path.starts_with('.') {
                true => path.to_string(),
                false => format!("./{path}"),
            }));
        }
    }
    found
}

/// The modules that the configuration of pytest names.
fn plugins(config: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut is_entry = false;
    for line in config.lines() {
        if line.trim_start().starts_with('[') {
            is_entry = line.contains("pytest11");
        }
        let is_named = ["DJANGO_SETTINGS_MODULE", "pytest_plugins", "-p "]
            .iter()
            .any(|mark| line.contains(mark));
        if is_named || is_entry || line.trim_start().starts_with("pytest11") {
            let words = line.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.');
            found.extend(words.filter(|word| !word.is_empty()).map(str::to_string));
        }
    }
    found
}

/// The configurations of a runner of JavaScript that are themselves read as source.
fn is_script_config(file: &str) -> bool {
    let name = last(file);
    let of_runner = [
        "jest.",
        "vitest.",
        "vite.",
        "karma.",
        "playwright.",
        "cypress.",
        ".mocharc",
    ];
    Language::of(file) == Some(Language::Script)
        && of_runner.iter().any(|start| name.starts_with(start))
        && (name.contains(".conf") || name.contains(".workspace") || name.starts_with(".mocharc"))
}

impl Loads {
    fn add(&mut self, path: String) -> Unit {
        let unit = self.loaders.len() as Unit;
        self.units.insert(path.clone(), unit);
        self.paths.push(path);
        self.loaders.push(Vec::new());
        self.starters.push(Vec::new());
        unit
    }

    /// Notes that `by` loads all of these, once for all who write the same when they are many.
    fn loaded(&mut self, by: Unit, module: &str, units: Vec<Unit>, is_start: bool) {
        let all = if is_start {
            &mut self.starters
        } else {
            &mut self.loaders
        };
        if units.len() <= FEW {
            for unit in units {
                all[unit as usize].push(by);
            }
            return;
        }
        let (group, is_new) = self.group(format!("\0{is_start} {module}"));
        if is_new {
            let all = if is_start {
                &mut self.starters
            } else {
                &mut self.loaders
            };
            for unit in units {
                all[unit as usize].push(group);
            }
        }
        self.loaders[group as usize].push(by);
    }

    /// The unit that stands for all who write the same, and whether it is a new one.
    fn group(&mut self, name: String) -> (Unit, bool) {
        match self.units.get(&name) {
            Some(group) => (*group, false),
            None => (self.add(name), true),
        }
    }

    fn is_group(&self, unit: Unit) -> bool {
        self.paths[unit as usize].starts_with('\0')
    }

    /// Everything that loads one of these, however far away.
    fn all_loaders(&self, from: Vec<Unit>, met: &mut Met, found: &mut Found) {
        let mut waiting = from;
        while let Some(unit) = waiting.pop() {
            if !met.units.insert(unit) {
                continue;
            }
            found.files.push(self.paths[unit as usize].clone());
            found.below.extend(self.for_all.get(&unit).cloned());
            waiting.extend(&self.loaders[unit as usize]);
        }
    }

    /// For whom something runs that nobody calls, when this symbol is a part of that.
    pub(crate) fn run(&self, key: &str, node: &AstNode, file: &str, met: &mut Met) -> Found {
        let mut found = Found::default();
        let Some(language) = Language::of(file) else {
            return found;
        };
        let of_language = |units: &Vec<Unit>| -> Vec<Unit> {
            let is_one = |unit: &&Unit| {
                self.is_group(**unit)
                    || Language::of(&self.paths[**unit as usize]) == Some(language)
            };
            units.iter().filter(is_one).copied().collect()
        };
        let name = key.rsplit("::").next().unwrap_or(key);
        let mut units: Vec<Unit> = Vec::new();
        match language {
            Language::Python | Language::Script => {
                let here = self.units.get(file);
                let by = |calls: &Calls| -> Vec<Unit> {
                    let named = [name, key]
                        .into_iter()
                        .filter_map(|name| calls.named.get(name));
                    let whole = here.and_then(|unit| calls.whole.get(unit));
                    named.chain(whole).flat_map(of_language).collect()
                };
                units.extend(by(&self.calls));
                for program in by(&self.as_program) {
                    let of_group = self.loaders[program as usize].iter();
                    let of_group = of_group.filter(|_| self.is_group(program));
                    for program in of_group.chain([&program]) {
                        units.extend(&self.starters[*program as usize]);
                    }
                }
                if self.handed.contains(&format!("{file}::{name}")) {
                    units.extend(self.units.get(file));
                }
                // pytest calls these for all that it runs.
                if language == Language::Python && name.starts_with("pytest_") {
                    found.below.push((String::new(), language));
                }
            }
            Language::Go => {
                let is_made = node.kind != "function" && {
                    let signature = node.signature.as_deref().unwrap_or("");
                    signature.starts_with("var") && signature.contains('(')
                };
                if (name == "init" || is_made) && !file.ends_with("_test.go") {
                    units.extend(self.units.get(&format!("{}/", directory(file))));
                }
            }
            Language::Jvm => {
                if !met.containers && self.managed.contains(file) {
                    met.containers = true;
                    for (file, symbols) in &self.containers {
                        found.files.push(file.clone());
                        found.symbols.extend(symbols.iter().cloned());
                    }
                }
                let of_type = key.split_once("::").map_or(key, |(of_type, _)| of_type);
                let services = self.provides.get(of_type).into_iter().flatten();
                found.services.extend(services.cloned());
                if let Some(users) = self.processors.get(of_type)
                    && met.processors.insert(of_type.to_string())
                {
                    found.symbols.extend(users.iter().cloned());
                }
            }
        }
        // Where nobody was found to load a file, whoever uses anything in it does.
        for unit in &units {
            let is_alone = self.loaders[*unit as usize].is_empty();
            if is_alone && !self.for_all.contains_key(unit) && !met.units.contains(unit) {
                found.whole.push(self.paths[*unit as usize].clone());
            }
        }
        self.all_loaders(units, met, &mut found);
        found
    }
}

impl AstIndex {
    /// Says that these types are found by the name of a service, as a file below
    /// `META-INF/services` does. A scan reads source, and that is none.
    pub fn provides<'a>(&self, service: &str, by: impl IntoIterator<Item = &'a str>) {
        self.provides_for(service, by, None);
    }

    /// The same where only the tests of these files have it on their class path. Who names the
    /// service in the tree is still followed as well.
    pub fn provides_in<'a>(
        &self,
        service: &str,
        by: impl IntoIterator<Item = &'a str>,
        files: &Arc<Vec<String>>,
    ) {
        self.provides_for(service, by, Some(files));
    }

    fn provides_for<'a>(
        &self,
        name: &str,
        by: impl IntoIterator<Item = &'a str>,
        only_in: Option<&Arc<Vec<String>>>,
    ) {
        let mut services = self.services.write().unwrap();
        services.extend(by.into_iter().map(|by| Service {
            name: name.to_string(),
            by: by.to_string(),
            only_in: only_in.cloned(),
        }));
        *self.loads.write().unwrap() = None;
    }

    /// What runs in this tree without a call that names it.
    pub(crate) fn loads(&self) -> Arc<Loads> {
        let outside = self.files_outside();
        if let Some(loads) = &*self.loads.read().unwrap()
            && loads.outside == outside
        {
            return loads.clone();
        }
        let loads = Arc::new(self.read_loads(outside));
        *self.loads.write().unwrap() = Some(loads.clone());
        loads
    }

    fn read_loads(&self, outside: Vec<Unparsed>) -> Loads {
        let names_outside = Self::names_outside(&outside);
        let texts = self.zoekt_index.read().unwrap();
        let mut paths = self.files();
        paths.sort();
        let packages = Packages::of(self, &paths);
        let mut files = Files::of(&paths);
        files.checks_types = packages.check_types();
        let files = files;
        let mut loads = Loads::default();
        for path in &paths {
            loads.add(path.clone());
        }

        let read = |file: &String| -> Option<Said> {
            let content = texts.text_of(file)?;
            match Language::of(file)? {
                Language::Python => {
                    let text = text_of(file, content, Strings::Python);
                    Some(Reader::new(&text, file, &files, &PYTHON_HAS).python())
                }
                Language::Script => {
                    let text = text_of(file, content, Strings::Script);
                    let reader = Reader::new(&text, file, &files, &SCRIPT_HAS);
                    let reach = reader.reach(content, &packages);
                    let said = reader.script();
                    Some(Said { reach, ..said })
                }
                _ => None,
            }
        };
        let said: Vec<Option<Said>> = paths.par_iter().map(read).collect();
        let find = |module: &str, file: &String| match Language::of(file) {
            Some(Language::Python) => files.python(module, file),
            _ => files.script(module, file),
        };
        let nodes = self.nodes.read().unwrap();
        let declared: HashSet<&str> = nodes
            .keys()
            .filter_map(|key| Some(key.rsplit_once("::")?.1))
            .collect();
        // Who gives which name to something, everywhere.
        let mut renamed: HashMap<&str, Vec<(Unit, &Renamed)>> = HashMap::new();
        for (unit, said) in said.iter().enumerate() {
            for one in said.iter().flat_map(|said| &said.renamed) {
                let all = renamed.entry(&one.here).or_default();
                all.push((unit as Unit, one));
            }
        }
        for (unit, said) in said.iter().enumerate() {
            let (unit, file) = (unit as Unit, &paths[unit]);
            let Some(said) = said else {
                continue;
            };
            let find_in = |module: &str, by: Unit| find(module, &paths[by as usize]);
            let find = |module: &str| find(module, file);
            for module in &said.loads {
                let all = match Language::of(file) {
                    Some(Language::Python) => files.python_import(module, file),
                    _ => find(module),
                };
                loads.loaded(unit, module, all, false);
            }
            for module in &said.starts {
                loads.loaded(unit, module, find(module), true);
                loads.loaded(unit, module, find(module), false);
            }
            for (is_program, names) in [(false, &said.calls), (true, &said.as_program)] {
                for (is_alone, name) in names {
                    let mut by = unit;
                    let all = match is_program {
                        true => &mut loads.as_program,
                        false => &mut loads.calls,
                    };
                    let key = format!("{file}::{name}");
                    if *is_alone && nodes.contains_key(&key) {
                        all.named.entry(key).or_default().push(unit);
                        continue;
                    }
                    let named = renamed.get(name.as_str()).into_iter().flatten();
                    let here = named.clone().filter(|(by, _)| *is_alone && *by == unit);
                    let mut meant: Vec<_> = here.collect();
                    if meant.is_empty() && !declared.contains(name.as_str()) {
                        meant = named.collect();
                        // When there are many, they are kept once for all who use the name.
                        if meant.len() > FEW {
                            let (group, is_new) = loads.group(format!("\0{is_program}:{name}"));
                            loads.loaders[group as usize].push(unit);
                            if !is_new {
                                continue;
                            }
                            by = group;
                        }
                    }
                    let all = match is_program {
                        true => &mut loads.as_program,
                        false => &mut loads.calls,
                    };
                    for (of, one) in &meant {
                        match &one.there {
                            Some(there) => all.named.entry(there.clone()).or_default().push(by),
                            None => {
                                for of in find_in(&one.module, *of) {
                                    all.whole.entry(of).or_default().push(by);
                                }
                            }
                        }
                    }
                    if meant.is_empty() {
                        all.named.entry(name.clone()).or_default().push(unit);
                    }
                }
            }
            let handed = said.handed.iter().map(|name| format!("{file}::{name}"));
            loads.handed.extend(handed);
            let runs = said.runs.iter();
            let runs = runs.map(|(name, runs)| (format!("{file}::{name}"), runs.clone()));
            loads.python.runs.extend(runs);
        }
        // To load `a/b/c.py` is to load the packages it is in.
        for (unit, path) in paths.iter().enumerate() {
            if Language::of(path) != Some(Language::Python) {
                continue;
            }
            let package = match last(path) {
                "__init__.py" => directory(directory(path)),
                _ => directory(path),
            };
            let is_top =
                package.is_empty() || package == directory(path) && last(path) == "__init__.py";
            if let Some(package) = files.units.get(format!("{package}/__init__.py").as_str())
                && !is_top
            {
                loads.loaders[*package as usize].push(unit as Unit);
            }
        }
        self.read_runners(&mut loads, &files, &paths);
        let file_of = self.symbol_to_file.read().unwrap();
        let (mut of_python, mut of_script) = (HashMap::<Unit, Vec<String>>::new(), HashSet::new());
        let mut has_others = false;
        for (key, _) in nodes.iter().filter(|(_, node)| node.kind == "test") {
            let Some((file, unit)) = file_of.get(key).and_then(|file| {
                let unit = files.units.get(file.as_str())?;
                Some((file, *unit))
            }) else {
                has_others = true;
                continue;
            };
            let language = Language::of(file);
            has_others |= language != Some(Language::Python);
            match language {
                Some(Language::Python) => of_python.entry(unit).or_default().push(key.clone()),
                Some(Language::Script) => drop(of_script.insert(unit)),
                _ => {}
            }
        }
        let reach = (0..)
            .zip(said)
            .filter_map(|(unit, said)| Some((unit, said?.reach)));
        let is_python = |unit: Unit| Language::of(&paths[unit as usize]) == Some(Language::Python);
        let (python, script): (Vec<_>, Vec<_>) = reach.partition(|(unit, _)| is_python(*unit));
        let open = python.iter().filter(|(_, reach)| reach.is_open);
        let open = open.map(|(unit, _)| *unit);
        loads.read_python(&paths, open, of_python, has_others);
        loads.read_modules(&paths, script, of_script);
        self.read_go(&mut loads, &paths, &texts);
        self.read_jvm(&mut loads, &paths, &texts);
        loads.jvm_calls = self.read_jvm_calls(&paths, &texts, names_outside);
        loads.outside = outside;
        loads
    }

    /// What the runners of Python and JavaScript load before any test.
    fn read_runners(&self, loads: &mut Loads, files: &Files, paths: &[String]) {
        let mut python: BTreeSet<&str> = BTreeSet::from([""]);
        let mut script: BTreeSet<&str> = BTreeSet::from([""]);
        for (unit, path) in paths.iter().enumerate() {
            let unit = unit as Unit;
            let here = directory(path);
            match last(path) {
                "conftest.py" => {
                    let below = (here.to_string(), Language::Python);
                    loads.for_all.insert(unit, below);
                    python.insert(here);
                }
                "manage.py" => {
                    let below = (here.to_string(), Language::Python);
                    loads.for_all.insert(unit, below);
                    python.insert(here);
                }
                "pyproject.toml" | "setup.py" => {
                    python.insert(here);
                }
                "package.json" => {
                    script.insert(here);
                }
                name if is_script_config(path) || name.starts_with("setupTests.") => {
                    loads.loaded_below(unit, here, is_for_browsers(path));
                    script.insert(here);
                }
                _ => {}
            }
        }
        let at = |directory: &str, name: &str| match directory {
            "" => name.to_string(),
            directory => format!("{directory}/{name}"),
        };
        for here in python {
            for name in ["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"] {
                let config = at(here, name);
                let Some(text) = self.manifest(&config) else {
                    continue;
                };
                for module in plugins(&text) {
                    for unit in files.python(&module, &config) {
                        let below = (here.to_string(), Language::Python);
                        loads.for_all.insert(unit, below);
                    }
                }
            }
        }
        let named = [
            "package.json",
            "jest.config.json",
            ".mocharc.json",
            ".mocharc.yml",
        ];
        for here in script {
            let of_source = paths.iter().filter(|path| directory(path) == here);
            let of_source = of_source.filter(|path| is_script_config(path)).cloned();
            for config in named.iter().map(|name| at(here, name)).chain(of_source) {
                let Some(text) = self.manifest(&config) else {
                    continue;
                };
                let of_browser = is_for_browsers(&config);
                for module in set_up_files(&text) {
                    for unit in files.script(&module, &config) {
                        loads.loaded_below(unit, here, of_browser);
                    }
                }
            }
        }
    }

    /// Which directory of Go imports which. The files of one are loaded together.
    fn read_go(&self, loads: &mut Loads, paths: &[String], texts: &crate::trigram::ZoektIndex) {
        let go = |path: &&String| Language::of(path) == Some(Language::Go);
        let mut directories: HashMap<&str, Vec<&String>> = HashMap::new();
        for path in paths.iter().filter(go) {
            directories.entry(directory(path)).or_default().push(path);
        }
        if directories.is_empty() {
            return;
        }
        // The path that each directory is imported by, by the nearest go.mod above it.
        let mut modules: HashMap<String, Option<String>> = HashMap::new();
        let mut module_of = |here: &str| {
            let known = modules.entry(here.to_string()).or_insert_with(|| {
                let file = if here.is_empty() {
                    "go.mod".to_string()
                } else {
                    format!("{here}/go.mod")
                };
                let text = self.manifest(&file)?;
                let line = text
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("module "));
                line.map(|name| name.trim().trim_matches('"').to_string())
            });
            known.clone()
        };
        let mut imported: HashMap<String, Unit> = HashMap::new();
        for here in directories.keys() {
            let unit = loads.add(format!("{here}/"));
            let mut above = Some(*here);
            while let Some(directory_above) = above {
                if let Some(module) = module_of(directory_above) {
                    let rest = here[directory_above.len()..].trim_start_matches('/');
                    let path = if rest.is_empty() {
                        module
                    } else {
                        format!("{module}/{rest}")
                    };
                    imported.insert(path, unit);
                    break;
                }
                above = (!directory_above.is_empty()).then(|| directory(directory_above));
            }
        }
        for (here, of_here) in &directories {
            let unit = loads.units[&format!("{here}/")];
            for path in of_here {
                // Whoever is found to load the directory has the tests in its files.
                let file = loads.units[path.as_str()];
                loads.loaders[unit as usize].push(file);
                for import in go_imports(texts.text_of(path).unwrap_or("")) {
                    if let Some(of) = imported.get(&import) {
                        loads.loaders[*of as usize].push(unit);
                    }
                }
            }
        }
    }

    /// What a container or a `ServiceLoader` finds.
    fn read_jvm(&self, loads: &mut Loads, paths: &[String], texts: &crate::trigram::ZoektIndex) {
        let jvm = |path: &&String| Language::of(path) == Some(Language::Jvm);
        let mut services = self.services.read().unwrap().clone();
        for path in paths.iter().filter(|path| last(path) == "module-info.java") {
            let content = texts.text_of(path).unwrap_or("");
            let here = provided(&text_of(path, content, Strings::Plain)).into_iter();
            services.extend(here.map(|(name, by)| Service {
                name,
                by,
                only_in: None,
            }));
        }
        // A service file has the names that class files have: `a.Codecs$Plain`.
        let key_of = |name: &str| name.trim_end_matches('$').replace('$', ".");
        services.extend(self.registered(paths, texts));
        for mut service in services {
            service.by = key_of(&service.by);
            service.name = key_of(&service.name);
            if service.is_processor() && loads.processors.contains_key(&service.by) {
                continue;
            }
            if let Some(users) = self.users_of_processor(&service, paths, texts) {
                loads.processors.insert(service.by, users);
                continue;
            }
            let of_type = loads.provides.entry(service.by.clone()).or_default();
            of_type.push(service);
        }

        // Where a file says so in code. The import of a name starts nothing.
        let starts = |path: &&String| {
            let text = texts.text_of(path).unwrap_or("");
            let is_named = |line: &str| STARTS_A_CONTAINER.iter().any(|name| line.contains(name));
            if !Self::is_for_tests(path) || !is_named(text) {
                return None;
            }
            let code = Self::strip_comments_and_strings(text, Self::extension_of(path));
            let is_import = |line: &str| line.trim_start().starts_with("import ");
            let lines = code.lines().zip(1..);
            let lines = lines.filter(|(line, _)| is_named(line) && !is_import(line));
            let lines: Vec<usize> = lines.map(|(_, no)| no).collect();
            let symbols = || Self::symbols_on_lines(path, text, &lines);
            (!lines.is_empty()).then(|| (path.to_string(), symbols()))
        };
        let of_jvm: Vec<&String> = paths.iter().filter(jvm).collect();
        loads.containers = of_jvm.par_iter().filter_map(starts).collect();
        if loads.containers.is_empty() {
            return;
        }
        // A class with tests in it is run by its runner, and no container looks for it.
        let nodes = self.nodes.read().unwrap();
        let of_file = self.file_to_symbols.read().unwrap();
        let has_tests = |path: &str, name: &str| {
            let keys = of_file.get(path).into_iter().flatten();
            let mut tests = keys.filter(|key| nodes.get(*key).is_some_and(|n| n.kind == "test"));
            tests.any(|key| {
                let owner = key.split("::").next().unwrap_or(key);
                owner.split(['.', '$']).any(|part| part == name)
            })
        };
        let marked = of_jvm.par_iter().filter_map(|path| {
            let text = texts.text_of(path)?;
            text.contains('@').then_some((*path, text))
        });
        let marked = self.kept.annotated.of(marked, |path, content| {
            let strings = match Self::extension_of(path) {
                "java" => Strings::Plain,
                _ => Strings::Template,
            };
            Arc::new(annotated(&text_of(path, content, strings)))
        });
        let can_be_found = |(path, types): (String, Arc<Vec<(String, bool)>>)| {
            let mut types = types.iter();
            let found = types.any(|(name, is_bean)| *is_bean || !has_tests(&path, name));
            found.then_some(path)
        };
        loads.managed = marked.into_par_iter().filter_map(can_be_found).collect();
    }
}
