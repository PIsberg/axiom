//! Which tests a change can make fail.
//!
//! `compute_blast_radius` answers for one symbol and stops at a depth, which is right for
//! what to run first and wrong for what may be left out. This follows every edge there is,
//! and goes on where `loads` knows that something runs without one.

use crate::AstIndex;
use crate::drift::stays_below_root;
use crate::loads::{Below, Group, Language, Loaders, Loads, Met, Unit, is_below};
use crate::sources::{inside, is_on_the_way, may_be_read, source_in};
use crate::strip;
use crate::trigram::Query;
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

/// Who names a file that has no symbols.
#[derive(Debug, Default)]
pub struct Naming {
    pub symbols: BTreeSet<String>,
    /// Whether one of them means this file, or the directory that it is in.
    pub is_named: bool,
}

/// How a walk goes from a symbol to those that use it.
#[derive(Clone, Copy)]
struct Way<'a> {
    loads: &'a Loads,
    /// Whether it goes on where something runs without being called.
    runs: bool,
    /// Who loads the files it starts from, where that is a limit.
    loaders: Option<&'a Loaders>,
    /// Whether one test is enough.
    any: bool,
}

/// The tests that a walk looks for.
#[derive(Clone, Copy)]
enum Whose<'a> {
    /// All. What it meets in a file for tests of Python is put aside, for a walk of its own.
    Everybody,
    /// Those that are not in Python.
    Others,
    /// Those in these files.
    Of {
        files: &'a Group,
        /// How many tests they have.
        tests: usize,
        /// Whether it puts aside what only some of them can load.
        splits: bool,
    },
}

/// What was put aside, by the files with a test that can load it.
type Aside = BTreeMap<Arc<Group>, BTreeSet<Arc<str>>>;

/// What walks went through, each with the files it was for unless that was everybody.
type Done = Vec<(Option<Arc<Group>>, HashSet<Arc<str>>)>;

/// What a walk came to.
struct Walked {
    tests: BTreeSet<String>,
    /// The names it went on from.
    met: HashSet<Arc<str>>,
    aside: Aside,
}

/// How many groups of files have a walk of their own. What is left then is one group, and a walk
/// goes through what only some of its files can load. That can find a test too many and none too
/// few.
const MOST_GROUPS: usize = 200;

