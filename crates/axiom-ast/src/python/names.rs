//! What a name in a Python file stands for.
//!
//! A name alone leads to everything in the tree that is called so. In a program of 2,108 tests
//! one table with the name of a module in it, `main`, was taken to use every function
//! `main()`, and 54 of 60 functions led through it to every test. So a name is followed through
//! what its file declares and imports, and stands for all that is called so only where that
//! does not say what it is.

use super::{Module, READ};
use crate::AstIndex;
use crate::loads::{Files, Unit};
use axiom_proto::AstNode;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// What binds a name at the top of a file, or somewhere in it for an import.
#[derive(Debug, PartialEq)]
enum Bound {
    Here,
    /// `import a.b as c`, and `a` for `import a.b`.
    Module(String),
    /// `from a import b`.
    From(Arc<str>, String),
    /// This, from a module with a name that is too long to keep.
    FromLong(String),
}

/// A mention of something.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) enum Use {
    /// By this name alone.
    Bare { name: String, is_called: bool },
    /// `a.b.name`, with what is before the last dot.
    Member {
        of: Vec<String>,
        name: String,
        is_called: bool,
    },
    /// Called, and of something that nobody knows.
    Any(String),
    /// A parameter that is called.
    Local(String),
    /// This one.
    Key(Arc<str>),
    /// Read off something that nobody knows, for when there is a property of that name.
    Read(String),
}

/// What the names of a file are bound to, and what it mentions.
#[derive(Default)]
pub(crate) struct Names {
    bound: HashMap<String, Vec<Bound>>,
    /// The modules that everything is imported from.
    stars: Vec<Arc<str>>,
    /// The names that some function binds for itself.
    pub(super) locals: HashSet<String>,
    /// Whether it can have more names than are written in it.
    is_dynamic: bool,
    /// What is mentioned on which lines.
    uses: Vec<(usize, Use)>,
}

/// A name can be bound by one import or another, as in `try` and `except`. Nobody has more than
/// this for one, and then it is not known.
const BINDINGS: usize = 8;

/// How many of one name are taken as they are.
const FEW: usize = 8;

/// How many steps from one import to the next are followed for one name, and how many imports of
/// everything in one file.
const STEPS: usize = 200;

/// How many modules one import can mean. One of more gives what is called so anywhere, and then
/// a new name that one of them has for something is not seen.
const MOST_MODULES: usize = 50;

/// What a module does to have names that are not written in it, or others than are.
const MAKES_NAMES: [&str; 6] = ["__class__", "exec", "globals", "locals", "modules", "vars"];

/// What everybody has and nobody declares, and the words of the language. Sorted.
const OF_THE_LANGUAGE: [&str; 194] = [
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "Ellipsis",
    "EncodingWarning",
    "EnvironmentError",
    "Exception",
    "ExceptionGroup",
    "False",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "None",
    "NotADirectoryError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "True",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "WindowsError",
    "ZeroDivisionError",
    "__build_class__",
    "__debug__",
    "__doc__",
    "__file__",
    "__import__",
    "__loader__",
    "__name__",
    "__package__",
    "__path__",
    "__spec__",
    "abs",
    "aiter",
    "all",
    "and",
    "anext",
    "any",
    "as",
    "ascii",
    "assert",
    "async",
    "await",
    "bin",
    "bool",
    "break",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "case",
    "chr",
    "class",
    "classmethod",
    "compile",
    "complex",
    "continue",
    "copyright",
    "credits",
    "def",
    "del",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "elif",
    "else",
    "enumerate",
    "eval",
    "except",
    "exec",
    "exit",
    "filter",
    "finally",
    "float",
    "for",
    "format",
    "from",
    "frozenset",
    "getattr",
    "global",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "if",
    "import",
    "in",
    "input",
    "int",
    "is",
    "isinstance",
    "issubclass",
    "iter",
    "lambda",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "match",
    "max",
    "memoryview",
    "min",
    "next",
    "nonlocal",
    "not",
    "object",
    "oct",
    "open",
    "or",
    "ord",
    "pass",
    "pow",
    "print",
    "property",
    "quit",
    "raise",
    "range",
    "repr",
    "return",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "try",
    "tuple",
    "type",
    "vars",
    "while",
    "with",
    "yield",
    "zip",
];

fn is_of_the_language(word: &str) -> bool {
    OF_THE_LANGUAGE.binary_search(&word).is_ok()
}

