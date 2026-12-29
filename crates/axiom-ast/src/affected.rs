//! Which tests a change can make fail.
//!
//! `compute_blast_radius` answers for one symbol and stops at a depth, which is right for
//! what to run first and wrong for what may be left out. This follows every edge there is,
//! and goes on where `loads` knows that something runs without one.

use crate::AstIndex;
use crate::loads::{Below, Language, Loaders, Loads, Met, is_below};
use axiom_proto::AstNode;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// A symbol that no test leads to.
#[derive(Debug, PartialEq)]
pub struct Untested<'a> {
    pub symbol: &'a str,
    /// Whether that means that no test runs it. A framework, a name in a string or a program
    /// that a test starts can run what nothing in the code leads to.
    pub is_certain: bool,
}

impl AstIndex {
    /// Every test that something leads to from one of these symbols, however far away.
    pub fn tests_reaching<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        let loads = self.loads();
        let (mut known, mut other) = (Vec::new(), Vec::new());
        let mut files = BTreeSet::new();
        for symbol in symbols {
            match self.file_of_key(symbol).filter(|file| loads.knows(file)) {
                Some(file) => {
                    files.insert(file);
                    known.push(symbol);
                }
                None => other.push(symbol),
            }
        }
        let loaders = loads.loaders_of(&files);
        let mut tests = self.tests_from(known, Some((&loads, Some(&loaders))));
        tests.extend(self.tests_from(other, Some((&loads, None))));
        tests
    }

    /// The same, and only by what the code names without `loads`. What is known about who
    /// loads the symbols is a limit.
    fn tests_from<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
        loads: Option<(&Loads, Option<&Loaders>)>,
    ) -> BTreeSet<String> {
        let nodes = self.nodes.read().unwrap();
        let mut tests = self.walk(&nodes, symbols, loads, false, &mut false);
        // A class that is a test stands for each test in it.
        let methods = nodes.iter().filter(|(key, node)| {
            let class = key.split_once("::").map(|(class, _)| class);
            node.kind == "test" && class.is_some_and(|class| tests.contains(class))
        });
        let methods: Vec<String> = methods.map(|(key, _)| key.clone()).collect();
        tests.extend(methods);
        tests
    }

    /// The tests that a change of these symbols can make fail: those that reach them, and
    /// those that read files by paths they put together.
    pub fn tests_to_run<'a>(&self, symbols: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
        let mut tests = self.tests_reaching(symbols);
        tests.extend(self.tests_that_read_the_tree());
        tests
    }

    /// Those of these symbols that no test leads to.
    pub fn untested<'a>(&self, symbols: &[&'a str]) -> Vec<Untested<'a>> {
        let loads = self.loads();
        let nodes = self.nodes.read().unwrap();
        let mut by_file: BTreeMap<String, Vec<(usize, &'a str)>> = BTreeMap::new();
        for (at, symbol) in symbols.iter().enumerate() {
            let file = self.file_of_key(symbol).unwrap_or_default();
            by_file.entry(file).or_default().push((at, symbol));
        }
        // Who loads a file can be most of the tree, so that is not kept for all of them at once.
        let of_file = |(file, symbols): (String, Vec<(usize, &'a str)>)| {
            let loaders = loads.knows(&file).then(|| loads.loaders_of([&file]));
            // In these a name is looked up, and a test cannot come upon one that it does not
            // have, other than by starting the program.
            let is_resolved = matches!(Self::extension_of(&file), "rs" | "go")
                || Self::C_FAMILY.contains(&Self::extension_of(&file));
            let untested = |(at, symbol): (usize, &'a str)| {
                let mut is_program = false;
                let limit = Some((&*loads, loaders.as_ref()));
                let found = self.walk(&nodes, [symbol], limit, true, &mut is_program);
                let is_certain = is_resolved && !is_program;
                found
                    .is_empty()
                    .then_some((at, Untested { symbol, is_certain }))
            };
            let found = symbols.into_par_iter().filter_map(untested);
            found.collect::<Vec<_>>()
        };
        let mut found: Vec<_> = by_file.into_par_iter().flat_map(of_file).collect();
        found.sort_unstable_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, untested)| untested).collect()
    }

    /// The tests that are met in going from these symbols to all that use them. With
    /// `any` the first one is enough. It also notes whether the way led to a program.
    fn walk<'a>(
        &self,
        nodes: &HashMap<String, AstNode>,
        symbols: impl IntoIterator<Item = &'a str>,
        loads: Option<(&Loads, Option<&Loaders>)>,
        any: bool,
        is_program: &mut bool,
    ) -> BTreeSet<String> {
        let rev = self.reverse_deps.read().unwrap();
        let files = self.file_to_symbols.read().unwrap();
        let file_of = self.symbol_to_file.read().unwrap();
        // What was found out already about code that nobody calls.
        let (mut run, mut asked) = (Met::default(), HashSet::<Below>::new());
        let mut served: HashSet<*const Vec<String>> = HashSet::new();
        let mut tests = BTreeSet::new();
        let is_test = |key: &str| nodes.get(key).is_some_and(|node| node.kind == "test");
        // The names go on through a test that cannot run it, and it is only not an answer.
        let (loads, limit) = loads.unzip();
        let limit = loads.zip(limit.flatten());
        let can_run = |key: &str| {
            limit.is_none_or(|(loads, loaders)| {
                let file = file_of.get(key);
                file.is_none_or(|file| loads.can_run(loaders, file))
            })
        };
        let mut met: HashSet<Arc<str>> = HashSet::new();
        let mut waiting: Vec<Arc<str>> = Vec::new();
        for symbol in symbols {
            let owner = symbol.split_once("::").map(|(owner, _)| owner);
            let owner = owner.filter(|owner| nodes.contains_key(*owner));
            let names = Self::names_of(symbol).into_iter().chain(owner);
            waiting.extend(names.map(Arc::from));
        }
        // Whether anything uses a name. Every method of a Java class goes by the name of the
        // class, and what uses that is only to be gone through once.
        let mut used: HashMap<String, bool> = HashMap::new();
        while let Some(name) = waiting.pop() {
            if met.contains(&name) {
                continue;
            }
            let mut leads_on = false;
            // Nobody calls a test by its title.
            let is_titled = nodes.get(&*name).is_some_and(Self::is_titled);
            let names = Self::names_of(&name).into_iter().map(str::to_string);
            // Whoever has all that this has, and whoever names it.
            let whole = [format!("{name}::")].into_iter();
            for key in whole.chain(names.filter(|_| !is_titled)) {
                if let Some(is_used) = used.get(&key) {
                    leads_on |= is_used;
                    continue;
                }
                let users = self.users_of(&key, &rev);
                leads_on |= !users.is_empty();
                used.insert(key, !users.is_empty());
                waiting.extend(users);
            }
            // A member that nobody names is called from outside, by a base class or by its
            // name in a string. Whoever uses the type can run it.
            if !leads_on
                && nodes.contains_key(&*name)
                && !is_test(&name)
                && let Some((owner, _)) = name.rsplit_once("::")
                && nodes.contains_key(owner)
            {
                waiting.push(owner.into());
            }
            if is_test(&name) && can_run(&name) {
                tests.insert(name.to_string());
            }
            if let (Some(loads), Some(node), Some(file)) =
                (loads, nodes.get(&*name), file_of.get(&*name))
            {
                *is_program |= node.kind == "function" && name.ends_with("::main");
                let mut found = loads.run(&name, node, file, &mut run);
                let whole = found.whole.iter().filter_map(|file| files.get(file));
                waiting.extend(whole.flatten().map(|key| Arc::from(key.as_str())));
                waiting.extend(found.symbols.into_iter().map(Arc::from));
                for service in found.services {
                    match service.only_in {
                        _ if nodes.contains_key(&service.name) => {
                            waiting.push(service.name.into());
                        }
                        // Who asks for one from elsewhere is not known, only who can find it.
                        Some(files) if served.insert(Arc::as_ptr(&files)) => {
                            found.files.extend(files.iter().cloned());
                        }
                        Some(_) => {}
                        None => found.below.push((String::new(), Language::Jvm)),
                    }
                }
                let of_files = found.files.iter().filter_map(|file| files.get(file));
                let mut here: Vec<&String> = of_files.flatten().collect();
                for below in found.below {
                    if asked.insert(below.clone()) {
                        let (directory, language) = &below;
                        let all = files.iter().filter(|(file, _)| {
                            Language::of(file) == Some(*language) && is_below(file, directory)
                        });
                        here.extend(all.flat_map(|(_, keys)| keys));
                    }
                }
                let here = here.into_iter().filter(|key| is_test(key) && can_run(key));
                tests.extend(here.cloned());
            }
            if any && !tests.is_empty() {
                break;
            }
            met.insert(name);
        }
        tests
    }

    /// The symbols, tests mostly, in which a test's own code asks where the project is. They
    /// read files by paths that they put together, and any file can be one of those. One that
    /// runs for every test, as an extension that JUnit is told of does, mostly looks for its
    /// own directory. To follow that by `loads` ran 10,856 tests of async-test-lib for a line
    /// in a workflow, where 10 have something to do with it.
    fn tests_that_read_the_tree(&self) -> BTreeSet<String> {
        let asks = WHERE_IT_IS
            .iter()
            .flat_map(|word| self.symbols_with_text(word));
        let starts = |text: &&str| self.symbols_with(text, |line| starts_there(line, text));
        let asks = asks.chain(WHERE_IT_STARTS.iter().flat_map(starts));
        let nodes = self.nodes.read().unwrap();
        let is_of_test = |key: &String| {
            nodes.get(key).is_some_and(|node| node.kind == "test")
                || key.split("::").any(|part| matches!(part, "test" | "tests"))
        };
        let (of_test, other): (Vec<String>, Vec<String>) = asks.partition(is_of_test);
        drop(nodes);
        let in_test_file = other.into_iter().filter(|key| {
            let file = self.file_of_key(key);
            file.is_some_and(|file| Self::is_test_path_or_file(&file))
        });
        let all: Vec<String> = of_test.into_iter().chain(in_test_file).collect();
        let loads = self.loads();
        let files: BTreeSet<String> = all.iter().filter_map(|key| self.file_of_key(key)).collect();
        let loaders = loads.loaders_of(&files);
        let mut tests = self.tests_from(all.iter().map(String::as_str), None);
        // By the names alone this was every test of a project in TypeScript.
        tests.retain(|key| {
            let file = self.file_of_key(key);
            !file.is_some_and(|file| loads.loads_none(&loaders, &file))
        });
        tests
    }

    /// The symbols on whose lines a text is, comments and strings included. A line of no
    /// symbol stands for all in its file.
    pub fn symbols_with_text(&self, text: &str) -> BTreeSet<String> {
        self.symbols_with(text, |line| line.contains(text))
    }

    /// The same, for the lines with the text that count.
    fn symbols_with(&self, text: &str, counts: impl Fn(&str) -> bool) -> BTreeSet<String> {
        let mut lines: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let found = self
            .zoekt_index
            .read()
            .unwrap()
            .search(text, None, usize::MAX);
        for hit in found {
            if let Some(line) = hit.line_number.filter(|_| counts(&hit.line_content)) {
                lines.entry(hit.file_path).or_default().push(line);
            }
        }
        let mut symbols = BTreeSet::new();
        for (file, lines) in lines {
            if let Some(content) = self.text_of(&file) {
                symbols.extend(Self::symbols_on_lines(&file, &content, &lines));
            }
        }
        symbols
    }

    /// The text of a file of the tree that was scanned last.
    fn text_of(&self, file: &str) -> Option<String> {
        let root = self.scan_root.read().unwrap().clone()?;
        std::fs::read_to_string(crate::sources::inside(&root, file)?).ok()
    }

    /// What a manifest in the tree says, for whoever has to know how it is built. A link that
    /// leads out of the tree is not followed, and what is no file is not read.
    pub fn manifest(&self, path: &str) -> Option<String> {
        let root = self.scan_root.read().unwrap().clone()?;
        let file = crate::sources::inside(&root, path)?;
        let is_file = std::fs::metadata(&file).ok()?.is_file();
        let bytes = is_file.then(|| std::fs::read(&file))?.ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The path below the scanned root of the file that a symbol is in, by its whole key.
    pub fn file_of_key(&self, key: &str) -> Option<String> {
        self.symbol_to_file.read().unwrap().get(key).cloned()
    }

    /// These symbols by the files that declare them. Two builds in one repository can have a
    /// class of the same name, and then it is in both.
    pub fn by_file<'a>(&self, keys: &'a BTreeSet<String>) -> BTreeMap<String, BTreeSet<&'a str>> {
        let files = self.file_to_symbols.read().unwrap();
        let of_file = |(file, declared): (&String, &Vec<String>)| {
            let here = declared.iter().filter_map(|key| keys.get(key));
            let here: BTreeSet<&str> = here.map(String::as_str).collect();
            (!here.is_empty()).then(|| (file.clone(), here))
        };
        files.iter().filter_map(of_file).collect()
    }

    /// The class that a runner knows a test of Java, Kotlin or Scala by: the outermost of the
    /// types around it, without its package. That need not be the name of the file.
    pub fn outer_class<'a>(&self, key: &'a str) -> &'a str {
        let nodes = self.nodes.read().unwrap();
        let owner = key.split_once("::").map_or(key, |(owner, _)| owner);
        let ends = owner.match_indices('.').map(|(at, _)| at);
        let outer = ends
            .map(|at| &owner[..at])
            .find(|outer| nodes.contains_key(*outer))
            .unwrap_or(owner);
        outer.rsplit('.').next().unwrap_or(outer)
    }

    /// The files that the scan read.
    pub fn files(&self) -> Vec<String> {
        self.file_roots.read().unwrap().keys().cloned().collect()
    }

    /// Whether the last scan read a file, or would have when that is gone.
    pub fn reads(&self, file: &str, is_there: bool) -> bool {
        if is_there {
            return self.file_roots.read().unwrap().contains_key(file);
        }
        let root = self.scan_root.read().unwrap();
        root.as_ref()
            .is_some_and(|root| crate::sources::is_on_the_way(root, file))
    }

    /// The symbols that a file declares.
    pub fn symbols_of_file(&self, file: &str) -> Vec<String> {
        let files = self.file_to_symbols.read().unwrap();
        files.get(file).cloned().unwrap_or_default()
    }

    /// The symbols whose last name is one of these.
    pub fn symbols_named(&self, names: &BTreeSet<String>) -> Vec<String> {
        let nodes = self.nodes.read().unwrap();
        let is_one = |key: &&String| {
            let last = key.rsplit("::").next().unwrap_or(key);
            names.contains(last) || names.contains(Self::simple_name_of(key))
        };
        nodes.keys().filter(is_one).cloned().collect()
    }

    /// The symbols here that the graph of another scan says something else about: what they
    /// use, or what they are. Their own text can be the same.
    pub fn differs_from(&self, other: &Self) -> Vec<String> {
        let (here, there) = (self.nodes.read().unwrap(), other.nodes.read().unwrap());
        let is_other = |(key, node): &(&String, &AstNode)| {
            there.get(*key).is_some_and(|was| {
                let uses = |node: &AstNode| -> HashSet<String> {
                    node.dependencies.iter().cloned().collect()
                };
                was.kind != node.kind
                    || (was.dependencies != node.dependencies && uses(was) != uses(node))
            })
        };
        here.iter()
            .filter(is_other)
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Whether a file is one for tests, by its name or its directories, or holds what they
    /// read.
    pub fn is_for_tests(file: &str) -> bool {
        let mut parts = file.split('/');
        Self::is_test_path_or_file(file)
            || parts.any(|part| matches!(part, "testdata" | "fixtures"))
    }
}