impl AstIndex {
    /// Every test that something leads to from one of these symbols, however far away.
    pub fn tests_reaching<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        let loads = self.loads();
        let (mut known, mut other) = (Vec::new(), Vec::new());
        let mut files = BTreeSet::new();
        let symbols = symbols.into_iter();
        let (java, symbols): (Vec<&str>, Vec<&str>) =
            symbols.partition(|symbol| loads.jvm_calls.knows(symbol));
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
        let way = Way {
            loads: &loads,
            runs: true,
            loaders: None,
            any: false,
        };
        let known_way = Way {
            loaders: Some(&loaders),
            ..way
        };
        let of_java = self.tests_from(&java, way);
        let (mut tests, without) = self.keep_those_that_call(&java, &loads, &of_java);
        tests.extend(self.tests_from(&without, way));
        tests.extend(self.tests_from(&known, known_way));
        tests.extend(self.tests_from(&other, way));
        tests
    }

    fn tests_from(&self, symbols: &[&str], way: Way) -> BTreeSet<String> {
        let nodes = self.nodes.read().unwrap();
        let mut tests = self.walk_all(&nodes, symbols, way, &mut false);
        // A class that is a test stands for each test in it.
        let methods = nodes.iter().filter(|(key, node)| {
            let class = key.split_once("::").map(|(class, _)| class);
            node.kind == "test" && class.is_some_and(|class| tests.contains(class))
        });
        let methods: Vec<String> = methods.map(|(key, _)| key.clone()).collect();
        tests.extend(methods);
        tests
    }

    /// The tests that a change of these symbols in these files can make fail: those that reach
    /// them, those that open one of the files by its path, and those that read files by paths they
    /// put together.
    pub fn tests_to_run<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
        files: &[&str],
    ) -> BTreeSet<String> {
        let mut tests = self.tests_reaching(symbols);
        tests.extend(self.tests_that_read(files));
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
                let way = Way {
                    loads: &loads,
                    runs: true,
                    loaders: loaders.as_ref(),
                    any: true,
                };
                let found = self.walk_all(&nodes, &[symbol], way, &mut is_program);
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

    /// The tests that are met in going from these symbols to all that use them. It also notes
    /// whether the way led to a program.
    ///
    /// What is in a file for tests of Python is run by the tests that can load it. So the way on
    /// from there is a walk of its own that looks for those, and from the next such file on for
    /// those of them that can load that one, too.
    fn walk_all(
        &self,
        nodes: &HashMap<String, AstNode>,
        symbols: &[&str],
        way: Way,
        is_program: &mut bool,
    ) -> BTreeSet<String> {
        let first = self.walk(nodes, symbols, way, Whose::Everybody, &[], is_program);
        let (mut tests, mut waiting) = (first.tests, first.aside);
        if waiting.is_empty() || way.any && !tests.is_empty() {
            return tests;
        }
        if way.loads.has_others() {
            let names: Vec<&str> = waiting.values().flatten().map(|name| &**name).collect();
            let others = Whose::Others;
            let found = self.walk(nodes, &names, way, others, &[&first.met], is_program);
            tests.extend(found.tests);
        }
        // What was gone through already, and for whom.
        let mut done: Done = vec![(None, first.met)];
        while !waiting.is_empty() && !(way.any && !tests.is_empty()) {
            // Each group is a walk through all that leads on from it, so past so many the rest is
            // one group.
            let room = MOST_GROUPS.saturating_sub(done.len()).max(1);
            if let Some(rest) = waiting.keys().nth(room - 1).cloned() {
                let rest = waiting.split_off(&rest);
                let (mut files, mut names) = (Group::new(), BTreeSet::new());
                for (of, more) in rest {
                    files.extend(of.iter());
                    names.extend(more);
                }
                waiting.entry(Arc::new(files)).or_default().extend(names);
            }
            let splits = done.len() + waiting.len() < MOST_GROUPS;
            let walk = |(files, names): (Arc<Group>, BTreeSet<Arc<str>>)| {
                let here = files.iter().flat_map(|unit| way.loads.tests_in(*unit));
                let (mut all, mut missing) = (0, 0);
                for test in here {
                    all += 1;
                    missing += usize::from(!tests.contains(test));
                }
                if missing == 0 {
                    return None;
                }
                let is_wider =
                    |of: &Option<Arc<Group>>| of.as_ref().is_none_or(|of| of.is_superset(&files));
                let known = done.iter().filter(|(of, _)| is_wider(of));
                let known: Vec<_> = known.map(|(_, met)| met).collect();
                let names: Vec<&str> = names.iter().map(|name| &**name).collect();
                let whose = Whose::Of {
                    files: &files,
                    tests: all,
                    splits,
                };
                let found = self.walk(nodes, &names, way, whose, &known, &mut false);
                Some((files, found))
            };
            let now = std::mem::take(&mut waiting).into_par_iter();
            let found: Vec<_> = now.filter_map(walk).collect();
            for (files, found) in found {
                tests.extend(found.tests);
                for (files, names) in found.aside {
                    waiting.entry(files).or_default().extend(names);
                }
                done.push((Some(files), found.met));
            }
        }
        tests
    }

    /// One walk, which leaves out what is `done`.
    fn walk(
        &self,
        nodes: &HashMap<String, AstNode>,
        symbols: &[&str],
        way: Way,
        whose: Whose,
        done: &[&HashSet<Arc<str>>],
        is_program: &mut bool,
    ) -> Walked {
        let rev = self.reverse_deps.read().unwrap();
        let files = self.file_to_symbols.read().unwrap();
        let file_of = self.symbol_to_file.read().unwrap();
        // What was found out already about code that nobody calls.
        let (mut run, mut asked) = (Met::default(), HashSet::<Below>::new());
        let mut served: HashSet<*const Vec<String>> = HashSet::new();
        let mut tests = BTreeSet::new();
        let is_test = |key: &str| nodes.get(key).is_some_and(|node| node.kind == "test");
        // The names go on through a test that cannot run it, and it is only not an answer.
        let loads = way.loads;
        let can_run = |key: &str| {
            let Some(file) = file_of.get(key) else {
                return !matches!(whose, Whose::Of { .. });
            };
            let is_one = match whose {
                Whose::Everybody => true,
                Whose::Others => Language::of(file) != Some(Language::Python),
                Whose::Of { files, .. } => {
                    loads.unit(file).is_some_and(|unit| files.contains(&unit))
                }
            };
            is_one
                && way
                    .loaders
                    .is_none_or(|loaders| loads.can_run(loaders, file))
        };
        // For a file that is there for tests, which of the tests that this walk looks for can load
        // it, unless they all can.
        let group_of = |unit: Unit| {
            let can_load = loads.who_can_load(unit);
            match whose {
                Whose::Everybody => (!loads.is_everybody(&can_load)).then_some(can_load),
                Whose::Others => None,
                Whose::Of { files, splits, .. } => {
                    let both: Group = files.intersection(&can_load).copied().collect();
                    let is_apart = both.is_empty() || splits && both.len() < files.len();
                    is_apart.then(|| Arc::new(both))
                }
            }
        };
        let mut groups: HashMap<Unit, Option<Arc<Group>>> = HashMap::new();
        let mut aside: BTreeMap<Unit, BTreeSet<Arc<str>>> = BTreeMap::new();
        // Those that run while a file is loaded and only keep what led to them, and those of
        // them that were gone through as that.
        let (mut ran, mut kept) = (HashSet::<Arc<str>>::new(), HashSet::<Arc<str>>::new());
        let mut met: HashSet<Arc<str>> = HashSet::new();
        let mut waiting: Vec<Arc<str>> = Vec::new();
        for symbol in symbols {
            let unit = file_of.get(*symbol).and_then(|file| loads.apart(file));
            if let (Whose::Everybody, Some(unit)) = (whose, unit)
                && groups
                    .entry(unit)
                    .or_insert_with(|| group_of(unit))
                    .is_some()
            {
                // Its bare name leads into the program at once.
                aside.entry(unit).or_default().insert(Arc::from(*symbol));
                continue;
            }
            let owner = symbol.split_once("::").map(|(owner, _)| owner);
            let owner = owner.filter(|owner| nodes.contains_key(*owner));
            let names = Self::names_of(symbol).into_iter().chain(owner);
            waiting.extend(names.map(Arc::from));
        }
        // Whether anything uses a name. Every method of a Java class goes by the name of the
        // class, and what uses that is only to be gone through once.
        let mut used: HashMap<String, bool> = HashMap::new();
        while let Some(name) = waiting.pop() {
            if met.contains(&name) || done.iter().any(|done| done.contains(&name)) {
                continue;
            }
            if let Some(unit) = file_of.get(&*name).and_then(|file| loads.apart(file))
                && let Some(group) = groups.entry(unit).or_insert_with(|| group_of(unit))
            {
                // No test of Python can load it, and one in another language can start it.
                if !group.is_empty() || matches!(whose, Whose::Everybody) {
                    aside.entry(unit).or_default().insert(name);
                }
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
                // `super().draw()` in another `draw` calls it only when that one is called.
                let is_used = |user: &Arc<str>| {
                    is_test(user) || Self::simple_name_of(user) != Self::simple_name_of(&key)
                };
                let is_used = users.iter().any(is_used);
                leads_on |= is_used;
                for user in &users {
                    let Some(runs) = loads.runs_of(user) else {
                        continue;
                    };
                    let is_whole = nodes
                        .get(&key)
                        .is_some_and(|node| matches!(node.kind.as_str(), "function" | "class"));
                    let is_kept = is_whole
                        && key
                            .split_once("::")
                            .is_some_and(|(_, name)| !name.contains("::") && !runs.contains(name))
                        || name
                            .strip_prefix(&**user)
                            .is_some_and(|inner| inner.starts_with("::"));
                    if is_kept {
                        kept.insert(user.clone());
                    } else if ran.insert(user.clone()) && kept.contains(user) {
                        met.remove(user);
                    }
                }
                used.insert(key, is_used);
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
            let is_kept = kept.contains(&name) && !ran.contains(&name);
            if let (true, Some(node), Some(file)) =
                (way.runs && !is_kept, nodes.get(&*name), file_of.get(&*name))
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
            let is_all = match whose {
                Whose::Of { tests: all, .. } => tests.len() == all,
                _ => false,
            };
            if is_all || way.any && !tests.is_empty() {
                break;
            }
            met.insert(name);
        }
        met.retain(|name| !kept.contains(name) || ran.contains(name));
        let mut by_group = Aside::new();
        for (unit, names) in aside {
            if let Some(Some(files)) = groups.get(&unit) {
                by_group.entry(files.clone()).or_default().extend(names);
            }
        }
        Walked {
            tests,
            met,
            aside: by_group,
        }
    }

    /// The symbols, tests mostly, in which a test's own code asks where the project is. They
    /// read files by paths that they put together, and any file can be one of those. One that
    /// runs for every test, as an extension that JUnit is told of does, mostly looks for its
    /// own directory. To follow that by `loads` ran 10,856 tests of async-test-lib for a line
    /// in a workflow, where 10 have something to do with it. Beside them are those that open one
    /// of `files`.
    fn tests_that_read(&self, files: &[&str]) -> BTreeSet<String> {
        let asks = WHERE_IT_IS
            .iter()
            .flat_map(|word| self.symbols_with(word, |_, line| goes_on_from(line, word)));
        let starts = |text: &&str| self.symbols_with(text, |_, line| starts_there(line, text));
        let asks = asks.chain(WHERE_IT_STARTS.iter().flat_map(starts));
        let asks = asks.chain(self.symbols_that_open(files));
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
        let way = Way {
            loads: &loads,
            runs: false,
            loaders: None,
            any: false,
        };
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let mut tests = self.tests_from(&all, way);
        // By the names alone this was every test of a project in TypeScript.
        tests.retain(|key| {
            let file = self.file_of_key(key);
            !file.is_some_and(|file| loads.loads_none(&loaders, &file))
        });
        tests
    }

    /// The symbols that name a file in their code, by its last name or by a directory that it is
    /// in. A comment that does so reads nothing.
    ///
    /// What is there `for_people` is only read by a test. That the program has a `README.md` in a
    /// string is about the projects that it is used on, unless it has the directory as well.
    pub fn symbols_that_name(&self, file: &str, for_people: bool) -> Naming {
        let (directory, name) = file.rsplit_once('/').unwrap_or(("", file));
        let nearest = last_of(directory);
        let whole = (!nearest.is_empty()).then(|| format!("{nearest}/{name}"));
        let mut found = self.symbols_with(name, |user, line| match &whole {
            _ if !for_people || Self::is_for_tests(user) => has_name(line, name),
            Some(whole) => has_name(line, whole),
            None => false,
        });
        // `GateTest-context.xml` and `GateTest.json` are beside the class that they are for, and
        // Spring looks for the first without being told.
        let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'));
        let class = end.map_or("", |end| &name[..end]);
        if !for_people && Self::is_test_path_or_file(&format!("{class}.java")) {
            let nodes = self.nodes.read().unwrap();
            let of_class = nodes.iter().filter(|(key, node)| {
                !key.contains("::")
                    && matches!(node.kind.as_str(), "class" | "test")
                    && Self::simple_name_of(key) == class
            });
            found.extend(of_class.map(|(key, _)| key.clone()));
        }
        // Of `docs/agent/a.md` both are. Data has to be below what is there for data: who says
        // `"src"` has not said that it reads `src/test/java/p/a.xml`.
        let in_slashes = format!("/{directory}/");
        let root = ["resources/", "testdata/", "fixtures/"]
            .iter()
            .find_map(|root| {
                let (at, _) = in_slashes.rmatch_indices(&format!("/{root}")).next()?;
                Some(at + root.len())
            });
        let root = root.or(for_people.then_some(0));
        let root = root.unwrap_or(directory.len()).min(directory.len());
        let mut is_named = !found.is_empty();
        let below = directory[root..].trim_matches('/');
        let start = root + directory[root..].find(below).unwrap_or(0);
        let mut above = below;
        while !above.is_empty() {
            // From a class in `a/b` the directory `a/b/words` is `"words/"`. As a word alone that
            // can be anything, other than at the top.
            let here = last_of(above);
            let rest = file[start + above.len()..].trim_start_matches('/');
            // The files of a package stand in directories called like it, and `"opennlp"` is a
            // command, a logger and a word in a text there.
            let is_package = !above.contains('/') && self.has_package(above);
            let names_it = |line: &str| match is_package {
                true => [format!("{above}/"), format!("/{above}")]
                    .iter()
                    .any(|above| names_directory(line, above, rest)),
                false => names_directory(line, above, rest),
            };
            let users = self.symbols_with(here, |user, line| {
                (!for_people || Self::is_for_tests(user))
                    && (names_it(line)
                        || above == below
                            && (names_directory(line, &format!("{here}/"), rest)
                                || names_directory(line, &format!("/{here}"), rest)))
            });
            // Who says `"a"` may be somebody else than who reads what is far below it.
            is_named |= above == below && !users.is_empty();
            found.extend(users);
            above = above.rsplit_once('/').map_or("", |(above, _)| above);
        }
        Naming {
            symbols: found,
            is_named,
        }
    }

    /// Whether there is code of the JVM in a package that starts with this name.
    fn has_package(&self, name: &str) -> bool {
        let files = self.symbol_to_file.read().unwrap();
        files.iter().any(|(key, file)| {
            let rest = key.strip_prefix(name);
            rest.is_some_and(|rest| rest.starts_with('.'))
                && Self::JVM.contains(&Self::extension_of(file))
        })
    }

    /// The symbols on whose lines a text is, where the line counts. It is given without its
    /// comments, after the file that it is in. A line of no symbol stands for all in its file.
    fn symbols_with(&self, text: &str, counts: impl Fn(&str, &str) -> bool) -> BTreeSet<String> {
        let mut lines: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let found = self
            .zoekt_index
            .read()
            .unwrap()
            .search(&Query::new(text, None), usize::MAX);
        for hit in found {
            if let Some(line) = hit
                .line_number
                .filter(|_| counts(&hit.file_path, &hit.line_content))
            {
                lines.entry(hit.file_path).or_default().push(line);
            }
        }
        let mut symbols = BTreeSet::new();
        for (file, mut lines) in lines {
            let Some(content) = self.text_of(&file) else {
                continue;
            };
            let code = strip::without_comments(&content, Self::extension_of(&file));
            let code: Vec<&str> = code.lines().collect();
            lines.retain(|line| {
                let line = code.get(line.wrapping_sub(1));
                line.is_some_and(|line| counts(&file, line))
            });
            if !lines.is_empty() {
                symbols.extend(Self::symbols_on_lines(&file, &content, &lines));
            }
        }
        symbols
    }

    /// The symbols that the graph has as users of one of these names, or keys, as it is. Which
    /// of them mean it takes a look at their text.
    pub fn users_of_names<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
        let rev = self.reverse_deps.read().unwrap();
        let users = names.into_iter().filter_map(|name| rev.get(name)).flatten();
        users.map(|user| user.to_string()).collect()
    }

    /// The text of a file of the tree that was scanned last.
    pub fn text_of(&self, file: &str) -> Option<String> {
        let root = self.scan_root.read().unwrap().clone()?;
        let path = inside(&root, file)?;
        let may = may_be_read(&root, file, &path, |key| self.is_walked(&root, key));
        may.then(|| source_in(&path)).flatten()
    }

    /// What a manifest in the tree says, for whoever has to know how it is built. A link that
    /// leads out of the tree is not followed, and what is no file is not read.
    pub fn manifest(&self, path: &str) -> Option<String> {
        let root = self.scan_root.read().unwrap().clone()?;
        // Most of those that are asked for are not there, and to see that costs much less than to
        // find out where a path leads.
        let is_there = stays_below_root(path) && std::fs::symlink_metadata(root.join(path)).is_ok();
        let file = is_there.then(|| inside(&root, path))??;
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
        root.as_ref().is_some_and(|root| is_on_the_way(root, file))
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

    /// Whether what is in a directory of this name is for tests, whatever the files are called.
    pub fn is_directory_of_tests(name: &str) -> bool {
        matches!(
            name,
            "testdata" | "fixtures" | "test" | "tests" | "__tests__" | "spec"
        )
    }
}

/// Whether a line has a name of a file, and not only as the end or the start of another one.
fn has_name(line: &str, name: &str) -> bool {
    let of_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    line.match_indices(name).any(|(at, _)| {
        !line[..at].ends_with(of_name) && !line[at + name.len()..].starts_with(of_name)
    })
}

/// Whether a string on a line has the path of a directory in it, and leads from there to `rest` as
/// far as it goes: `"docs"`, `"../docs/"`, `"docs/" + name` and `"docs/*.md"` have `docs` for
/// `a.md`, and `"docs/agent"` has not. A slash at an end of the directory has to be there.
fn names_directory(line: &str, directory: &str, rest: &str) -> bool {
    let rest = format!("/{rest}");
    let strings = line.split(['"', '\'']).skip(1).step_by(2);
    strings.into_iter().any(|text| {
        text.match_indices(directory).any(|(at, _)| {
            let (before, after) = (
                &text[..at],
                &text[at + directory.trim_end_matches('/').len()..],
            );
            let starts = before.is_empty() || before.ends_with('/') || directory.starts_with('/');
            // `https://example.com/docs/` is a directory of somebody else.
            let is_here = before.starts_with("file:") || !before.contains("://");
            let is_open = |c: char| matches!(c, '*' | '%' | '{' | '$' | '?');
            let is_told = &after[..after.find(is_open).unwrap_or(after.len())];
            starts && is_here && rest.starts_with(is_told)
        })
    })
}

fn last_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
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

/// Whether a line that asks for this can go to any file from there. In Python it often says where
/// modules are looked for, `sys.path.insert(0, str(Path(__file__).parent))`, or runs its own
/// file. And one that ends in the name of a file goes to that: a change of what is no source is
/// looked for by its name.
fn goes_on_from(line: &str, word: &str) -> bool {
    let Some((before, after)) = line.split_once(word).filter(|_| word == "__file__") else {
        return true;
    };
    let is_own = ["pytest.main(", "unittest.main("].iter();
    if before.trim_start().starts_with("sys.path") || is_own.clone().any(|run| before.contains(run))
    {
        return false;
    }
    let mut strings = after.split(['"', '\'']).skip(1).step_by(2);
    let names_a_file = strings.any(|text| {
        let name = text.rsplit('/').next().unwrap_or(text);
        let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
        name.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty()
                && name.chars().all(is_plain)
                && (1..=8).contains(&ext.len())
                && !AstIndex::indexed_extensions().any(|known| known == ext)
        })
    });
    !names_a_file
}

/// How code asks where it is, in the languages that are read.
const WHERE_IT_IS: [&str; 11] = [
    "CARGO_MANIFEST_DIR",
    "__file__",
    "__dirname",
    "import.meta.url",
    "import.meta.dirname",
    "runtime.Caller",
    "user.dir",
    "ClassFileImporter",
    "AnalyzeClasses",
    "ApplicationModules",
    "Konsist.",
];