impl Names {
    fn bind(&mut self, name: &str, to: Bound) {
        let all = self.bound.entry(name.to_string()).or_default();
        if all.len() <= BINDINGS && !all.contains(&to) {
            all.push(to);
        }
    }

    pub(super) fn declares(&mut self, name: &str) {
        self.bind(name, Bound::Here);
    }

    /// `import a.b`, or with `renamed` `import a.b as c`.
    pub(super) fn imports(&mut self, path: &[String], renamed: Option<&str>) {
        let Some(first) = path.first() else { return };
        match renamed {
            Some(name) => self.bind(name, Bound::Module(path.join("."))),
            None => self.bind(first, Bound::Module(first.clone())),
        }
    }

    /// `from base import name as renamed`, and `*` for every name. There is no `base` when it
    /// is too long.
    pub(super) fn imports_from(
        &mut self,
        base: Option<&Arc<str>>,
        name: &str,
        renamed: Option<&str>,
    ) {
        if name == "*" {
            // No module is called "", so that is one nobody knows.
            add(&mut self.stars, base.cloned().unwrap_or_default());
            return;
        }
        let to = match base {
            Some(base) => Bound::From(base.clone(), name.to_string()),
            None => Bound::FromLong(name.to_string()),
        };
        self.bind(renamed.unwrap_or(name), to);
    }

    /// Takes what the file mentions. What cannot stand for anything is left out here.
    pub(super) fn mentions(&mut self, mut uses: Vec<(usize, Use)>) {
        uses.retain(|(_, one)| match one {
            Use::Bare { name, is_called } => {
                self.is_dynamic |= MAKES_NAMES.contains(&name.as_str());
                *is_called || !self.stars.is_empty() || self.bound.contains_key(name)
            }
            Use::Member { name, .. } | Use::Any(name) | Use::Read(name) => {
                self.is_dynamic |= MAKES_NAMES.contains(&name.as_str());
                true
            }
            _ => true,
        });
        self.is_dynamic |= self.bound.contains_key("__getattr__");
        let mut met = HashSet::new();
        uses.retain(|one| met.insert(blake3::hash(format!("{one:?}").as_bytes())));
        self.uses = uses;
    }
}

/// What a name can stand for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Value<'a> {
    /// What this file declares by this name.
    Symbol(&'a str, &'a str),
    Module(Unit),
    /// A directory of the tree that is no module itself.
    Directory,
    /// A module that is not in the tree, or what has this name in one.
    Outside(Option<&'a str>),
    /// A member of a class, or of what a function gives, by the name that it has there. That can
    /// be another one than it is imported as.
    Unknown(&'a str),
}

/// What there is by one name.
#[derive(Default)]
struct Named<'a> {
    /// At the top of a Python file, and in something there.
    top: Vec<&'a str>,
    inner: Vec<&'a str>,
    /// In another language, which a module for Python can be written in. Who starts a program or
    /// asks a server that is has a name like that at best.
    foreign: Vec<&'a str>,
}

/// The files of a tree, for finding out what their names stand for.
pub(crate) struct Tree<'a> {
    modules: &'a HashMap<String, Module>,
    nodes: &'a HashMap<String, AstNode>,
    files: Files<'a>,
    /// The names of all directories with Python in or below them.
    directories: HashSet<&'a str>,
    named: HashMap<&'a str, Named<'a>>,
}

/// What each name of a file stands for, by the file and the name.
type Known<'a> = HashMap<(&'a str, &'a str), Rc<Vec<Value<'a>>>>;

/// The modules of an import, by how it is written and by its file.
type Imported<'a> = HashMap<(&'a str, &'a str), Rc<Vec<Unit>>>;

/// What was found out for the names of one file.
struct Reading<'a, 'b> {
    tree: &'b Tree<'a>,
    file: &'a str,
    names: &'a Names,
    known: RefCell<Known<'a>>,
    /// What an import in a file loads, both as they are written.
    imported: RefCell<Imported<'a>>,
}

fn add<T: PartialEq>(all: &mut Vec<T>, one: T) {
    if !all.contains(&one) {
        all.push(one);
    }
}

/// These, or when they are many symbols whatever has the names of those.
fn few(found: Vec<Value>) -> Vec<Value> {
    let symbols = found.iter().filter(|one| matches!(one, Value::Symbol(..)));
    if symbols.count() <= FEW {
        return found;
    }
    let mut all = Vec::new();
    for one in found {
        let one = match one {
            Value::Symbol(_, name) => Value::Unknown(name),
            one => one,
        };
        add(&mut all, one);
    }
    all
}