/// The directory that a program is started in, as Java, Kotlin and Scala have it. A test looks
/// for the root of the project from there.
const WHERE_IT_STARTS: [&str; 10] = [
    "Path.of(\"\")",
    "Path.of(\".\")",
    "Paths.get(\"\")",
    "Paths.get(\".\")",
    "getDefault().getPath(\"\")",
    "getDefault().getPath(\".\")",
    "Path(\"\")",
    "Path(\".\")",
    "File(\"\")",
    "File(\".\")",
];

/// Whether a line has one of those, which `setContextPath("")` is not. Nor does it count in
/// `accept(new File("."), "a.txt")`: a filter of names is told a directory and opens none, and
/// one such line ran 1,088 tests of async-test-lib for every change.
fn starts_there(line: &str, text: &str) -> bool {
    let of_name = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(text).any(|(at, _)| {
        let (before, after) = (&line[..at], &line[at + text.len()..]);
        let call = before.trim_end_matches(|c| of_name(c) || matches!(c, '.' | ' '));
        let is_name = after.starts_with(',') && call.ends_with(".accept(");
        !before.ends_with(of_name) && !is_name
    })
}

/// How code asks where it is, in the languages that are read.
const WHERE_IT_IS: [&str; 9] = [
    "CARGO_MANIFEST_DIR",
    "__file__",
    "__dirname",
    "import.meta.url",
    "import.meta.dirname",
    "runtime.Caller",
    "user.dir",
    "ClassFileImporter",
    "AnalyzeClasses",
];