impl<'a> Tree<'a> {
    /// `paths` are the Python files of the tree, sorted.
    pub(crate) fn of(
        modules: &'a HashMap<String, Module>,
        nodes: &'a HashMap<String, AstNode>,
        paths: &'a [String],
    ) -> Self {
        let mut named: HashMap<&str, Named> = HashMap::new();
        for (key, node) in nodes {
            let mut parts = key.split("::");
            let file = parts.next().unwrap_or("");
            let depth = parts.count();
            let is_python = AstIndex::extension_of(file) == "py";
            // Nobody calls a test of another language.
            if !is_python && node.kind == "test" {
                continue;
            }
            let named = named.entry(AstIndex::simple_name_of(key)).or_default();
            match is_python {
                true if depth == 1 => named.top.push(key),
                true => named.inner.push(key),
                false => named.foreign.push(key),
            }
        }
        for all in named.values_mut() {
            all.top.sort_unstable();
            all.inner.sort_unstable();
            all.foreign.sort_unstable();
        }
        let directories = paths.iter().flat_map(|path| {
            let above = path.rsplit_once('/').map_or("", |(above, _)| above);
            above.split('/')
        });
        Self {
            modules,
            nodes,
            files: Files::of(paths),
            directories: directories.collect(),
            named,
        }
    }

    /// What a file mentions, each by its line and as a dependency is written.
    pub(crate) fn uses_of(&self, file: &str) -> Vec<(usize, Arc<str>)> {
        let Some((file, module)) = self.modules.get_key_value(file) else {
            return Vec::new();
        };
        let reading = Reading {
            tree: self,
            file,
            names: &module.names,
            known: RefCell::default(),
            imported: RefCell::default(),
        };
        // A key can be long, and mentioned on every line.
        let mut met: HashSet<Arc<str>> = HashSet::new();
        let mut found = Vec::new();
        for (line, one) in &module.names.uses {
            let mut add = |name: &str| {
                let known = met.get(name).cloned();
                let name = known.unwrap_or_else(|| Arc::from(name));
                met.insert(name.clone());
                found.push((*line, name));
            };
            match one {
                Use::Bare { name, is_called } => reading.bare(name, *is_called, &mut add),
                Use::Member {
                    of,
                    name,
                    is_called,
                } => reading.member(of, name, *is_called, &mut add),
                Use::Any(name) => add(name),
                Use::Local(name) => self.top(name, &mut add),
                Use::Key(key) => add(key),
                Use::Read(name) => add(&format!("{READ}{name}")),
            }
        }
        found
    }

    /// Every one of these, or all that is called so when they are many.
    fn each(
        &self,
        name: &str,
        of: impl for<'b> Fn(&'b Named<'a>) -> &'b Vec<&'a str>,
        add: &mut dyn FnMut(&str),
    ) {
        match self.named.get(name).map(of) {
            Some(keys) if keys.len() <= FEW => keys.iter().for_each(|key| add(key)),
            Some(_) => add(name),
            None => {}
        }
    }

    fn top(&self, name: &str, add: &mut dyn FnMut(&str)) {
        self.each(name, |named| &named.top, add);
        self.each(name, |named| &named.foreign, add);
    }

    /// The module `name` in the package that is this file.
    fn in_package(&self, unit: Unit, name: &str) -> Vec<Unit> {
        match self.files.path(unit).strip_suffix("__init__.py") {
            Some(directory) => {
                let module = format!("{directory}{name}");
                self.files.python_at(&module)
            }
            None => Vec::new(),
        }
    }

    /// What `import path` in this file loads, a path that ends in `name`.
    fn module(&self, path: &str, name: &'a str, from: &str) -> Vec<Value<'a>> {
        let units = self.files.python_import(path, from);
        if units.len() > MOST_MODULES {
            return vec![Value::Unknown(name)];
        }
        if !units.is_empty() {
            return units.into_iter().map(Value::Module).collect();
        }
        vec![match self.is_ours(path) {
            true => Value::Directory,
            false => Value::Outside(None),
        }]
    }

    /// Whether a module that was not found has to be of this tree. One that starts with a dot is,
    /// whatever it is.
    fn is_ours(&self, path: &str) -> bool {
        let first = path.split('.').next().unwrap_or("");
        first.is_empty() || self.directories.contains(first)
    }
}

impl<'a> Reading<'a, '_> {
    fn meaning(&self, file: &'a str, name: &'a str) -> Rc<Vec<Value<'a>>> {
        if let Some(known) = self.known.borrow().get(&(file, name)) {
            return known.clone();
        }
        let found = Rc::new(few(self.look_up(file, name)));
        self.known.borrow_mut().insert((file, name), found.clone());
        found
    }

    /// The modules that `base` can be in an import of this file.
    fn units(&self, base: &'a str, file: &'a str) -> Rc<Vec<Unit>> {
        if let Some(known) = self.imported.borrow().get(&(base, file)) {
            return known.clone();
        }
        let found = Rc::new(self.tree.files.python_import(base, file));
        let mut imported = self.imported.borrow_mut();
        imported.insert((base, file), found.clone());
        found
    }

    /// What a name at the top of a file stands for, which is nothing when it is not bound.
    fn look_up(&self, file: &'a str, name: &'a str) -> Vec<Value<'a>> {
        let tree = self.tree;
        let mut found = Vec::new();
        let mut met = HashSet::from([(file, name)]);
        // Whether it has to be there, since somebody imports it by that name.
        let mut waiting = vec![(file, name, false)];
        let mut has_stars = false;
        while let Some((file, name, is_needed)) = waiting.pop() {
            if met.len() > STEPS {
                add(&mut found, Value::Unknown(name));
                for (_, name, _) in waiting {
                    add(&mut found, Value::Unknown(name));
                }
                break;
            }
            let names = tree.modules.get(file).map(|module| &module.names);
            let Some(names) = names else {
                // It was read by another scan, or not at all.
                let is_there = tree.nodes.contains_key(&format!("{file}::{name}"));
                add(
                    &mut found,
                    match is_there {
                        true => Value::Symbol(file, name),
                        false => Value::Unknown(name),
                    },
                );
                continue;
            };
            if is_needed && names.is_dynamic {
                add(&mut found, Value::Unknown(name));
            }
            let Some(all) = names.bound.get(name) else {
                let is_cut = names.stars.len() > STEPS;
                if is_cut || is_needed && names.stars.is_empty() {
                    add(&mut found, Value::Unknown(name));
                }
                has_stars |= !names.stars.is_empty();
                for base in names.stars.iter().take(STEPS) {
                    for unit in self.units(base, file).iter() {
                        let there = tree.files.path(*unit);
                        if met.insert((there, name)) {
                            waiting.push((there, name, false));
                        }
                    }
                }
                continue;
            };
            if all.len() > BINDINGS {
                add(&mut found, Value::Unknown(name));
            }
            for one in all {
                match one {
                    Bound::Here => add(&mut found, Value::Symbol(file, name)),
                    Bound::Module(path) => {
                        let last = path.rsplit('.').next().unwrap_or(path);
                        for value in tree.module(path, last, file) {
                            add(&mut found, value);
                        }
                    }
                    Bound::FromLong(real) => add(&mut found, Value::Unknown(real)),
                    Bound::From(base, real) => {
                        let dot = if base.ends_with('.') { "" } else { "." };
                        let whole = format!("{base}{dot}{real}");
                        let modules = tree.files.python_import(&whole, file);
                        let bases = self.units(base, file);
                        if modules.is_empty() && bases.is_empty() {
                            add(
                                &mut found,
                                match tree.is_ours(base) {
                                    true => Value::Unknown(real),
                                    false => Value::Outside(Some(real)),
                                },
                            );
                        }
                        for unit in bases.iter() {
                            let there = tree.files.path(*unit);
                            if met.insert((there, real)) {
                                waiting.push((there, real, modules.is_empty()));
                            }
                        }
                        if modules.len() > MOST_MODULES {
                            add(&mut found, Value::Unknown(real));
                            continue;
                        }
                        for unit in modules {
                            add(&mut found, Value::Module(unit));
                        }
                    }
                }
            }
        }
        if found.is_empty() && has_stars {
            found.push(Value::Unknown(name));
        }
        found
    }

    /// What `name` of a module stands for.
    fn in_module(&self, unit: Unit, name: &'a str) -> Vec<Value<'a>> {
        let file = self.tree.files.path(unit);
        let mut found = self.meaning(file, name).to_vec();
        for unit in self.tree.in_package(unit, name) {
            add(&mut found, Value::Module(unit));
        }
        let module = self.tree.modules.get(file);
        if found.is_empty() || module.is_none_or(|module| module.names.is_dynamic) {
            add(&mut found, Value::Unknown(name));
        }
        found
    }

    fn is_variable(&self, file: &str, name: &str) -> bool {
        let node = self.tree.nodes.get(&format!("{file}::{name}"));
        node.is_none_or(|node| node.kind == "variable")
    }

    fn bare(&self, name: &'a str, is_called: bool, add: &mut dyn FnMut(&str)) {
        let is_local = self.names.locals.contains(name);
        let values = self.meaning(self.file, name);
        if values.is_empty() {
            // What a function calls that it has been given, or that nobody here declares.
            if is_called && (is_local || !is_of_the_language(name)) {
                self.tree.top(name, add);
            }
            return;
        }
        for value in values.iter() {
            match value {
                Value::Symbol(file, name) => add(&format!("{file}::{name}")),
                Value::Module(_) | Value::Directory => {}
                Value::Outside(real) => {
                    let name = real.unwrap_or(name);
                    self.tree.each(name, |named| &named.foreign, add)
                }
                Value::Unknown(name) => self.tree.top(name, add),
            }
        }
        if is_local && is_called {
            self.tree.top(name, add);
        }
    }

    /// What `of` stands for, a name of this file and members of that.
    fn value(&self, of: &'a [String]) -> Vec<Value<'a>> {
        let Some((first, rest)) = of.split_first() else {
            return Vec::new();
        };
        let is_local = self.names.locals.contains(first);
        let mut values = self.meaning(self.file, first).to_vec();
        if values.is_empty() && !is_local && is_of_the_language(first) {
            return Vec::new();
        }
        if values.is_empty() || is_local {
            add(&mut values, Value::Unknown(first));
        }
        for (depth, name) in rest.iter().enumerate() {
            let mut next = Vec::new();
            for value in values {
                let found = match value {
                    Value::Module(unit) => self.in_module(unit, name),
                    Value::Directory => {
                        let path = of[..depth + 2].join(".");
                        match self.tree.module(&path, name, self.file).as_slice() {
                            [Value::Outside(_)] => vec![Value::Unknown(name)],
                            found => found.to_vec(),
                        }
                    }
                    Value::Outside(_) => vec![Value::Outside(Some(name))],
                    Value::Symbol(..) | Value::Unknown(_) => vec![Value::Unknown(name)],
                };
                for one in found {
                    add(&mut next, one);
                }
            }
            values = few(next);
        }
        values
    }

    fn member(&self, of: &'a [String], name: &'a str, is_called: bool, add: &mut dyn FnMut(&str)) {
        let is_imported = match self.names.bound.get(&of[0]) {
            Some(all) => all.iter().any(|one| *one != Bound::Here),
            None => !self.names.stars.is_empty() && !self.names.locals.contains(&of[0]),
        };
        let methods = |add: &mut dyn FnMut(&str)| self.tree.each(name, |named| &named.inner, add);
        // Without a call it is only used when it is a property, or a function that is handed on.
        let unknown = |add: &mut dyn FnMut(&str)| match is_called || is_imported {
            true => add(name),
            false => add(&format!("{READ}{name}")),
        };
        let values = self.value(of);
        let mut of_modules = Vec::new();
        for value in &values {
            if let Value::Module(unit) = value {
                for one in self.in_module(*unit, name) {
                    self::add(&mut of_modules, one);
                }
            }
        }
        for value in few(of_modules) {
            match value {
                Value::Symbol(file, name) => add(&format!("{file}::{name}")),
                Value::Module(_) | Value::Directory => {}
                Value::Outside(real) => {
                    let name = real.unwrap_or(name);
                    self.tree.each(name, |named| &named.foreign, add)
                }
                Value::Unknown(name) => add(name),
            }
        }
        for value in values {
            match value {
                Value::Module(_) => {}
                Value::Directory => {
                    let path = format!("{}.{name}", of.join("."));
                    if self.tree.files.python_import(&path, self.file).is_empty() {
                        add(name);
                    }
                }
                Value::Outside(something) => {
                    self.tree.each(name, |named| &named.foreign, add);
                    if something.is_some() && is_called {
                        methods(add);
                    } else if something.is_some() {
                        add(&format!("{READ}{name}"));
                    }
                }
                Value::Symbol(file, of) if self.is_variable(file, of) => unknown(add),
                Value::Symbol(file, of) => {
                    let own = format!("{file}::{of}::{name}");
                    match self.tree.nodes.contains_key(&own) {
                        true => add(&own),
                        false => methods(add),
                    }
                }
                Value::Unknown(_) => unknown(add),
            }
        }
    }
}
